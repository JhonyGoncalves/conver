//! Utilidades: caminhos, programas externos (ffmpeg / yt-dlp) e formatação.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Encerra o processo já, sem a etapa em que o Windows descarrega as DLLs.
///
/// A API de PDF do Windows (PDF → imagens, PDF pesquisável) desenha as páginas com Direct3D; o driver de vídeo da
/// AMD (atidxx64.dll) quebra quando é descarregado no fim do processo (0xC0000005), e quem chamou o conver-cli
/// recebia erro mesmo com o trabalho feito. Chame só depois que tudo o que importa já terminou (arquivos fechados,
/// ffmpeg encerrado, configuração salva).
pub fn exit_now(code: i32) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    // SAFETY: GetCurrentProcess devolve um pseudo-handle sempre válido para o próprio processo
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        let _ = TerminateProcess(GetCurrentProcess(), code as u32);
    }
    std::process::exit(code) // só se o TerminateProcess falhar
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn which(file: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(file)).find(|c| c.is_file())
}

/// Nome do executável de um programa neste sistema: `ffmpeg.exe` no Windows, `ffmpeg` no Linux.
pub fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// Android: a pasta de bibliotecas nativas do app, onde o instalador extrai o `libconver.so` e os programas que vão
/// junto com nome de biblioteca (`libffmpeg.so`): é o único lugar de onde o Android deixa executar.
#[cfg(target_os = "android")]
pub fn native_dir() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
        let line = maps.lines().find(|l| l.ends_with("/libconver.so"))?;
        let path = PathBuf::from(&line[line.find('/')?..]);
        path.parent().map(Path::to_path_buf)
    })
    .clone()
}

/// Android: o programa `name` (sem extensão) empacotado como `lib<name>.so`.
#[cfg(target_os = "android")]
fn android_tool(name: &str) -> Option<PathBuf> {
    let p = native_dir()?.join(format!("lib{name}.so"));
    p.is_file().then_some(p)
}

/// Procura o programa em `bin\` ao lado do Conver.exe, ao lado dele, e por fim no PATH.
pub fn find_tool(name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    if let Some(p) = android_tool(name) {
        return Some(p);
    }
    let file = exe(name);
    let dir = exe_dir();
    [dir.join("bin").join(&file), dir.join(&file)]
        .into_iter()
        .find(|c| c.is_file())
        .or_else(|| which(&file))
}

/// Arquivo qualquer em `bin\` ao lado do Conver.exe (ou, no desenvolvimento, em `Conver\bin` do projeto).
/// O nome é o do Windows (`whisper\whisper-cli.exe`, `onnxruntime.dll`); no Linux vira `whisper/whisper-cli` e
/// `libonnxruntime.so`, e um programa que não está em `bin` é procurado também no PATH.
pub fn find_tool_file(file: &str) -> Option<PathBuf> {
    let parts: Vec<&str> = file.split(['\\', '/']).filter(|s| !s.is_empty()).collect();
    let (last, dirs) = parts.split_last()?;
    #[cfg(target_os = "android")]
    if let Some(p) = last.strip_suffix(".exe").or_else(|| last.strip_suffix(".dll")).and_then(android_tool) {
        return Some(p);
    }
    #[cfg(windows)]
    let name = last.to_string();
    #[cfg(not(windows))]
    let name = match (last.strip_suffix(".exe"), last.strip_suffix(".dll")) {
        (Some(n), _) => n.to_string(),
        (_, Some(n)) => format!("lib{n}.so"),
        _ => last.to_string(),
    };
    let rel: PathBuf = dirs.iter().collect::<PathBuf>().join(&name);
    let dir = exe_dir();
    let found = [dir.join("bin").join(&rel), dir.join(&rel), PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Conver").join("bin").join(&rel)]
        .into_iter()
        .find(|c| c.is_file());
    #[cfg(not(windows))]
    let found = found.or_else(|| last.ends_with(".exe").then(|| which(&name)).flatten());
    found
}

/// Arquivo de fonte do sistema e o índice dela (num .ttc): no Windows, `win_file` em `Windows\Fonts`; no Linux, o
/// que o fontconfig escolher para `pattern` (como "sans-serif:bold" ou "sans-serif:lang=ja").
#[allow(unused_variables)]
pub fn system_font(win_file: &str, pattern: &str) -> Option<(PathBuf, u32)> {
    #[cfg(windows)]
    {
        let p = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts").join(win_file);
        p.is_file().then_some((p, 0))
    }
    // Android: não há fontconfig; as fontes do sistema têm nomes fixos em /system/fonts (veja /system/etc/fonts.xml)
    #[cfg(target_os = "android")]
    {
        // i18n: fora
        let (file, index) = match pattern {
            "sans-serif" => ("RobotoStatic-Regular.ttf", 0),
            "sans-serif:semibold" => ("DroidSans-Bold.ttf", 0),
            "sans-serif:lang=ja" => ("NotoSansCJK-Regular.ttc", 0),
            "sans-serif:lang=ko" => ("NotoSansCJK-Regular.ttc", 1),
            "sans-serif:lang=zh-cn" => ("NotoSansCJK-Regular.ttc", 2),
            "sans-serif:lang=ar" => ("NotoNaskhArabicUI-Regular.ttf", 0),
            "symbols" => ("NotoSansSymbols-Regular-Subsetted.ttf", 0),
            _ => return None,
        };
        // i18n: dentro
        let p = PathBuf::from("/system/fonts").join(file);
        p.is_file().then_some((p, index))
    }
    #[cfg(all(not(windows), not(target_os = "android")))]
    {
        let out = Command::new("fc-match").args(["-f", "%{file}|%{index}", pattern]).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let (file, index) = text.split_once('|')?;
        let p = PathBuf::from(file);
        p.is_file().then(|| (p, index.trim().parse().unwrap_or(0)))
    }
}

/// O `tar` do sistema (no Windows, o que vem nele desde o 10, que também abre .zip).
pub fn tar() -> PathBuf {
    #[cfg(windows)]
    return std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("System32").join("tar.exe");
    // Linux: o bsdtar abre .zip; o tar do GNU, não
    #[cfg(not(windows))]
    return which("bsdtar").unwrap_or_else(|| PathBuf::from("tar"));
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    which(&exe(name))
}

/// Comando que não abre janela de console.
pub fn command(program: &Path) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Os programas abertos pelo Conver (ffmpeg, whisper, yt-dlp…) terminam junto com ele, mesmo se ele for fechado à força:
/// o processo entra num "job" que encerra todos os filhos quando o último identificador dele se fecha.
pub fn kill_children_on_exit() {
    #[cfg(windows)]
    // SAFETY: só cria um job, ajusta os limites dele e põe o próprio processo dentro; o identificador fica aberto
    // de propósito até o processo terminar.
    unsafe {
        use windows::Win32::System::JobObjects::*;
        let Ok(job) = CreateJobObjectW(None, windows::core::PCWSTR::null()) else { return };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        if SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const std::ffi::c_void, size).is_ok() {
            let _ = AssignProcessToJobObject(job, windows::Win32::System::Threading::GetCurrentProcess());
        }
    }
}

/// Inicia um programa que deve continuar aberto depois do Conver (Explorer, instalador da atualização): fora do job.
pub fn spawn_free(c: &mut Command) -> std::io::Result<std::process::Child> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0100_0000); // CREATE_BREAKAWAY_FROM_JOB
        if let Ok(child) = c.spawn() {
            return Ok(child);
        }
        // num job de outro programa que não deixa sair: abre mesmo assim
        c.creation_flags(0);
    }
    c.spawn()
}

/// Comando para trabalho de fundo (miniaturas, cópias leves): prioridade baixa no Windows, para não roubar a CPU da
/// gravação de tela, da prévia ou do que o usuário estiver fazendo.
pub fn background_command(program: &Path) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000 | 0x0000_0040); // CREATE_NO_WINDOW | IDLE_PRIORITY_CLASS
    }
    c
}

pub fn human_size(n: u64) -> String {
    let mut v = n as f64;
    for unit in ["B", "KB", "MB", "GB"] {
        if v < 1024.0 || unit == "GB" {
            return if unit == "B" { format!("{v:.0} {unit}") } else { format!("{v:.1} {unit}") };
        }
        v /= 1024.0;
    }
    unreachable!()
}

pub fn file_size(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn ext_lower(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Evita sobrescrever: foto.png -> foto (1).png.
/// Marca única para nomes temporários: o número do processo não basta, pois dois trabalhos rodam ao mesmo tempo no
/// mesmo processo e um apagaria ou leria os arquivos do outro.
pub fn temp_tag() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    format!("{}_{n}_{t:08x}", std::process::id())
}

pub fn unique_path(p: PathBuf) -> PathBuf {
    if !p.exists() {
        return p;
    }
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
    (1..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|c| !c.exists())
        .unwrap()
}

/// Caminho de saída: `<pasta>/<nome><sufixo>.<ext>`.
pub fn out_path(src: &Path, out_dir: Option<&Path>, suffix: &str, ext: &str) -> PathBuf {
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let dir = out_dir
        .map(Path::to_path_buf)
        .or_else(|| src.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    unique_path(dir.join(format!("{stem}{suffix}.{ext}")))
}

pub fn open_folder(p: &Path) {
    #[cfg(windows)]
    let _ = spawn_free(Command::new("explorer").arg(explorer_path(p)));
    #[cfg(not(windows))]
    open_path(p);
}

/// Abre um link no navegador padrão.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    let _ = spawn_free(Command::new("explorer").arg(url));
    #[cfg(target_os = "android")]
    crate::android::open_url(url);
    #[cfg(all(not(windows), not(target_os = "android")))]
    let _ = spawn_free(Command::new("xdg-open").arg(url));
}

/// Pasta de dados do Conver (%APPDATA%\Conver).
/// Na versão portátil (arquivo `portatil.txt` ao lado do .exe), fica em `dados\` dentro da pasta do Conver.
pub fn app_dir() -> PathBuf {
    let dir = exe_dir();
    if dir.join("portatil.txt").is_file() {
        return dir.join("dados");
    }
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    // Linux: ~/.local/share/Conver (ou $XDG_DATA_HOME)
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| home().map(|h| h.join(".local").join("share")));
    base.unwrap_or(dir).join("Conver")
}

/// Pasta pessoal do usuário.
pub fn home() -> Option<PathBuf> {
    #[cfg(windows)]
    let v = std::env::var_os("USERPROFILE");
    #[cfg(not(windows))]
    let v = std::env::var_os("HOME");
    v.map(PathBuf::from)
}

/// Pasta pessoal comum (`Videos`, `Pictures`, `Music`, `Documents`, `Downloads`, `Desktop`). No Linux vale a do
/// `user-dirs.dirs` (que pode estar traduzida, como "Vídeos"); sem ela, a de nome em inglês.
pub fn user_dir(name: &str) -> PathBuf {
    // Android: as pastas comuns do armazenamento do aparelho (a pasta pessoal do app é interna e ninguém a vê)
    #[cfg(target_os = "android")]
    {
        let root = std::env::var_os("EXTERNAL_STORAGE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/storage/emulated/0"));
        return root.join(match name {
            "Videos" => "Movies",
            "Downloads" | "Desktop" => "Download",
            n => n,
        });
    }
    #[allow(unreachable_code)]
    let home = home().unwrap_or_else(exe_dir);
    #[cfg(not(windows))]
    {
        let key = match name {
            "Videos" => "VIDEOS",
            "Pictures" => "PICTURES",
            "Music" => "MUSIC",
            "Documents" => "DOCUMENTS",
            "Downloads" => "DOWNLOAD",
            "Desktop" => "DESKTOP",
            _ => "",
        };
        let conf = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
        if let Ok(text) = std::fs::read_to_string(conf.join("user-dirs.dirs")) {
            let want = format!("XDG_{key}_DIR=");
            if let Some(v) = text.lines().find_map(|l| l.trim().strip_prefix(want.as_str())) {
                let v = v.trim().trim_matches('"').replace("$HOME", &home.to_string_lossy());
                return PathBuf::from(v);
            }
        }
    }
    home.join(name)
}

#[cfg(windows)]
#[repr(C)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    millis: u16,
}

#[cfg(windows)]
unsafe extern "system" {
    fn GetLocalTime(st: *mut SystemTime);
}

/// Data e hora locais, "dd/mm/aaaa hh:mm".
pub fn now_string() -> String {
    #[cfg(windows)]
    {
        let mut t = SystemTime { year: 0, month: 0, day_of_week: 0, day: 0, hour: 0, minute: 0, second: 0, millis: 0 };
        // SAFETY: GetLocalTime só preenche a estrutura passada.
        unsafe { GetLocalTime(&mut t) };
        format!("{:02}/{:02}/{} {:02}:{:02}", t.day, t.month, t.year, t.hour, t.minute)
    }
    // Linux: o relógio do sistema mais o fuso (`utc_offset`), convertido em data pelo algoritmo de H. Hinnant
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) + utc_offset();
        let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        format!("{day:02}/{month:02}/{year} {:02}:{:02}", rem / 3600, rem % 3600 / 60)
    }
}

#[cfg(windows)]
unsafe extern "system" {
    fn GetSystemTime(st: *mut SystemTime);
}

/// Dias desde 1970-01-01 para uma data do calendário (algoritmo de H. Hinnant).
#[cfg(windows)]
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Data do calendário para dias desde 1970-01-01.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

/// Diferença entre a hora local e a UTC, em segundos (arredondada a 15 minutos).
fn utc_offset() -> i64 {
    #[cfg(windows)]
    {
        let blank = || SystemTime { year: 0, month: 0, day_of_week: 0, day: 0, hour: 0, minute: 0, second: 0, millis: 0 };
        let (mut l, mut u) = (blank(), blank());
        // SAFETY: as duas funções só preenchem a estrutura passada.
        unsafe {
            GetLocalTime(&mut l);
            GetSystemTime(&mut u);
        }
        let secs = |t: &SystemTime| days_from_civil(t.year as i64, t.month as i64, t.day as i64) * 86_400 + t.hour as i64 * 3600 + t.minute as i64 * 60;
        ((secs(&l) - secs(&u)) as f64 / 900.0).round() as i64 * 900
    }
    // Linux: o fuso do sistema pelo `date +%z` ("-0300"), lido uma vez
    #[cfg(not(windows))]
    {
        static OFFSET: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
        *OFFSET.get_or_init(|| {
            let out = Command::new("date").arg("+%z").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
            let (sign, digits) = match out.strip_prefix('-') {
                Some(d) => (-1, d),
                None => (1, out.trim_start_matches('+')),
            };
            let n: i64 = digits.parse().unwrap_or(0);
            sign * ((n / 100) * 3600 + (n % 100) * 60)
        })
    }
}

/// Data e hora locais (ano, mês, dia, hora, minuto, segundo) de um instante.
pub fn local_parts(t: std::time::SystemTime) -> (i64, u32, u32, u32, u32, u32) {
    let unix = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0) + utc_offset();
    let (y, m, d) = civil_from_days(unix.div_euclid(86_400));
    let s = unix.rem_euclid(86_400);
    (y, m, d, (s / 3600) as u32, (s / 60 % 60) as u32, (s % 60) as u32)
}

/// Abre o arquivo com o programa padrão.
pub fn open_file(p: &Path) {
    open_path(p);
}

/// Caminho como o Explorer aceita: completo, com `\\` e sem o prefixo `\\?\`. Com `/` ou esse prefixo, ele ignora o
/// pedido e abre em Documentos.
#[cfg(windows)]
pub fn explorer_path(p: &Path) -> String {
    // i18n: fora
    let full = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let s = full.to_string_lossy().replace('/', "\\");
    match (s.strip_prefix(r"\\?\UNC\"), s.strip_prefix(r"\\?\")) {
        (Some(unc), _) => format!(r"\\{unc}"),
        (None, Some(local)) => local.to_string(),
        _ => s,
    }
    // i18n: dentro
}

#[cfg(windows)]
/// Argumento de "abrir com o arquivo selecionado". As aspas ficam só em volta do caminho: o `Command::arg` colocaria
/// em volta de tudo, por causa dos espaços, e o Explorer não reconheceria o `/select` e abriria em Documentos.
pub fn select_arg(p: &Path) -> String {
    format!("/select,\"{}\"", explorer_path(p))
}

/// Abre o Explorer com o arquivo selecionado (no Linux, a pasta dele no gerenciador de arquivos).
pub fn show_in_folder(p: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = spawn_free(Command::new("explorer").raw_arg(select_arg(p)));
    }
    // Android: não há "mostrar na pasta" que funcione em todo aparelho; abre o próprio arquivo (com a escolha do app)
    #[cfg(target_os = "android")]
    crate::android::view(p);
    #[cfg(all(not(windows), not(target_os = "android")))]
    {
        // o gerenciador de arquivos do sistema mostra o arquivo escolhido; sem ele, só a pasta
        let uri = format!("file://{}", p.display());
        let shown = Command::new("dbus-send")
            .args(["--session", "--dest=org.freedesktop.FileManager1", "--type=method_call", "/org/freedesktop/FileManager1"])
            .args(["org.freedesktop.FileManager1.ShowItems", &format!("array:string:{uri}"), "string:"])
            .status()
            .is_ok_and(|s| s.success());
        if !shown {
            open_path(p.parent().unwrap_or(p));
        }
    }
}

/// Abre um arquivo ou pasta com o programa padrão do sistema (Explorer no Windows, `xdg-open` no Linux, o app do aparelho no
/// Android).
pub fn open_path(p: &Path) {
    #[cfg(windows)]
    let _ = spawn_free(Command::new("explorer").arg(p));
    #[cfg(target_os = "android")]
    crate::android::view(p);
    #[cfg(all(not(windows), not(target_os = "android")))]
    let _ = spawn_free(Command::new("xdg-open").arg(p));
}

pub fn savings(before: u64, after: u64) -> String {
    let pct = if before > 0 { (1.0 - after as f64 / before as f64) * 100.0 } else { 0.0 };
    let sign = if pct >= 0.0 { "-" } else { "+" };
    format!("{} → {} ({sign}{:.0}%)", human_size(before), human_size(after), pct.abs())
}
