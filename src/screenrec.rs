//! Gravar a tela (inteira, um monitor, uma janela ou uma área) em MP4 com o ffmpeg (gdigrab), com microfone
//! opcional, qualidade e resolução máxima. A pausa grava em trechos que são juntados no fim (sem recomprimir).

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::tools;

#[derive(Clone, PartialEq, Debug)]
pub enum Area {
    TelaInteira,
    /// Título exato da janela.
    Janela(String),
    /// x, y, largura, altura (em pixels da tela).
    Regiao { x: i32, y: i32, w: u32, h: u32 },
}

/// Qualidade do vídeo: quanto mais alta, maior o arquivo.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Quality {
    Alta,
    #[default]
    Media,
    Leve,
}

impl Quality {
    /// (CRF do H.264, preset do x264, kbps do áudio)
    fn params(self) -> (u32, &'static str, u32) {
        match self {
            Quality::Alta => (18, "superfast", 192),
            Quality::Media => (23, "ultrafast", 160),
            Quality::Leve => (30, "ultrafast", 96),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Options {
    pub area: Area,
    pub fps: u32,
    /// Microfone (nome do recorder::devices) ou nenhum.
    pub mic: Option<String>,
    pub cursor: bool,
    pub quality: Quality,
    /// Altura máxima do vídeo (1080, 720…); `None` = a resolução da tela.
    pub max_height: Option<u32>,
}

impl Options {
    #[cfg(test)]
    pub fn new(area: Area) -> Self {
        Options { area, fps: 30, mic: None, cursor: true, quality: Quality::Media, max_height: None }
    }
}

/// Um monitor do Windows, em pixels da tela (o principal começa em 0, 0).
#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub primary: bool,
}

impl Monitor {
    pub fn area(&self) -> Area {
        Area::Regiao { x: self.x, y: self.y, w: self.w, h: self.h }
    }
}

#[cfg(windows)]
/// Monitores ligados: o principal primeiro, depois da esquerda para a direita.
pub fn monitors() -> Vec<Monitor> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
    use windows::Win32::UI::WindowsAndMessaging::SetProcessDPIAware;
    use windows::core::BOOL;
    unsafe extern "system" fn cb(hmon: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        // SAFETY: lp aponta para o Vec criado abaixo, que vive durante toda a enumeração
        let list = unsafe { &mut *(lp.0 as *mut Vec<Monitor>) };
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
            let r = info.rcMonitor;
            list.push(Monitor { x: r.left, y: r.top, w: (r.right - r.left) as u32, h: (r.bottom - r.top) as u32, primary: info.dwFlags & 1 != 0 });
        }
        BOOL(1)
    }
    let mut list: Vec<Monitor> = Vec::new();
    // SAFETY: o callback só usa o ponteiro durante a chamada. Pixels reais também na linha de comando
    // (a janela do Conver já é DPI-aware; o processo da CLI não era).
    unsafe {
        let _ = SetProcessDPIAware();
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut list as *mut _ as isize));
    }
    list.sort_by_key(|m| (!m.primary, m.x, m.y));
    list
}

#[cfg(windows)]
/// Títulos das janelas visíveis (para gravar só uma delas).
pub fn windows() -> Vec<String> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextLengthW, GetWindowTextW, IsIconic, IsWindowVisible};
    use windows::core::BOOL;
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: lp aponta para o Vec criado abaixo, que vive durante toda a enumeração
        let list = unsafe { &mut *(lp.0 as *mut Vec<String>) };
        unsafe {
            if IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
                let n = GetWindowTextLengthW(hwnd);
                if n > 0 {
                    let mut buf = vec![0u16; n as usize + 1];
                    let got = GetWindowTextW(hwnd, &mut buf);
                    let t = String::from_utf16_lossy(&buf[..got as usize]);
                    if !t.trim().is_empty() && t != "Program Manager" && !list.contains(&t) {
                        list.push(t);
                    }
                }
            }
        }
        BOOL(1)
    }
    let mut list: Vec<String> = Vec::new();
    // SAFETY: o callback só usa o ponteiro durante a chamada
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

/// O próprio sistema pergunta o que gravar (Wayland): a tela não escolhe monitor nem janela.
pub fn system_picker() -> bool {
    #[cfg(target_os = "linux")]
    return crate::portal::active();
    #[cfg(not(target_os = "linux"))]
    false
}

/// Wayland: esquece a tela ou janela escolhida, para o sistema perguntar de novo.
pub fn pick_again() {
    #[cfg(target_os = "linux")]
    crate::portal::choose_again();
}

// ------------------------------------------------------------------ prévia

/// Uma imagem reduzida do que vai ser gravado.
pub struct Grab {
    pub width: u32,
    pub height: u32,
    /// RGBA, linha por linha de cima para baixo.
    pub rgba: Vec<u8>,
    /// Tamanho real (em pixels) do que vai ser gravado.
    pub source: (u32, u32),
}

/// Captura a área (tela inteira, a parte de dentro de uma janela ou uma região), reduzida para no máximo `max_w`
/// de largura. A janela é capturada mesmo se estiver coberta por outras (PrintWindow); minimizada ou fechada, `None`.
pub fn grab(area: &Area, max_w: u32) -> Option<Grab> {
    grab_with(area, max_w, false)
}

#[cfg(windows)]
/// Como `grab`; com `cursor`, a seta do mouse entra na cópia da janela (o PrintWindow não desenha o cursor).
pub fn grab_with(area: &Area, max_w: u32, cursor: bool) -> Option<Grab> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GdiFlush, GetDC, HALFTONE, ReleaseDC, SRCCOPY, SelectObject, SetBrushOrgEx, SetStretchBltMode,
        StretchBlt,
    };
    use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetClientRect, GetSystemMetrics, IsIconic, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    use windows::core::PCWSTR;

    // SAFETY: só chamadas GDI com objetos criados aqui, todos liberados antes de sair
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        // de onde copiar: a tela ou uma cópia da janela feita pelo PrintWindow
        let mut window_copy = None;
        let (src, sx, sy, sw, sh) = match area {
            Area::TelaInteira => (
                screen,
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            ),
            Area::Regiao { x, y, w, h } => (screen, *x, *y, (*w).max(16) as i32, (*h).max(16) as i32),
            Area::Janela(title) => {
                let wide: Vec<u16> = title.encode_utf16().chain([0]).collect();
                let found = FindWindowW(PCWSTR::null(), PCWSTR(wide.as_ptr())).ok().filter(|h| !h.is_invalid() && !IsIconic(*h).as_bool());
                let mut rc = RECT::default();
                match found {
                    Some(hwnd) if GetClientRect(hwnd, &mut rc).is_ok() && rc.right > 0 && rc.bottom > 0 => {
                        let mem = CreateCompatibleDC(Some(screen));
                        let bmp = CreateCompatibleBitmap(screen, rc.right, rc.bottom);
                        let old = SelectObject(mem, bmp.into());
                        // 1 = só a parte de dentro (como o gdigrab grava), 2 = também o conteúdo desenhado pela GPU
                        let _ = PrintWindow(hwnd, mem, PRINT_WINDOW_FLAGS(3));
                        if cursor {
                            draw_cursor(hwnd, mem);
                        }
                        window_copy = Some((mem, bmp, old));
                        (mem, 0, 0, rc.right, rc.bottom)
                    }
                    _ => {
                        ReleaseDC(None, screen);
                        return None;
                    }
                }
            }
        };
        let scale = (max_w as f32 / sw.max(1) as f32).min(1.0);
        let (dw, dh) = (((sw as f32 * scale).round() as i32).max(1), ((sh as f32 * scale).round() as i32).max(1));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: dw,
                biHeight: -dh, // de cima para baixo
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut result = None;
        if let Ok(dib) = CreateDIBSection(Some(screen), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let dst = CreateCompatibleDC(Some(screen));
            let old = SelectObject(dst, dib.into());
            SetStretchBltMode(dst, HALFTONE);
            let _ = SetBrushOrgEx(dst, 0, 0, None);
            if StretchBlt(dst, 0, 0, dw, dh, Some(src), sx, sy, sw, sh, SRCCOPY).as_bool() && !bits.is_null() {
                let _ = GdiFlush();
                let bgra = std::slice::from_raw_parts(bits as *const u8, (dw * dh * 4) as usize);
                let rgba: Vec<u8> = bgra.chunks_exact(4).flat_map(|px| [px[2], px[1], px[0], 255]).collect();
                result = Some(Grab { width: dw as u32, height: dh as u32, rgba, source: (sw as u32, sh as u32) });
            }
            SelectObject(dst, old);
            let _ = DeleteDC(dst);
            let _ = DeleteObject(dib.into());
        }
        if let Some((mem, bmp, old)) = window_copy {
            SelectObject(mem, old);
            let _ = DeleteDC(mem);
            let _ = DeleteObject(bmp.into());
        }
        ReleaseDC(None, screen);
        result
    }
}

#[cfg(windows)]
/// Desenha o cursor do mouse, se ele estiver visível, na cópia da parte de dentro da janela.
unsafe fn draw_cursor(hwnd: windows::Win32::Foundation::HWND, dc: windows::Win32::Graphics::Gdi::HDC) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{DeleteObject, ScreenToClient};
    use windows::Win32::UI::WindowsAndMessaging::{CURSOR_SHOWING, CURSORINFO, DI_NORMAL, DrawIconEx, GetCursorInfo, GetIconInfo, HICON, ICONINFO};
    // SAFETY: estruturas preenchidas pelo Windows; os bitmaps do GetIconInfo são liberados aqui
    unsafe {
        let mut ci = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
        if GetCursorInfo(&mut ci).is_err() || ci.flags.0 & CURSOR_SHOWING.0 == 0 || ci.hCursor.is_invalid() {
            return;
        }
        let icon = HICON(ci.hCursor.0);
        let mut info = ICONINFO::default();
        let (hx, hy) = if GetIconInfo(icon, &mut info).is_ok() {
            if !info.hbmMask.is_invalid() {
                let _ = DeleteObject(info.hbmMask.into());
            }
            if !info.hbmColor.is_invalid() {
                let _ = DeleteObject(info.hbmColor.into());
            }
            (info.xHotspot as i32, info.yHotspot as i32)
        } else {
            (0, 0)
        };
        let mut pt = POINT { x: ci.ptScreenPos.x, y: ci.ptScreenPos.y };
        if !ScreenToClient(hwnd, &mut pt).as_bool() {
            return;
        }
        let _ = DrawIconEx(dc, pt.x - hx, pt.y - hy, icon, 0, 0, 0, None, DI_NORMAL);
    }
}

/// Prévia ao vivo: uma thread captura a área algumas vezes por segundo enquanto a tela "Gravar a tela" está aberta,
/// e para sozinha quando ninguém mais olha (`touch` deixa de ser chamado).
pub struct Preview {
    area: Arc<Mutex<Option<Area>>>,
    pub frame: Arc<Mutex<Option<Grab>>>,
    /// A última captura falhou (janela minimizada ou fechada).
    pub missing: Arc<std::sync::atomic::AtomicBool>,
    seen: Arc<Mutex<std::time::Instant>>,
    running: Arc<std::sync::atomic::AtomicBool>,
    /// Gravando: captura menos vezes, para não pesar.
    pub slow: Arc<std::sync::atomic::AtomicBool>,
}

impl Preview {
    pub fn new() -> Self {
        Self {
            area: Arc::default(),
            frame: Arc::default(),
            missing: Arc::default(),
            seen: Arc::new(Mutex::new(std::time::Instant::now())),
            running: Arc::default(),
            slow: Arc::default(),
        }
    }

    /// Chamado a cada quadro da tela: troca a área, se mudou (devolve `true`), e mantém a thread viva.
    pub fn touch(&self, ctx: &eframe::egui::Context, area: Area) -> bool {
        let changed = {
            let mut a = self.area.lock().unwrap();
            let changed = a.as_ref() != Some(&area);
            if changed {
                *a = Some(area);
                *self.frame.lock().unwrap() = None; // não mostra a área antiga enquanto a nova não chega
                self.missing.store(false, Ordering::Relaxed);
            }
            changed
        };
        *self.seen.lock().unwrap() = std::time::Instant::now();
        if self.running.swap(true, Ordering::SeqCst) {
            return changed;
        }
        let (area, frame, missing, seen, running, slow, ctx) = (
            self.area.clone(),
            self.frame.clone(),
            self.missing.clone(),
            self.seen.clone(),
            self.running.clone(),
            self.slow.clone(),
            ctx.clone(),
        );
        std::thread::spawn(move || {
            while seen.lock().unwrap().elapsed() < std::time::Duration::from_millis(1500) {
                let current = area.lock().unwrap().clone();
                if let Some(a) = current {
                    let g = grab(&a, 960);
                    // a área pode ter mudado durante a captura
                    if area.lock().unwrap().as_ref() == Some(&a) {
                        missing.store(g.is_none(), Ordering::Relaxed);
                        if g.is_some() {
                            *frame.lock().unwrap() = g;
                        }
                        ctx.request_repaint();
                    }
                }
                let pause = if slow.load(Ordering::Relaxed) { 500 } else { 200 };
                std::thread::sleep(std::time::Duration::from_millis(pause));
            }
            running.store(false, Ordering::SeqCst);
            // Wayland: solta a tela compartilhada quando ninguém mais olha nem grava
            #[cfg(target_os = "linux")]
            {
                std::thread::sleep(std::time::Duration::from_secs(6));
                crate::portal::release_idle();
            }
        });
        changed
    }
}

#[cfg(windows)]
fn input_args(o: &Options) -> Vec<String> {
    let mut a: Vec<String> = vec!["-f".into(), "gdigrab".into(), "-framerate".into(), o.fps.clamp(5, 60).to_string()];
    a.extend(["-draw_mouse".into(), if o.cursor { "1" } else { "0" }.into()]);
    match &o.area {
        Area::TelaInteira => a.extend(["-i".into(), "desktop".into()]),
        Area::Janela(t) => a.extend(["-i".into(), format!("title={t}")]),
        Area::Regiao { x, y, w, h } => {
            // o H.264 precisa de largura e altura pares
            let (w, h) = ((*w).max(16) & !1, (*h).max(16) & !1);
            a.extend([
                "-offset_x".into(), x.to_string(), "-offset_y".into(), y.to_string(),
                "-video_size".into(), format!("{w}x{h}"), "-i".into(), "desktop".into(),
            ]);
        }
    }
    if let Some(m) = &o.mic {
        a.extend(crate::recorder::dshow_input(m));
    }
    a
}

/// Uma gravação de tela em andamento.
pub struct ScreenRecording {
    child: std::process::Child,
    pub dst: PathBuf,
    elapsed: Arc<AtomicU64>,
    errors: Arc<Mutex<String>>,
    /// Janela: a thread que copia os quadros (PrintWindow) para o ffmpeg, e o pedido de parar.
    feeder: Option<(std::thread::JoinHandle<()>, Arc<std::sync::atomic::AtomicBool>)>,
    /// Tamanho dos quadros de uma janela (os trechos de uma gravação pausada precisam ter o mesmo).
    pub size: Option<(u32, u32)>,
}

impl ScreenRecording {
    pub fn start(o: &Options, dst: &Path, on_tick: impl Fn() + Send + 'static) -> Result<Self, String> {
        Self::start_sized(o, dst, None, on_tick)
    }

    /// `size`: para uma janela, o tamanho dos quadros (senão, o da janela agora).
    pub fn start_sized(o: &Options, dst: &Path, size: Option<(u32, u32)>, on_tick: impl Fn() + Send + 'static) -> Result<Self, String> {
        let ff = tools::find_tool("ffmpeg").ok_or("ffmpeg não encontrado.")?;
        let mut args = vec!["-hide_banner".to_string(), "-y".into(), "-nostats".into(), "-loglevel".into(), "error".into(),
                            "-progress".into(), "pipe:1".into(), "-thread_queue_size".into(), "1024".into()];
        // uma janela é copiada pelo PrintWindow, como na prévia: o gdigrab copia a janela pelo BitBlt, que fica
        // congelado em janelas desenhadas pela GPU (o próprio Conver, navegadores…)
        let window = match &o.area {
            _ if fed(&o.area) => {
                let (w, h) = match size {
                    Some(s) => s,
                    None => {
                        let g = first_grab(o)?;
                        (g.width & !1, g.height & !1)
                    }
                };
                let fps = o.fps.clamp(5, 60).to_string();
                args.extend(["-f", "rawvideo", "-pix_fmt", "rgba", "-video_size"].map(String::from));
                args.push(format!("{w}x{h}"));
                args.extend(["-framerate".into(), fps.clone(), "-use_wallclock_as_timestamps".into(), "1".into(), "-i".into(), "pipe:0".into()]);
                if let Some(m) = &o.mic {
                    args.extend(crate::recorder::dshow_input(m));
                }
                // quadros na hora em que foram copiados; a saída repete ou pula para manter o ritmo
                args.extend(["-fps_mode".into(), "cfr".into(), "-r".into(), fps, "-shortest".into()]);
                Some((w, h))
            }
            _ => {
                args.extend(input_args(o));
                None
            }
        };
        let (crf, preset, akbps) = o.quality.params();
        // largura e altura pares (H.264); com altura máxima, reduz mantendo a proporção
        let scale = match o.max_height {
            Some(h) => format!("scale=-2:trunc(min(ih\\,{h})/2)*2"),
            None => "scale=trunc(iw/2)*2:trunc(ih/2)*2".to_string(),
        };
        args.extend(["-c:v".into(), "libx264".into(), "-preset".into(), preset.into(), "-crf".into(), crf.to_string(), "-pix_fmt".into(), "yuv420p".into(), "-vf".into(), scale]);
        if o.mic.is_some() {
            args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), format!("{akbps}k")]);
        }
        args.extend(["-movflags", "+faststart"].map(String::from));
        let mut child = tools::command(&ff)
            .args(&args)
            .arg(dst)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("não foi possível iniciar o ffmpeg: {e}"))?;
        let elapsed = Arc::new(AtomicU64::new(0));
        let errors: Arc<Mutex<String>> = Arc::default();
        let (out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let e = elapsed.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<u64>().ok()) {
                    e.store(us, Ordering::Relaxed);
                    on_tick();
                }
            }
        });
        let errs = errors.clone();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = err.read_to_string(&mut s);
            *errs.lock().unwrap() = s;
        });
        let feeder = match window {
            Some((w, h)) => {
                let stdin = child.stdin.take().ok_or("sem entrada para o ffmpeg")?;
                let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let (area, fps, cursor, flag) = (o.area.clone(), o.fps.clamp(5, 60), o.cursor, stop.clone());
                let handle = std::thread::spawn(move || feed_window(stdin, &area, w, h, fps, cursor, &flag));
                Some((handle, stop))
            }
            None => None,
        };
        Ok(Self { child, dst: dst.to_path_buf(), elapsed, errors, feeder, size: window })
    }

    /// Janela: para de mandar quadros; o fim da entrada fecha o vídeo.
    fn end_feed(&mut self) {
        if let Some((handle, stop)) = self.feeder.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = handle.join();
        }
    }

    pub fn seconds(&self) -> f64 {
        self.elapsed.load(Ordering::Relaxed) as f64 / 1_000_000.0
    }

    /// Ainda gravando? Se o ffmpeg parou sozinho (janela fechada…), devolve o erro.
    pub fn check(&mut self) -> Result<bool, String> {
        match self.child.try_wait() {
            Ok(None) => Ok(true),
            Ok(Some(s)) if s.success() => Ok(false),
            Ok(Some(_)) => {
                let e = self.errors.lock().unwrap().trim().to_string();
                Err(if e.is_empty() { "a gravação parou.".into() } else { e.lines().last().unwrap_or_default().to_string() })
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// Para com calma ("q") para o MP4 ficar completo.
    pub fn stop(mut self) -> Result<PathBuf, String> {
        self.end_feed();
        if let Some(stdin) = self.child.stdin.as_mut() {
            let _ = stdin.write_all(b"q\n");
            let _ = stdin.flush();
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(50)),
                _ => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break;
                }
            }
        }
        if tools::file_size(&self.dst) == 0 {
            let e = self.errors.lock().unwrap().trim().to_string();
            return Err(if e.is_empty() { "nada foi gravado.".into() } else { e.lines().last().unwrap_or_default().to_string() });
        }
        Ok(self.dst.clone())
    }
}

impl Drop for ScreenRecording {
    fn drop(&mut self) {
        self.end_feed();
        if let Ok(None) = self.child.try_wait() {
            if let Some(stdin) = self.child.stdin.as_mut() {
                let _ = stdin.write_all(b"q\n");
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
            let _ = self.child.kill();
        }
    }
}

/// Os quadros vão para o ffmpeg por esta thread (e não por um dispositivo de captura do ffmpeg): uma janela no
/// Windows, e tudo no Wayland.
fn fed(area: &Area) -> bool {
    #[cfg(target_os = "linux")]
    if crate::portal::active() {
        return true;
    }
    matches!(area, Area::Janela(_))
}

/// O primeiro quadro, para saber o tamanho do vídeo.
fn first_grab(o: &Options) -> Result<Grab, String> {
    #[cfg(target_os = "linux")]
    if crate::portal::active() {
        crate::portal::frame(o.cursor)?;
    }
    grab_with(&o.area, u32::MAX, o.cursor).ok_or_else(|| "a janela está minimizada ou foi fechada.".to_string())
}

/// Copia a janela `fps` vezes por segundo e manda para o ffmpeg em `w`×`h` (se a janela mudar de tamanho, ela é
/// encaixada com bordas pretas; minimizada, repete o último quadro).
fn feed_window(mut stdin: std::process::ChildStdin, area: &Area, w: u32, h: u32, fps: u32, cursor: bool, stop: &std::sync::atomic::AtomicBool) {
    let frame_time = std::time::Duration::from_secs_f64(1.0 / fps as f64);
    let mut frame = vec![0u8; (w * h * 4) as usize];
    let mut next = std::time::Instant::now();
    while !stop.load(Ordering::Relaxed) {
        if let Some(g) = grab_with(area, u32::MAX, cursor) {
            if g.width == w && g.height == h {
                frame = g.rgba;
            } else {
                fit_frame(&g, w, h, &mut frame);
            }
        }
        if stdin.write_all(&frame).is_err() {
            break;
        }
        next += frame_time;
        let now = std::time::Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            // atrasou (cópia lenta): segue do agora, a saída repete quadros
            next = now;
        }
    }
}

/// Encaixa `g` em `w`×`h` (vizinho mais próximo), centralizado, com o resto preto.
fn fit_frame(g: &Grab, w: u32, h: u32, out: &mut [u8]) {
    let k = (w as f32 / g.width.max(1) as f32).min(h as f32 / g.height.max(1) as f32);
    let (nw, nh) = (((g.width as f32 * k) as u32).clamp(1, w), ((g.height as f32 * k) as u32).clamp(1, h));
    let (ox, oy) = ((w - nw) / 2, (h - nh) / 2);
    for px in out.chunks_exact_mut(4) {
        px.copy_from_slice(&[0, 0, 0, 255]);
    }
    for y in 0..nh {
        let sy = ((y as f32 / k) as u32).min(g.height - 1);
        for x in 0..nw {
            let sx = ((x as f32 / k) as u32).min(g.width - 1);
            let si = ((sy * g.width + sx) * 4) as usize;
            let di = (((oy + y) * w + ox + x) * 4) as usize;
            out[di..di + 4].copy_from_slice(&g.rgba[si..si + 4]);
        }
    }
}

// ---------------------------------------------------------------- com pausa

/// Uma gravação que pode ser pausada: cada trecho é um MP4 numa pasta temporária, juntados no fim.
pub struct Session {
    opts: Options,
    pub dst: PathBuf,
    parts_dir: PathBuf,
    parts: Vec<PathBuf>,
    current: Option<ScreenRecording>,
    /// Segundos dos trechos já fechados.
    done: f64,
    on_tick: std::sync::Arc<dyn Fn() + Send + Sync>,
    /// Tamanho dos quadros da janela, igual em todos os trechos.
    size: Option<(u32, u32)>,
}

impl Session {
    pub fn start(o: &Options, dst: &Path, on_tick: impl Fn() + Send + Sync + 'static) -> Result<Self, String> {
        let stamp: String = tools::now_string().chars().filter(|c| c.is_ascii_digit()).collect();
        let parts_dir = std::env::temp_dir().join(format!("conver_gravacao_{stamp}_{}", std::process::id()));
        std::fs::create_dir_all(&parts_dir).map_err(|e| format!("não foi possível criar a pasta temporária: {e}"))?;
        let mut s = Session { opts: o.clone(), dst: dst.to_path_buf(), parts_dir, parts: Vec::new(), current: None, done: 0.0, on_tick: std::sync::Arc::new(on_tick), size: None };
        s.resume()?;
        Ok(s)
    }

    pub fn paused(&self) -> bool {
        self.current.is_none()
    }

    pub fn seconds(&self) -> f64 {
        self.done + self.current.as_ref().map(|r| r.seconds()).unwrap_or(0.0)
    }

    /// Fecha o trecho atual (o MP4 fica completo) e espera o "continuar".
    pub fn pause(&mut self) -> Result<(), String> {
        let Some(rec) = self.current.take() else { return Ok(()) };
        let secs = rec.seconds();
        match rec.stop() {
            Ok(p) => {
                self.done += secs;
                self.parts.push(p);
                Ok(())
            }
            // um trecho curto demais pode sair vazio: não é motivo para perder a gravação
            Err(e) if !self.parts.is_empty() || secs < 1.0 => {
                let _ = e;
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    pub fn resume(&mut self) -> Result<(), String> {
        if self.current.is_some() {
            return Ok(());
        }
        let part = self.parts_dir.join(format!("parte_{:03}.mp4", self.parts.len() + 1));
        let tick = self.on_tick.clone();
        let rec = ScreenRecording::start_sized(&self.opts, &part, self.size, move || tick())?;
        self.size = self.size.or(rec.size);
        self.current = Some(rec);
        Ok(())
    }

    /// Ainda gravando? Se o ffmpeg parou sozinho (janela fechada…), devolve o erro.
    pub fn check(&mut self) -> Result<bool, String> {
        match self.current.as_mut() {
            Some(r) => r.check(),
            None => Ok(true),
        }
    }

    /// Para e junta os trechos no arquivo final.
    pub fn stop(mut self) -> Result<PathBuf, String> {
        self.pause()?;
        let parts: Vec<PathBuf> = self.parts.iter().filter(|p| tools::file_size(p) > 0).cloned().collect();
        let result = match parts.len() {
            0 => Err("nada foi gravado.".to_string()),
            1 => std::fs::rename(&parts[0], &self.dst).or_else(|_| std::fs::copy(&parts[0], &self.dst).map(|_| ())).map_err(|e| e.to_string()).map(|_| self.dst.clone()),
            _ => concat(&parts, &self.dst),
        };
        match result {
            Ok(f) => {
                let _ = std::fs::remove_dir_all(&self.parts_dir);
                Ok(f)
            }
            // a pasta escolhida não aceitou o arquivo (pendrive tirado, disco cheio, pasta protegida): a gravação não se perde
            Err(e) if !parts.is_empty() => Err(match keep_parts(&self.parts_dir) {
                Some(dir) => format!("{e} — os trechos gravados foram guardados em {}", dir.display()),
                None => format!("{e} — os trechos gravados continuam em {}", self.parts_dir.display()),
            }),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&self.parts_dir);
                Err(e)
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // o Conver fechou no meio: guarda o que já foi gravado em vez de jogar fora
        if self.current.is_some() || !self.parts.is_empty() {
            let _ = self.pause();
            let parts: Vec<PathBuf> = self.parts.iter().filter(|p| tools::file_size(p) > 0).cloned().collect();
            let saved = parts.is_empty()
                || self.dst.exists()
                || (if parts.len() == 1 { std::fs::copy(&parts[0], &self.dst).map(|_| self.dst.clone()).map_err(|e| e.to_string()) } else { concat(&parts, &self.dst) }).is_ok();
            if saved {
                let _ = std::fs::remove_dir_all(&self.parts_dir);
            } else {
                keep_parts(&self.parts_dir);
            }
        }
    }
}

/// Leva os trechos de uma gravação que não pôde ser gravada no destino para `Vídeos\Conver\gravacao_recuperada_<data>`.
fn keep_parts(parts_dir: &Path) -> Option<PathBuf> {
    let videos = tools::user_dir("Videos").join("Conver");
    let name = parts_dir.file_name()?.to_string_lossy().replace("conver_gravacao_", "gravacao_recuperada_");
    let dst = tools::unique_path(videos.join(name));
    std::fs::create_dir_all(&videos).ok()?;
    if std::fs::rename(parts_dir, &dst).is_ok() {
        return Some(dst);
    }
    // outro disco: copia e só depois apaga
    std::fs::create_dir_all(&dst).ok()?;
    for e in std::fs::read_dir(parts_dir).ok()?.flatten() {
        std::fs::copy(e.path(), dst.join(e.file_name())).ok()?;
    }
    let _ = std::fs::remove_dir_all(parts_dir);
    Some(dst)
}

/// Junta MP4 com os mesmos codecs, sem recomprimir (concat demuxer do ffmpeg).
fn concat(parts: &[PathBuf], dst: &Path) -> Result<PathBuf, String> {
    let ff = tools::find_tool("ffmpeg").ok_or("ffmpeg não encontrado.")?;
    let list = dst.with_extension("partes.txt");
    let text: String = parts.iter().map(|p| format!("file '{}'\n", p.display().to_string().replace('\'', "'\\''"))).collect();
    std::fs::write(&list, text).map_err(|e| e.to_string())?;
    let out = tools::command(&ff)
        .args(["-hide_banner", "-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i"])
        .arg(&list)
        .args(["-c", "copy", "-movflags", "+faststart"])
        .arg(dst)
        .output()
        .map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&list);
    let out = out?;
    if !out.status.success() || tools::file_size(dst) == 0 {
        let e = String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("falhou").to_string();
        return Err(format!("não foi possível juntar os trechos da gravação: {e}"));
    }
    Ok(dst.to_path_buf())
}

/// Grava por um tempo fixo (usado pela linha de comando e pelo MCP).
pub fn record_for(o: &Options, dst: &Path, seconds: f64, on_progress: &dyn Fn(f32), cancelled: &dyn Fn() -> bool) -> Result<(String, PathBuf), String> {
    let mut rec = ScreenRecording::start(o, dst, || {})?;
    let started = std::time::Instant::now();
    while started.elapsed().as_secs_f64() < seconds && !cancelled() {
        if !rec.check()? {
            break;
        }
        on_progress((started.elapsed().as_secs_f64() / seconds).min(1.0) as f32);
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let secs = rec.seconds();
    let path = rec.stop()?;
    Ok((format!("{} • {}", crate::video::fmt_time(secs.max(started.elapsed().as_secs_f64().min(seconds))), tools::human_size(tools::file_size(&path))), path))
}

// ------------------------------------------------------------------ Linux (X11)
// A tela é gravada pelo x11grab do ffmpeg. No Wayland ele só vê os programas que rodam pelo XWayland; janelas
// avulsas ainda não são listadas (só tela inteira, monitor ou região).

#[cfg(not(windows))]
fn display() -> String {
    std::env::var("DISPLAY").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| ":0".into())
}

/// Monitores ligados (pelo `xrandr --listmonitors`): o principal primeiro, depois da esquerda para a direita.
#[cfg(not(windows))]
pub fn monitors() -> Vec<Monitor> {
    let Ok(out) = std::process::Command::new("xrandr").arg("--listmonitors").output() else { return Vec::new() };
    // " 0: +*HDMI-1 1920/530x1080/300+0+0  HDMI-1"
    let mut list: Vec<Monitor> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            parts.next()?;
            let name = parts.next()?;
            let geo = parts.next()?;
            let (size, pos) = geo.split_once('+')?;
            let (w, h) = size.split_once('x')?;
            let w: u32 = w.split('/').next()?.parse().ok()?;
            let h: u32 = h.split('/').next()?.parse().ok()?;
            let (x, y) = pos.split_once('+')?;
            Some(Monitor { x: x.parse().ok()?, y: y.parse().ok()?, w, h, primary: name.contains('*') })
        })
        .collect();
    // sem um marcado como principal (WSLg, alguns Wayland), o primeiro da lista faz esse papel
    if !list.iter().any(|m| m.primary) {
        if let Some(m) = list.first_mut() {
            m.primary = true;
        }
    }
    list.sort_by_key(|m| (!m.primary, m.x));
    list
}

/// Janelas abertas: ainda não no Linux.
#[cfg(not(windows))]
pub fn windows() -> Vec<String> {
    Vec::new()
}

/// A tela inteira (todos os monitores juntos), em pixels.
#[cfg(not(windows))]
fn screen_size() -> (u32, u32) {
    let ms = monitors();
    let w = ms.iter().map(|m| m.x.max(0) as u32 + m.w).max().unwrap_or(1920);
    let h = ms.iter().map(|m| m.y.max(0) as u32 + m.h).max().unwrap_or(1080);
    (w, h)
}

/// x, y, largura e altura do que vai ser gravado (pares, como o H.264 pede).
#[cfg(not(windows))]
fn region(area: &Area) -> Option<(i32, i32, u32, u32)> {
    match area {
        Area::TelaInteira => {
            let (w, h) = screen_size();
            Some((0, 0, w & !1, h & !1))
        }
        Area::Regiao { x, y, w, h } => Some((*x, *y, (*w).max(16) & !1, (*h).max(16) & !1)),
        Area::Janela(_) => None,
    }
}

/// Como `grab`: um quadro do x11grab (ou, no Wayland, da tela compartilhada pelo portal), reduzido para no máximo
/// `max_w` de largura.
#[cfg(not(windows))]
pub fn grab_with(area: &Area, max_w: u32, cursor: bool) -> Option<Grab> {
    #[cfg(target_os = "linux")]
    if crate::portal::active() {
        return portal_grab(area, max_w, cursor);
    }
    let (x, y, w, h) = region(area)?;
    let (ow, oh) = if w > max_w { (max_w & !1, ((h as u64 * max_w as u64 / w as u64) as u32).max(2) & !1) } else { (w, h) };
    let ff = tools::find_tool("ffmpeg")?;
    let out = tools::command(&ff)
        .args(["-hide_banner", "-loglevel", "error", "-f", "x11grab", "-draw_mouse", if cursor { "1" } else { "0" }, "-video_size", &format!("{w}x{h}")])
        .args(["-i", &format!("{}+{x},{y}", display()), "-frames:v", "1", "-vf", &format!("scale={ow}:{oh}"), "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .output()
        .ok()?;
    (out.stdout.len() == (ow * oh * 4) as usize).then(|| Grab { width: ow, height: oh, rgba: out.stdout, source: (w, h) })
}

#[cfg(not(windows))]
fn input_args(o: &Options) -> Vec<String> {
    let mut a: Vec<String> = vec!["-f".into(), "x11grab".into(), "-framerate".into(), o.fps.clamp(5, 60).to_string()];
    a.extend(["-draw_mouse".into(), if o.cursor { "1" } else { "0" }.into()]);
    let (x, y, w, h) = region(&o.area).unwrap_or((0, 0, 1920, 1080));
    a.extend(["-video_size".into(), format!("{w}x{h}"), "-i".into(), format!("{}+{x},{y}", display())]);
    if let Some(m) = &o.mic {
        a.extend(crate::recorder::dshow_input(m));
    }
    a
}

/// Wayland: o quadro mais recente da tela compartilhada; uma área é recortada dele (em pixels da área de trabalho).
#[cfg(target_os = "linux")]
fn portal_grab(area: &Area, max_w: u32, cursor: bool) -> Option<Grab> {
    let f = crate::portal::frame(cursor).ok()?;
    let (x0, y0, w, h) = match area {
        Area::Regiao { x, y, w, h } => {
            let x0 = (x - f.pos.0).clamp(0, f.w as i32 - 16) as u32;
            let y0 = (y - f.pos.1).clamp(0, f.h as i32 - 16) as u32;
            (x0, y0, (*w).clamp(16, f.w - x0) & !1, (*h).clamp(16, f.h - y0) & !1)
        }
        _ => (0, 0, f.w, f.h),
    };
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for row in y0..y0 + h {
        let i = ((row * f.w + x0) * 4) as usize;
        rgba.extend_from_slice(&f.rgba[i..i + (w * 4) as usize]);
    }
    if w <= max_w {
        return Some(Grab { width: w, height: h, rgba, source: (w, h) });
    }
    let img = image::RgbaImage::from_raw(w, h, rgba)?;
    let (ow, oh) = (max_w.max(2), ((h as u64 * max_w as u64 / w as u64) as u32).max(2));
    let small = image::imageops::thumbnail(&img, ow, oh);
    Some(Grab { width: ow, height: oh, rgba: small.into_raw(), source: (w, h) })
}
