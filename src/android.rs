//! O que só o Android tem, pelo JNI: o acesso aos arquivos do aparelho, o teclado da tela e abrir arquivos, pastas e
//! links nos apps do aparelho.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use jni::JavaVM;
use jni::objects::{JObject, JValue};
use winit::platform::android::activity::AndroidApp;

static APP: OnceLock<AndroidApp> = OnceLock::new();

/// Guarda o app (chamado no começo do `android_main`).
/// Copia um arquivo de dentro do APK (pasta `assets`) para `dst`. Falso se ele não existir lá.
pub fn asset_to(name: &str, dst: &std::path::Path) -> bool {
    let Some(app) = APP.get() else { return false };
    let Ok(c) = std::ffi::CString::new(name) else { return false };
    let Some(mut a) = app.asset_manager().open(&c) else { return false };
    let tmp = dst.with_extension("copiando");
    let ok = std::fs::File::create(&tmp).and_then(|mut f| std::io::copy(&mut a, &mut f)).is_ok() && std::fs::rename(&tmp, dst).is_ok();
    if !ok {
        let _ = std::fs::remove_file(&tmp);
    }
    ok
}

pub fn init(app: &AndroidApp) {
    let _ = APP.set(app.clone());
}

/// Roda `f` com o ambiente Java desta thread e a Activity do Conver. Uma exceção do Java vira `None` (e é limpa).
fn with_env<R>(f: impl FnOnce(&mut jni::JNIEnv, &JObject) -> jni::errors::Result<R>) -> Option<R> {
    with_env_of(APP.get()?, f)
}

/// Como `with_env`, com a Activity de `app` (a de um compartilhamento recebido com o Conver já aberto).
fn with_env_of<R>(app: &AndroidApp, f: impl FnOnce(&mut jni::JNIEnv, &JObject) -> jni::errors::Result<R>) -> Option<R> {
    let ctx = ndk_context::android_context();
    // SAFETY: o ponteiro da VM e o da Activity vêm do próprio Android e valem enquanto o app roda
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    // o `ndk_context` guarda o Application; a Activity (janela, permissões) vem do `AndroidApp`
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
    let out = f(&mut env, &activity);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
    out.map_err(|e| log(&format!("JNI: {e}"))).ok()
}

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(prio: i32, tag: *const std::ffi::c_char, text: *const std::ffi::c_char) -> i32;
}

/// Uma linha no logcat (etiqueta "Conver"), para o que dá errado sem tela para mostrar.
pub fn log(text: &str) {
    let tag = c"Conver";
    if let Ok(t) = std::ffi::CString::new(text) {
        // SAFETY: as duas cadeias terminam em zero e vivem até o fim da chamada
        unsafe { __android_log_write(5, tag.as_ptr(), t.as_ptr()) };
    }
}

fn sdk() -> i32 {
    with_env(|env, _| env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?.i()).unwrap_or(0)
}

/// O app pode ler e gravar os arquivos do aparelho: "acesso a todos os arquivos" no Android 11 ou mais novo,
/// a permissão de armazenamento antes dele.
pub fn files_allowed() -> bool {
    if sdk() >= 30 {
        with_env(|env, _| env.call_static_method("android/os/Environment", "isExternalStorageManager", "()Z", &[])?.z()).unwrap_or(false)
    } else {
        with_env(|env, act| {
            let perm = env.new_string("android.permission.WRITE_EXTERNAL_STORAGE")?;
            env.call_method(act, "checkSelfPermission", "(Ljava/lang/String;)I", &[JValue::Object(&perm)])?.i()
        }) == Some(0)
    }
}

/// Pede o acesso: abre a tela do sistema com a chave do Conver (11+) ou a pergunta de permissão (antes).
pub fn ask_files() {
    if sdk() >= 30 {
        with_env(|env, act| {
            let pkg = env.call_method(act, "getPackageName", "()Ljava/lang/String;", &[])?.l()?;
            let pkg = String::from(env.get_string(&pkg.into())?);
            let uri_text = env.new_string(format!("package:{pkg}"))?;
            let uri = env.call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&uri_text)])?.l()?;
            let action = env.new_string("android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION")?;
            let intent = env.new_object("android/content/Intent", "(Ljava/lang/String;Landroid/net/Uri;)V", &[JValue::Object(&action), JValue::Object(&uri)])?;
            env.call_method(act, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
            Ok(())
        });
    } else {
        with_env(|env, act| {
            let list = env.new_object_array(2, "java/lang/String", JObject::null())?;
            for (i, p) in ["android.permission.READ_EXTERNAL_STORAGE", "android.permission.WRITE_EXTERNAL_STORAGE"].iter().enumerate() {
                let s = env.new_string(p)?;
                env.set_object_array_element(&list, i as i32, s)?;
            }
            env.call_method(act, "requestPermissions", "([Ljava/lang/String;I)V", &[JValue::Object(&list), JValue::Int(1)])?;
            Ok(())
        });
    }
}

static KEYBOARD: AtomicBool = AtomicBool::new(false);

/// Mostra o teclado da tela quando um campo de texto recebe o foco e esconde quando sai (chamado a cada quadro).
pub fn keyboard(wanted: bool) {
    if KEYBOARD.swap(wanted, Ordering::Relaxed) == wanted {
        return;
    }
    if let Some(app) = APP.get() {
        if wanted { app.show_soft_input(true) } else { app.hide_soft_input(true) }
    }
}

static INSETS: std::sync::Mutex<(f64, (f32, f32))> = std::sync::Mutex::new((-1.0, (0.0, 0.0)));

/// Margens do sistema em pixels (em cima: barra de status; embaixo: barra de gestos ou o teclado, quando aberto).
/// O Android 15 desenha o app de ponta a ponta; sem isto o conteúdo ficaria embaixo das barras. Lido a cada 0,25 s.
pub fn insets(now: f64) -> (f32, f32) {
    let mut g = INSETS.lock().unwrap();
    if now - g.0 < 0.25 && g.0 >= 0.0 {
        return g.1;
    }
    let read = with_env(|env, act| {
        let win = env.call_method(act, "getWindow", "()Landroid/view/Window;", &[])?.l()?;
        let decor = env.call_method(&win, "getDecorView", "()Landroid/view/View;", &[])?.l()?;
        let ins = env.call_method(&decor, "getRootWindowInsets", "()Landroid/view/WindowInsets;", &[])?.l()?;
        if ins.is_null() {
            return Ok((0.0, 0.0));
        }
        let top = env.call_method(&ins, "getSystemWindowInsetTop", "()I", &[])?.i()?;
        let bottom = env.call_method(&ins, "getSystemWindowInsetBottom", "()I", &[])?.i()?;
        Ok((top as f32, bottom as f32))
    });
    *g = (now, read.unwrap_or(g.1));
    g.1
}

/// O aparelho está no tema escuro (Configuration.uiMode & UI_MODE_NIGHT_MASK == UI_MODE_NIGHT_YES).
pub fn night_mode() -> bool {
    with_env(|env, act| {
        let res = env.call_method(act, "getResources", "()Landroid/content/res/Resources;", &[])?.l()?;
        let conf = env.call_method(&res, "getConfiguration", "()Landroid/content/res/Configuration;", &[])?.l()?;
        if env.get_field(&conf, "uiMode", "I")?.i()? & 0x30 == 0x20 {
            return Ok(true);
        }
        // a configuração da Activity pode ficar parada (ela trata a troca de tema sozinha, `config_changes`):
        // a do sistema e a escolha no UiModeManager (2 = escuro sempre) valem também
        let sys = env.call_static_method("android/content/res/Resources", "getSystem", "()Landroid/content/res/Resources;", &[])?.l()?;
        let conf = env.call_method(&sys, "getConfiguration", "()Landroid/content/res/Configuration;", &[])?.l()?;
        if env.get_field(&conf, "uiMode", "I")?.i()? & 0x30 == 0x20 {
            return Ok(true);
        }
        let svc = env.new_string("uimode")?;
        let ui = env.call_method(act, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &[JValue::Object(&svc)])?.l()?;
        Ok(!ui.is_null() && env.call_method(&ui, "getNightMode", "()I", &[])?.i()? == 2)
    })
    .unwrap_or(false)
}

static DARK_ICONS: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);

/// Ícones da barra de status e da de gestos escuros (tema claro) ou claros (tema escuro). Só muda quando o tema muda.
pub fn dark_bar_icons(dark: bool) {
    let mut g = DARK_ICONS.lock().unwrap();
    if *g == Some(dark) || sdk() < 30 {
        return;
    }
    *g = Some(dark);
    // APPEARANCE_LIGHT_STATUS_BARS (8) e APPEARANCE_LIGHT_NAVIGATION_BARS (16): "barra clara" = ícones escuros
    let flags = if dark { 8 | 16 } else { 0 };
    with_env(|env, act| {
        let win = env.call_method(act, "getWindow", "()Landroid/view/Window;", &[])?.l()?;
        let ctl = env.call_method(&win, "getInsetsController", "()Landroid/view/WindowInsetsController;", &[])?.l()?;
        if !ctl.is_null() {
            env.call_method(&ctl, "setSystemBarsAppearance", "(II)V", &[JValue::Int(flags), JValue::Int(8 | 16)])?;
        }
        Ok(())
    });
}

/// Abre o PDF no `PdfRenderer` do Android e roda `f` com ele (fecha no fim). PDF com senha não abre.
fn with_pdf<R>(path: &std::path::Path, f: impl FnOnce(&mut jni::JNIEnv, &JObject) -> jni::errors::Result<R>) -> Result<R, String> {
    let r = with_env(|env, _| {
        env.with_local_frame(32, |env| {
            let name = env.new_string(path.to_string_lossy())?;
            let file = env.new_object("java/io/File", "(Ljava/lang/String;)V", &[JValue::Object(&name)])?;
            // ParcelFileDescriptor.MODE_READ_ONLY
            let pfd = env
                .call_static_method("android/os/ParcelFileDescriptor", "open", "(Ljava/io/File;I)Landroid/os/ParcelFileDescriptor;", &[JValue::Object(&file), JValue::Int(0x1000_0000)])?
                .l()?;
            let renderer = env.new_object("android/graphics/pdf/PdfRenderer", "(Landroid/os/ParcelFileDescriptor;)V", &[JValue::Object(&pfd)])?;
            let out = f(env, &renderer);
            let _ = env.call_method(&renderer, "close", "()V", &[]);
            out
        })
    });
    r.ok_or_else(|| "não foi possível abrir o PDF (pode estar protegido por senha ou danificado).".to_string())
}

/// Tamanho de cada página em pontos (1/72 de polegada).
pub fn pdf_pages(path: &std::path::Path) -> Result<Vec<(f32, f32)>, String> {
    with_pdf(path, |env, r| {
        let n = env.call_method(r, "getPageCount", "()I", &[])?.i()?;
        let mut sizes = Vec::with_capacity(n.max(0) as usize);
        for i in 0..n {
            let page = env.call_method(r, "openPage", "(I)Landroid/graphics/pdf/PdfRenderer$Page;", &[JValue::Int(i)])?.l()?;
            let w = env.call_method(&page, "getWidth", "()I", &[])?.i()?;
            let h = env.call_method(&page, "getHeight", "()I", &[])?.i()?;
            env.call_method(&page, "close", "()V", &[])?;
            env.delete_local_ref(page)?;
            sizes.push((w as f32, h as f32));
        }
        Ok(sizes)
    })
}

/// Desenha a página (começando em 0) com `dpi`, em fundo branco: (largura, altura, RGBA).
pub fn pdf_render(path: &std::path::Path, index: u32, dpi: f32) -> Result<(u32, u32, Vec<u8>), String> {
    with_pdf(path, |env, r| {
        let page = env.call_method(r, "openPage", "(I)Landroid/graphics/pdf/PdfRenderer$Page;", &[JValue::Int(index as i32)])?.l()?;
        let pw = env.call_method(&page, "getWidth", "()I", &[])?.i()? as f32;
        let ph = env.call_method(&page, "getHeight", "()I", &[])?.i()? as f32;
        // limite de 60 megapixels: uma página enorme num dpi alto não pode esgotar a memória
        let scale = (dpi / 72.0).min((60e6 / (pw * ph).max(1.0)).sqrt());
        let (w, h) = ((pw * scale).round().max(1.0) as i32, (ph * scale).round().max(1.0) as i32);
        let cfg = env.get_static_field("android/graphics/Bitmap$Config", "ARGB_8888", "Landroid/graphics/Bitmap$Config;")?.l()?;
        let bmp = env
            .call_static_method("android/graphics/Bitmap", "createBitmap", "(IILandroid/graphics/Bitmap$Config;)Landroid/graphics/Bitmap;", &[JValue::Int(w), JValue::Int(h), JValue::Object(&cfg)])?
            .l()?;
        env.call_method(&bmp, "eraseColor", "(I)V", &[JValue::Int(-1)])?;
        // RENDER_MODE_FOR_PRINT (2): a página inteira, com anotações
        env.call_method(&page, "render", "(Landroid/graphics/Bitmap;Landroid/graphics/Rect;Landroid/graphics/Matrix;I)V", &[JValue::Object(&bmp), JValue::Object(&JObject::null()), JValue::Object(&JObject::null()), JValue::Int(2)])?;
        env.call_method(&page, "close", "()V", &[])?;
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        // SAFETY: o buffer vive até o fim da cópia, que é síncrona
        let buf = unsafe { env.new_direct_byte_buffer(rgba.as_mut_ptr(), rgba.len()) }?;
        env.call_method(&bmp, "copyPixelsToBuffer", "(Ljava/nio/Buffer;)V", &[JValue::Object(&buf)])?;
        env.call_method(&bmp, "recycle", "()V", &[])?;
        Ok((w as u32, h as u32, rgba))
    })
}

/// Permissão comum do Android (como "android.permission.RECORD_AUDIO") já concedida.
pub fn has_permission(name: &str) -> bool {
    with_env(|env, act| {
        let perm = env.new_string(name)?;
        env.call_method(act, "checkSelfPermission", "(Ljava/lang/String;)I", &[JValue::Object(&perm)])?.i()
    }) == Some(0)
}

/// Mostra a pergunta do sistema para a permissão (a resposta vale nas próximas tentativas).
pub fn ask_permission(name: &str) {
    with_env(|env, act| {
        let list = env.new_object_array(1, "java/lang/String", JObject::null())?;
        let s = env.new_string(name)?;
        env.set_object_array_element(&list, 0, s)?;
        env.call_method(act, "requestPermissions", "([Ljava/lang/String;I)V", &[JValue::Object(&list), JValue::Int(2)])?;
        Ok(())
    });
}

/// `ACTION_VIEW` com o endereço e o tipo, para o app do aparelho que souber abrir.
fn start_view(env: &mut jni::JNIEnv, act: &JObject, uri: &JObject, mime: Option<&str>) -> jni::errors::Result<()> {
    let action = env.new_string("android.intent.action.VIEW")?;
    let intent = env.new_object("android/content/Intent", "(Ljava/lang/String;)V", &[JValue::Object(&action)])?;
    match mime {
        Some(m) => {
            let m = env.new_string(m)?;
            env.call_method(&intent, "setDataAndType", "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(uri), JValue::Object(&m)])?;
        }
        None => {
            env.call_method(&intent, "setData", "(Landroid/net/Uri;)Landroid/content/Intent;", &[JValue::Object(uri)])?;
        }
    }
    // FLAG_ACTIVITY_NEW_TASK | FLAG_GRANT_READ_URI_PERMISSION
    env.call_method(&intent, "addFlags", "(I)Landroid/content/Intent;", &[JValue::Int(0x1000_0000 | 1)])?;
    env.call_method(act, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
    Ok(())
}

/// Abre um arquivo no app do aparelho para o tipo dele (galeria, player, leitor de PDF) ou uma pasta no app Arquivos.
/// Falso se nada abriu.
pub fn view(path: &std::path::Path) -> bool {
    if !path.is_dir() {
        // arquivo: numa thread (registrar na MediaStore leva um instante), pelo endereço content:// da MediaStore e com a
        // escolha do app ("Abrir com"); muitos apps recusam file://
        let path = path.to_path_buf();
        std::thread::spawn(move || {
            if with_env(|env, act| view_file(env, act, &path)).is_none() {
                log(&format!("abrir: nada abriu {}", path.display()));
            }
        });
        return true;
    }
    with_env(|env, act| {
        // a pasta pelo provedor do armazenamento: o app Arquivos (DocumentsUI) abre nela
        let rel = path.strip_prefix("/storage/emulated/0").map(|r| r.to_string_lossy().trim_matches('/').to_string()).unwrap_or_default();
        let auth = env.new_string("com.android.externalstorage.documents")?;
        let doc = env.new_string(format!("primary:{rel}"))?;
        let uri = env
            .call_static_method("android/provider/DocumentsContract", "buildDocumentUri", "(Ljava/lang/String;Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&auth), JValue::Object(&doc)])?
            .l()?;
        start_view(env, act, &uri, Some("vnd.android.document/directory"))
    })
    .is_some()
}

/// Abre um arquivo: registra na MediaStore (os resultados das ferramentas ainda não estão lá), acha o endereço dele e
/// pede ao Android a lista de apps que abrem o tipo.
fn view_file(env: &mut jni::JNIEnv, act: &JObject, path: &std::path::Path) -> jni::errors::Result<()> {
    env.with_local_frame(64, |env| {
        let ext = env.new_string(crate::tools::ext_lower(path))?;
        let map = env.call_static_method("android/webkit/MimeTypeMap", "getSingleton", "()Landroid/webkit/MimeTypeMap;", &[])?.l()?;
        let mime = env.call_method(&map, "getMimeTypeFromExtension", "(Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&ext)])?.l()?;
        let mime = if mime.is_null() { "*/*".to_string() } else { String::from(env.get_string(&mime.into())?) };
        let p = env.new_string(path.to_string_lossy())?;
        let paths = env.new_object_array(1, "java/lang/String", &p)?;
        env.call_static_method(
            "android/media/MediaScannerConnection",
            "scanFile",
            "(Landroid/content/Context;[Ljava/lang/String;[Ljava/lang/String;Landroid/media/MediaScannerConnection$OnScanCompletedListener;)V",
            &[JValue::Object(act), JValue::Object(&paths), JValue::Object(&JObject::null()), JValue::Object(&JObject::null())],
        )?;
        // o registro é assíncrono: procura pelo caminho por até 3 s
        let resolver = env.call_method(act, "getContentResolver", "()Landroid/content/ContentResolver;", &[])?.l()?;
        let vol = env.new_string("external")?;
        let files = env.call_static_method("android/provider/MediaStore$Files", "getContentUri", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&vol)])?.l()?;
        let col = env.new_string("_id")?;
        let proj = env.new_object_array(1, "java/lang/String", &col)?;
        let sel = env.new_string("_data=?")?;
        let args = env.new_object_array(1, "java/lang/String", &p)?;
        let mut id = None;
        for _ in 0..15 {
            let c = env
                .call_method(
                    &resolver,
                    "query",
                    "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
                    &[JValue::Object(&files), JValue::Object(&proj), JValue::Object(&sel), JValue::Object(&args), JValue::Object(&JObject::null())],
                )
                .and_then(|c| c.l());
            let _ = env.exception_clear();
            if let Some(c) = c.ok().filter(|c| !c.is_null()) {
                if env.call_method(&c, "moveToFirst", "()Z", &[])?.z()? {
                    id = Some(env.call_method(&c, "getLong", "(I)J", &[JValue::Int(0)])?.j()?);
                }
                let _ = env.call_method(&c, "close", "()V", &[]);
            }
            if id.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let uri = match id {
            Some(id) => {
                // a coleção do tipo (galeria e players preferem estas)
                let kind = match mime.split('/').next().unwrap_or("") {
                    "image" => "images/media",
                    "video" => "video/media",
                    "audio" => "audio/media",
                    _ => "file",
                };
                let u = env.new_string(format!("content://media/external/{kind}/{id}"))?;
                env.call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&u)])?.l()?
            }
            None => {
                // sem registro: file:// (o StrictMode recusaria sem essa troca; o Conver não tem FileProvider)
                let builder = env.new_object("android/os/StrictMode$VmPolicy$Builder", "()V", &[])?;
                let policy = env.call_method(&builder, "build", "()Landroid/os/StrictMode$VmPolicy;", &[])?.l()?;
                env.call_static_method("android/os/StrictMode", "setVmPolicy", "(Landroid/os/StrictMode$VmPolicy;)V", &[JValue::Object(&policy)])?;
                let file = env.new_object("java/io/File", "(Ljava/lang/String;)V", &[JValue::Object(&p)])?;
                env.call_static_method("android/net/Uri", "fromFile", "(Ljava/io/File;)Landroid/net/Uri;", &[JValue::Object(&file)])?.l()?
            }
        };
        let action = env.new_string("android.intent.action.VIEW")?;
        let intent = env.new_object("android/content/Intent", "(Ljava/lang/String;)V", &[JValue::Object(&action)])?;
        let m = env.new_string(&mime)?;
        env.call_method(&intent, "setDataAndType", "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&uri), JValue::Object(&m)])?;
        // FLAG_GRANT_READ_URI_PERMISSION
        env.call_method(&intent, "addFlags", "(I)Landroid/content/Intent;", &[JValue::Int(1)])?;
        let title = env.new_string(crate::i18n::tr("Abrir com"))?;
        let chooser = env
            .call_static_method("android/content/Intent", "createChooser", "(Landroid/content/Intent;Ljava/lang/CharSequence;)Landroid/content/Intent;", &[JValue::Object(&intent), JValue::Object(&title)])?
            .l()?;
        // o próprio Conver fora da lista (ele também abre imagens e vídeos)
        let pkg = env.call_method(act, "getPackageName", "()Ljava/lang/String;", &[])?.l()?;
        let cls = env.new_string("android.app.NativeActivity")?;
        let me = env.new_object("android/content/ComponentName", "(Ljava/lang/String;Ljava/lang/String;)V", &[JValue::Object(&pkg), JValue::Object(&cls)])?;
        let mine = env.new_object_array(1, "android/content/ComponentName", &me)?;
        let k = env.new_string("android.intent.extra.EXCLUDE_COMPONENTS")?;
        env.call_method(&chooser, "putExtra", "(Ljava/lang/String;[Landroid/os/Parcelable;)Landroid/content/Intent;", &[JValue::Object(&k), JValue::Object(&mine)])?;
        // FLAG_ACTIVITY_NEW_TASK | FLAG_GRANT_READ_URI_PERMISSION
        env.call_method(&chooser, "addFlags", "(I)Landroid/content/Intent;", &[JValue::Int(0x1000_0000 | 1)])?;
        env.call_method(act, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&chooser)])?;
        Ok(())
    })
}

/// Abre um link no navegador do aparelho.
pub fn open_url(url: &str) -> bool {
    with_env(|env, act| {
        let u = env.new_string(url)?;
        let uri = env.call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&u)])?.l()?;
        start_view(env, act, &uri, None)
    })
    .is_some()
}

// ------------------------------------------------------------------ compartilhar com o Conver

/// O que chegou por "Compartilhar" (ou "Abrir com") de outro app: arquivos e textos (links). A tela pega a cada quadro.
pub static SHARED_FILES: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());
pub static SHARED_TEXT: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// A tarefa da Activity principal, para trazê-la para a frente quando um compartilhamento chega por outra Activity.
static MAIN_TASK: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

/// Guarda a tarefa da Activity principal (chamado uma vez, no começo).
pub fn remember_task() {
    if let Some(t) = with_env(|env, act| env.call_method(act, "getTaskId", "()I", &[])?.i()) {
        MAIN_TASK.store(t, Ordering::Relaxed);
    }
}

/// Lê o Intent que abriu a Activity de `app` (SEND, SEND_MULTIPLE ou VIEW) e põe o que veio em `SHARED_*`.
/// O Intent é trocado por um vazio, para não ser lido de novo.
pub fn take_intent(app: &AndroidApp) {
    let got = with_env_of(app, |env, act| {
        env.with_local_frame(64, |env| {
            let intent = env.call_method(act, "getIntent", "()Landroid/content/Intent;", &[])?.l()?;
            if intent.is_null() {
                return Ok((Vec::new(), Vec::new()));
            }
            let action = env.call_method(&intent, "getAction", "()Ljava/lang/String;", &[])?.l()?;
            let action = if action.is_null() { String::new() } else { String::from(env.get_string(&action.into())?) };
            let mut uris: Vec<JObject> = Vec::new();
            let mut texts = Vec::new();
            match action.as_str() {
                "android.intent.action.SEND" => {
                    let key = env.new_string("android.intent.extra.TEXT")?;
                    let t = env.call_method(&intent, "getCharSequenceExtra", "(Ljava/lang/String;)Ljava/lang/CharSequence;", &[JValue::Object(&key)])?.l()?;
                    if !t.is_null() {
                        let t = env.call_method(&t, "toString", "()Ljava/lang/String;", &[])?.l()?;
                        texts.push(String::from(env.get_string(&t.into())?));
                    }
                    let key = env.new_string("android.intent.extra.STREAM")?;
                    let u = env.call_method(&intent, "getParcelableExtra", "(Ljava/lang/String;)Landroid/os/Parcelable;", &[JValue::Object(&key)])?.l()?;
                    if !u.is_null() {
                        uris.push(u);
                    }
                }
                "android.intent.action.SEND_MULTIPLE" => {
                    let key = env.new_string("android.intent.extra.STREAM")?;
                    let list = env.call_method(&intent, "getParcelableArrayListExtra", "(Ljava/lang/String;)Ljava/util/ArrayList;", &[JValue::Object(&key)])?.l()?;
                    if !list.is_null() {
                        let n = env.call_method(&list, "size", "()I", &[])?.i()?;
                        for i in 0..n {
                            let u = env.call_method(&list, "get", "(I)Ljava/lang/Object;", &[JValue::Int(i)])?.l()?;
                            if !u.is_null() {
                                uris.push(u);
                            }
                        }
                    }
                }
                "android.intent.action.VIEW" => {
                    let u = env.call_method(&intent, "getData", "()Landroid/net/Uri;", &[])?.l()?;
                    if !u.is_null() {
                        uris.push(u);
                    }
                }
                _ => return Ok((Vec::new(), Vec::new())),
            }
            let mut files = Vec::new();
            for u in &uris {
                match uri_to_file(env, act, u) {
                    Ok(Some(p)) => files.push(p),
                    Ok(None) => {}
                    Err(e) => {
                        let _ = env.exception_clear();
                        log(&format!("compartilhado: {e}"));
                    }
                }
            }
            // não ler de novo (a Activity pode ser recriada com o mesmo Intent)
            let empty = env.new_object("android/content/Intent", "()V", &[])?;
            env.call_method(act, "setIntent", "(Landroid/content/Intent;)V", &[JValue::Object(&empty)])?;
            Ok((files, texts))
        })
    });
    if let Some((files, texts)) = got {
        SHARED_FILES.lock().unwrap().extend(files);
        SHARED_TEXT.lock().unwrap().extend(texts.into_iter().filter(|t| !t.trim().is_empty()));
    }
}

/// Um arquivo de outro app: o caminho de verdade, quando o Android o informa e dá para ler; senão uma cópia em
/// Download/Conver (onde os resultados das ferramentas também ficam à vista).
fn uri_to_file(env: &mut jni::JNIEnv, act: &JObject, uri: &JObject) -> jni::errors::Result<Option<std::path::PathBuf>> {
    let scheme = env.call_method(uri, "getScheme", "()Ljava/lang/String;", &[])?.l()?;
    let scheme = if scheme.is_null() { String::new() } else { String::from(env.get_string(&scheme.into())?) };
    if scheme == "file" {
        let p = env.call_method(uri, "getPath", "()Ljava/lang/String;", &[])?.l()?;
        if p.is_null() {
            return Ok(None);
        }
        return Ok(Some(std::path::PathBuf::from(String::from(env.get_string(&p.into())?))));
    }
    if scheme != "content" {
        return Ok(None);
    }
    let resolver = env.call_method(act, "getContentResolver", "()Landroid/content/ContentResolver;", &[])?.l()?;
    // nome e, se houver, o caminho (coluna _data da MediaStore)
    let (mut name, mut real) = (String::new(), None);
    let cursor = env
        .call_method(
            &resolver,
            "query",
            "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
            &[JValue::Object(uri), JValue::Object(&JObject::null()), JValue::Object(&JObject::null()), JValue::Object(&JObject::null()), JValue::Object(&JObject::null())],
        )
        .ok()
        .and_then(|c| c.l().ok());
    let _ = env.exception_clear();
    if let Some(c) = cursor.filter(|c| !c.is_null()) {
        if env.call_method(&c, "moveToFirst", "()Z", &[])?.z()? {
            for (col, out) in [("_display_name", 0), ("_data", 1)] {
                let k = env.new_string(col)?;
                let i = env.call_method(&c, "getColumnIndex", "(Ljava/lang/String;)I", &[JValue::Object(&k)])?.i()?;
                if i >= 0 {
                    let v = env.call_method(&c, "getString", "(I)Ljava/lang/String;", &[JValue::Int(i)]).and_then(|v| v.l());
                    let _ = env.exception_clear();
                    if let Some(v) = v.ok().filter(|v| !v.is_null()) {
                        let v = String::from(env.get_string(&v.into())?);
                        if out == 0 { name = v } else { real = Some(std::path::PathBuf::from(v)) }
                    }
                }
            }
        }
        let _ = env.call_method(&c, "close", "()V", &[]);
    }
    if let Some(p) = real.filter(|p| std::fs::File::open(p).is_ok()) {
        return Ok(Some(p));
    }
    // cópia pelo descritor do arquivo
    let mode = env.new_string("r")?;
    let pfd = env
        .call_method(&resolver, "openFileDescriptor", "(Landroid/net/Uri;Ljava/lang/String;)Landroid/os/ParcelFileDescriptor;", &[JValue::Object(uri), JValue::Object(&mode)])?
        .l()?;
    if pfd.is_null() {
        return Ok(None);
    }
    let fd = env.call_method(&pfd, "detachFd", "()I", &[])?.i()?;
    if name.trim().is_empty() {
        name = format!("compartilhado_{}", crate::tools::temp_tag());
    }
    let name: String = name.chars().map(|c| if "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let dir = if files_allowed() { crate::tools::user_dir("Downloads").join("Conver") } else { crate::tools::app_dir().join("recebidos") };
    let _ = std::fs::create_dir_all(&dir);
    let dst = crate::tools::unique_path(dir.join(&name));
    use std::os::fd::FromRawFd;
    // SAFETY: o descritor foi solto do ParcelFileDescriptor (detachFd): agora é só nosso
    let mut src = unsafe { std::fs::File::from_raw_fd(fd) };
    let ok = std::fs::File::create(&dst).and_then(|mut f| std::io::copy(&mut src, &mut f)).is_ok();
    Ok(ok.then_some(dst))
}

/// Compartilhamento recebido com o Conver já aberto: o Android abriu outra Activity (na tarefa do outro app).
/// Ela entrega o que veio, traz a tarefa do Conver para a frente e fecha.
pub fn hand_over(app: &AndroidApp) {
    take_intent(app);
    let task = MAIN_TASK.load(Ordering::Relaxed);
    with_env_of(app, |env, act| {
        if task >= 0 {
            let svc = env.new_string("activity")?;
            let am = env.call_method(act, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &[JValue::Object(&svc)])?.l()?;
            env.call_method(&am, "moveTaskToFront", "(II)V", &[JValue::Int(task), JValue::Int(0)])?;
        }
        Ok(())
    });
}

// ------------------------------------------------------------------ seletor de arquivos do Android

/// O que pedir ao seletor do sistema.
pub enum Pick {
    /// Abrir arquivos destes tipos MIME (vazio = todos).
    Open { mimes: Vec<String>, many: bool },
    Folder,
    /// Salvar como: nome sugerido e tipo.
    Save { name: String, mime: String },
}

#[derive(Clone, Copy, PartialEq)]
enum PickKind {
    Open,
    Folder,
    Save,
}

/// Quem espera cada pedido ao seletor (pelo número do pedido).
static PICKS: std::sync::Mutex<Vec<(i32, PickKind, String)>> = std::sync::Mutex::new(Vec::new());
/// Resposta do seletor: (número do pedido, caminhos; vazio = cancelado). Quem pediu entrega por aqui.
pub type PickDone = fn(i32, Vec<std::path::PathBuf>);
static ON_PICK: OnceLock<PickDone> = OnceLock::new();
static BRIDGE: OnceLock<jni::objects::GlobalRef> = OnceLock::new();

/// A classe `ConverBridge` (android/java), carregada da memória: a NativeActivity não tem código Java próprio.
fn bridge(env: &mut jni::JNIEnv, act: &JObject) -> jni::errors::Result<jni::objects::GlobalRef> {
    if let Some(b) = BRIDGE.get() {
        return Ok(b.clone());
    }
    static DEX: &[u8] = include_bytes!("../android/java/classes.dex");
    // o ByteBuffer aponta para uma cópia que nunca é solta (a classe vive enquanto o app roda)
    let bytes: &'static mut [u8] = Box::leak(DEX.to_vec().into_boxed_slice());
    // SAFETY: a memória é estática (vazada acima) e do tamanho informado
    let buf = unsafe { env.new_direct_byte_buffer(bytes.as_mut_ptr(), bytes.len()) }?;
    let parent = env.call_method(act, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])?.l()?;
    let loader = env.new_object("dalvik/system/InMemoryDexClassLoader", "(Ljava/nio/ByteBuffer;Ljava/lang/ClassLoader;)V", &[JValue::Object(&buf), JValue::Object(&parent)])?;
    let name = env.new_string("io.github.jhonygoncalves.conver.ConverBridge")?;
    let class = env.call_method(&loader, "loadClass", "(Ljava/lang/String;)Ljava/lang/Class;", &[JValue::Object(&name)])?.l()?;
    let class = jni::objects::JClass::from(class);
    env.register_native_methods(
        &class,
        &[jni::NativeMethod { name: "result".into(), sig: "(IILandroid/content/Intent;)V".into(), fn_ptr: bridge_result as *mut std::ffi::c_void }],
    )?;
    let global = env.new_global_ref(&class)?;
    let _ = BRIDGE.set(global.clone());
    Ok(global)
}

/// Abre o seletor de arquivos do Android. A resposta chega por `on_done` (numa thread qualquer), com `code`.
/// Falso se não deu para abrir (aí quem pediu usa o navegador do Conver).
pub fn pick(code: i32, what: Pick, on_done: PickDone) -> bool {
    let _ = ON_PICK.set(on_done);
    let kind = match &what {
        Pick::Open { .. } => PickKind::Open,
        Pick::Folder => PickKind::Folder,
        Pick::Save { .. } => PickKind::Save,
    };
    let ok = with_env(|env, act| {
        env.with_local_frame(32, |env| {
            let class = bridge(env, act)?;
            let action = match kind {
                PickKind::Open => "android.intent.action.OPEN_DOCUMENT",
                PickKind::Folder => "android.intent.action.OPEN_DOCUMENT_TREE",
                PickKind::Save => "android.intent.action.CREATE_DOCUMENT",
            };
            let action = env.new_string(action)?;
            let intent = env.new_object("android/content/Intent", "(Ljava/lang/String;)V", &[JValue::Object(&action)])?;
            let opens = env.new_string("android.intent.category.OPENABLE")?;
            match &what {
                Pick::Open { mimes, many } => {
                    env.call_method(&intent, "addCategory", "(Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&opens)])?;
                    let one = if mimes.len() == 1 { mimes[0].as_str() } else { "*/*" };
                    let t = env.new_string(one)?;
                    env.call_method(&intent, "setType", "(Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&t)])?;
                    if mimes.len() > 1 {
                        let arr = env.new_object_array(mimes.len() as i32, "java/lang/String", JObject::null())?;
                        for (i, m) in mimes.iter().enumerate() {
                            let s = env.new_string(m)?;
                            env.set_object_array_element(&arr, i as i32, s)?;
                        }
                        let k = env.new_string("android.intent.extra.MIME_TYPES")?;
                        env.call_method(&intent, "putExtra", "(Ljava/lang/String;[Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&k), JValue::Object(&arr)])?;
                    }
                    let k = env.new_string("android.intent.extra.ALLOW_MULTIPLE")?;
                    env.call_method(&intent, "putExtra", "(Ljava/lang/String;Z)Landroid/content/Intent;", &[JValue::Object(&k), JValue::Bool(*many as u8)])?;
                }
                Pick::Folder => {}
                Pick::Save { name, mime } => {
                    env.call_method(&intent, "addCategory", "(Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&opens)])?;
                    // o tipo pelo nome (o seletor põe a extensão certa e mostra o ícone do tipo)
                    let mut mime = mime.clone();
                    if mime.is_empty() {
                        let ext = env.new_string(crate::tools::ext_lower(std::path::Path::new(name)))?;
                        let map = env.call_static_method("android/webkit/MimeTypeMap", "getSingleton", "()Landroid/webkit/MimeTypeMap;", &[])?.l()?;
                        let m = env.call_method(&map, "getMimeTypeFromExtension", "(Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&ext)])?.l()?;
                        mime = if m.is_null() { "application/octet-stream".into() } else { String::from(env.get_string(&m.into())?) };
                    }
                    let t = env.new_string(&mime)?;
                    env.call_method(&intent, "setType", "(Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&t)])?;
                    let k = env.new_string("android.intent.extra.TITLE")?;
                    let n = env.new_string(name)?;
                    env.call_method(&intent, "putExtra", "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&k), JValue::Object(&n)])?;
                }
            }
            let class = env.new_local_ref(class.as_obj())?;
            let class = jni::objects::JClass::from(class);
            env.call_static_method(&class, "start", "(Landroid/app/Activity;Landroid/content/Intent;I)V", &[JValue::Object(act), JValue::Object(&intent), JValue::Int(code)])?;
            Ok(())
        })
    })
    .is_some();
    if ok {
        let name = match &what {
            Pick::Save { name, .. } => name.clone(),
            _ => String::new(),
        };
        PICKS.lock().unwrap().push((code, kind, name));
    }
    ok
}

/// Chamado pelo `ConverBridge.onActivityResult` (thread da tela do Android): lê os endereços e resolve os caminhos
/// numa thread à parte (pode haver cópia de arquivo grande).
extern "system" fn bridge_result<'a>(mut env: jni::JNIEnv<'a>, _class: jni::objects::JClass<'a>, code: jni::sys::jint, status: jni::sys::jint, data: JObject<'a>) {
    let entry = {
        let mut g = PICKS.lock().unwrap();
        g.iter().position(|p| p.0 == code).map(|i| g.remove(i))
    };
    let Some((code, kind, name)) = entry else { return };
    let done = |paths| {
        if let Some(f) = ON_PICK.get() {
            f(code, paths)
        }
    };
    // RESULT_OK = -1
    if status != -1 || data.is_null() {
        return done(Vec::new());
    }
    let read = (|| -> jni::errors::Result<Vec<String>> {
        let mut out = Vec::new();
        let clip = env.call_method(&data, "getClipData", "()Landroid/content/ClipData;", &[])?.l()?;
        if !clip.is_null() {
            let n = env.call_method(&clip, "getItemCount", "()I", &[])?.i()?;
            for i in 0..n {
                let item = env.call_method(&clip, "getItemAt", "(I)Landroid/content/ClipData$Item;", &[JValue::Int(i)])?.l()?;
                let uri = env.call_method(&item, "getUri", "()Landroid/net/Uri;", &[])?.l()?;
                if !uri.is_null() {
                    let s = env.call_method(&uri, "toString", "()Ljava/lang/String;", &[])?.l()?;
                    out.push(String::from(env.get_string(&s.into())?));
                }
            }
        }
        if out.is_empty() {
            let uri = env.call_method(&data, "getData", "()Landroid/net/Uri;", &[])?.l()?;
            if !uri.is_null() {
                let s = env.call_method(&uri, "toString", "()Ljava/lang/String;", &[])?.l()?;
                out.push(String::from(env.get_string(&s.into())?));
            }
        }
        Ok(out)
    })();
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    let uris = read.unwrap_or_default();
    std::thread::spawn(move || {
        let paths = with_env(|env, act| {
            let mut out = Vec::new();
            for u in &uris {
                let got = env.with_local_frame(32, |env| resolve(env, act, u, kind, &name));
                match got {
                    Ok(Some(p)) => out.push(p),
                    Ok(None) => log(&format!("seletor: sem caminho para {u}")),
                    Err(e) => {
                        let _ = env.exception_clear();
                        log(&format!("seletor: {e}"));
                    }
                }
            }
            Ok(out)
        })
        .unwrap_or_default();
        if let Some(f) = ON_PICK.get() {
            f(code, paths)
        }
    });
}

/// O caminho de verdade por trás de um endereço do seletor (as ferramentas abrem arquivos pelo caminho).
fn resolve(env: &mut jni::JNIEnv, act: &JObject, text: &str, kind: PickKind, name: &str) -> jni::errors::Result<Option<std::path::PathBuf>> {
    let s = env.new_string(text)?;
    let uri = env.call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&s)])?.l()?;
    let auth = env.call_method(&uri, "getAuthority", "()Ljava/lang/String;", &[])?.l()?;
    let auth = if auth.is_null() { String::new() } else { String::from(env.get_string(&auth.into())?) };
    // a identificação do documento ("primary:Download/x.mp4", "image:23", "raw:/storage/...")
    let id = {
        let (method, sig) = if kind == PickKind::Folder { ("getTreeDocumentId", "(Landroid/net/Uri;)Ljava/lang/String;") } else { ("getDocumentId", "(Landroid/net/Uri;)Ljava/lang/String;") };
        let r = env.call_static_method("android/provider/DocumentsContract", method, sig, &[JValue::Object(&uri)]).and_then(|v| v.l());
        let _ = env.exception_clear();
        match r {
            Ok(v) if !v.is_null() => String::from(env.get_string(&v.into())?),
            _ => String::new(),
        }
    };
    let storage = |id: &str| -> Option<std::path::PathBuf> {
        let (vol, rel) = id.split_once(':')?;
        let base = match vol {
            "primary" => "/storage/emulated/0".to_string(),
            "home" => "/storage/emulated/0/Documents".to_string(),
            v => format!("/storage/{v}"),
        };
        Some(std::path::Path::new(&base).join(rel.trim_matches('/')))
    };
    let path = match auth.as_str() {
        "com.android.externalstorage.documents" => storage(&id),
        "com.android.providers.downloads.documents" => {
            if let Some(p) = id.strip_prefix("raw:") {
                Some(std::path::PathBuf::from(p))
            } else if kind == PickKind::Folder && id == "downloads" {
                Some(crate::tools::user_dir("Downloads"))
            } else {
                None
            }
        }
        _ => None,
    };
    match kind {
        PickKind::Folder => Ok(path.filter(|p| p.is_dir())),
        PickKind::Save => {
            if let Some(p) = path {
                // o seletor já criou o arquivo vazio: a ferramenta grava ali do zero
                if std::fs::metadata(&p).is_ok_and(|m| m.len() == 0) {
                    let _ = std::fs::remove_file(&p);
                }
                return Ok(Some(p));
            }
            // lugar sem caminho (nuvem, outro app): grava em Download/Conver com o nome escolhido
            let dir = crate::tools::user_dir("Downloads").join("Conver");
            let _ = std::fs::create_dir_all(&dir);
            Ok(Some(crate::tools::unique_path(dir.join(if name.is_empty() { "arquivo" } else { name }))))
        }
        PickKind::Open => {
            if let Some(p) = path.filter(|p| std::fs::File::open(p).is_ok()) {
                return Ok(Some(p));
            }
            // fotos, vídeos e músicas do provedor de mídia: o endereço da MediaStore tem o caminho (_data)
            let media = id.split_once(':').and_then(|(t, n)| {
                let col = match t {
                    "image" => "images",
                    "video" => "video",
                    "audio" => "audio",
                    "msf" => "file",
                    _ => return None,
                };
                Some(if col == "file" { format!("content://media/external/file/{n}") } else { format!("content://media/external/{col}/media/{n}") })
            });
            if let Some(m) = media {
                let s = env.new_string(m)?;
                let u = env.call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&s)])?.l()?;
                if let Ok(Some(p)) = uri_to_file(env, act, &u) {
                    return Ok(Some(p));
                }
                let _ = env.exception_clear();
            }
            uri_to_file(env, act, &uri)
        }
    }
}
