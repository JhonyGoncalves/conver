//! Ações no Windows para a aba Otimizar: serviços, plano de energia, prioridade e fechar programas, e o ajudante
//! que roda como administrador (`Conver.exe --otimizar-admin <pedido.json>`): o Windows pergunta uma vez, o ajudante
//! faz a lista toda e escreve o resultado ao lado do pedido. No Modo foco ele fica esperando o fim (`hold`) para
//! religar o que parou, mesmo se o Conver fechar.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Uma ação que precisa de administrador.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Act {
    /// Para o serviço (e, no `hold`, liga de novo no fim se estava rodando).
    Stop(String),
    Start(String),
    /// Tipo de início: 2 automático, 3 manual, 4 desativado.
    StartType(String, u32),
    /// Esvazia a memória em espera.
    Purge,
    RestorePoint,
    /// Tarefa agendada (caminho completo), ligar ou desligar.
    Task(String, bool),
    /// Valor DWORD em HKLM (chave, nome); `None` apaga.
    Dword(String, String, Option<u32>),
    /// Valor binário em HKLM; `None` apaga.
    Binary(String, String, Option<Vec<u8>>),
    /// Compacta um disco virtual (.vhdx do WSL).
    Compact(String),
}

#[derive(Serialize, Deserialize)]
struct Request {
    acts: Vec<Act>,
    /// Modo foco: espera este arquivo aparecer (ou o Conver fechar) e religa os serviços parados.
    hold: Option<Hold>,
}

#[derive(Serialize, Deserialize)]
struct Hold {
    parent: u32,
    stop_file: PathBuf,
}

/// Resultado de cada ação: deu certo e o que dizer.
pub type Log = Vec<(bool, String)>;

fn work_dir() -> PathBuf {
    let d = crate::tools::app_dir().join("otimizar");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Roda as ações como administrador e espera o fim. `Err` = a pessoa recusou ou o Windows não deixou.
pub fn elevated(acts: Vec<Act>) -> Result<Log, String> {
    let req = work_dir().join(format!("pedido_{}.json", crate::tools::temp_tag()));
    let res = result_path(&req);
    std::fs::write(&req, serde_json::to_vec(&Request { acts, hold: None }).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let r = launch(&req, true);
    let log = r.and_then(|_| read_result(&res));
    let _ = std::fs::remove_file(&req);
    let _ = std::fs::remove_file(&res);
    log
}

/// Modo foco: faz as ações e deixa o ajudante esperando. Devolve o resultado e o arquivo que encerra a espera.
pub fn elevated_hold(acts: Vec<Act>) -> Result<(Log, PathBuf), String> {
    let tag = crate::tools::temp_tag();
    let req = work_dir().join(format!("foco_{tag}.json"));
    let stop = work_dir().join(format!("foco_{tag}.fim"));
    let res = result_path(&req);
    let hold = Hold { parent: std::process::id(), stop_file: stop.clone() };
    std::fs::write(&req, serde_json::to_vec(&Request { acts, hold: Some(hold) }).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    launch(&req, false)?;
    // o resultado da primeira parte chega enquanto o ajudante continua esperando
    let until = Instant::now() + Duration::from_secs(90);
    while !res.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(200));
    }
    let log = read_result(&res);
    let _ = std::fs::remove_file(&req);
    let _ = std::fs::remove_file(&res);
    log.map(|l| (l, stop))
}

fn result_path(req: &Path) -> PathBuf {
    req.with_extension("resultado.json")
}

fn read_result(res: &Path) -> Result<Log, String> {
    let data = std::fs::read(res).map_err(|_| crate::i18n::tr("O ajudante de administrador não respondeu."))?;
    serde_json::from_slice(&data).map_err(|e| e.to_string())
}

#[cfg(windows)]
fn launch(req: &Path, wait: bool) -> Result<(), String> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::core::{HSTRING, w};
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let file = HSTRING::from(exe.as_os_str());
    let params = HSTRING::from(format!("--otimizar-admin \"{}\"", req.display()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpParameters: windows::core::PCWSTR(params.as_ptr()),
        nShow: 0,
        ..Default::default()
    };
    // SAFETY: estrutura preenchida com cadeias que vivem até o fim da função; o processo devolvido é fechado aqui.
    unsafe {
        if ShellExecuteExW(&mut info).is_err() {
            return Err(crate::i18n::tr("A permissão de administrador foi recusada."));
        }
        if !info.hProcess.is_invalid() {
            if wait {
                WaitForSingleObject(info.hProcess, INFINITE);
            }
            let _ = CloseHandle(info.hProcess);
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn launch(_req: &Path, _wait: bool) -> Result<(), String> {
    Err("Windows".into())
}

/// Entrada do ajudante (`--otimizar-admin <pedido>`), já como administrador.
pub fn admin_main(args: &[String]) -> i32 {
    let Some(req_path) = args.first().map(PathBuf::from) else { return 2 };
    let Ok(req) = std::fs::read(&req_path).ok().and_then(|d| serde_json::from_slice::<Request>(&d).ok()).ok_or(()) else { return 2 };
    let mut log = Log::new();
    let mut stopped = Vec::new();
    for a in &req.acts {
        let r = run_act(a);
        if let (Act::Stop(name), Ok(true)) = (a, &r) {
            stopped.push(name.clone());
        }
        log.push(match r {
            Ok(_) => (true, describe(a)),
            Err(e) => (false, format!("{}: {e}", describe(a))),
        });
    }
    let _ = std::fs::write(result_path(&req_path), serde_json::to_vec(&log).unwrap_or_default());
    if let Some(h) = req.hold {
        wait_end(h.parent, &h.stop_file);
        for s in stopped {
            let _ = run_act(&Act::Start(s));
        }
        let _ = std::fs::remove_file(&h.stop_file);
    }
    0
}

/// Espera o arquivo de fim ou o Conver fechar.
fn wait_end(parent: u32, stop: &Path) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
        // SAFETY: espera no identificador do processo pai e o fecha no fim.
        unsafe {
            let h = OpenProcess(PROCESS_SYNCHRONIZE, false, parent).ok();
            loop {
                if stop.exists() {
                    break;
                }
                match h {
                    Some(h) if WaitForSingleObject(h, 1000) == WAIT_OBJECT_0 => break,
                    Some(_) => {}
                    None => std::thread::sleep(Duration::from_millis(1000)),
                }
            }
            if let Some(h) = h {
                let _ = CloseHandle(h);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (parent, stop);
    }
}

fn describe(a: &Act) -> String {
    use crate::i18n::tr;
    match a {
        Act::Stop(s) => tr(format!("Parar o serviço {s}")),
        Act::Start(s) => tr(format!("Ligar o serviço {s}")),
        Act::StartType(s, t) => tr(format!("Serviço {s}: {}", start_name(*t))),
        Act::Purge => tr("Esvaziar a memória em espera"),
        Act::RestorePoint => tr("Ponto de restauração"),
        Act::Task(t, on) => tr(format!("{}: {}", if *on { "Ligar a tarefa" } else { "Desligar a tarefa" }, t.rsplit('\\').next().unwrap_or(t))),
        Act::Dword(_, n, _) | Act::Binary(_, n, _) => tr(format!("Registro: {n}")),
        Act::Compact(p) => tr(format!("Compactar {}", Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())),
    }
}

pub fn start_name(t: u32) -> &'static str {
    match t {
        0 | 1 | 2 => "automático",
        3 => "manual",
        _ => "desativado",
    }
}

/// Faz uma ação. `Ok(true)` em `Stop` = estava rodando e parou.
fn run_act(a: &Act) -> Result<bool, String> {
    match a {
        Act::Stop(s) => svc::stop(s),
        Act::Start(s) => svc::start(s).map(|_| true),
        Act::StartType(s, t) => svc::set_start(s, *t).map(|_| true),
        Act::Purge => purge().map(|_| true),
        Act::RestorePoint => restore_point().map(|_| true),
        Act::Task(t, on) => {
            let ok = crate::tools::command(Path::new("schtasks")).args(["/Change", "/TN", t, if *on { "/Enable" } else { "/Disable" }]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
            if ok { Ok(true) } else { Err(crate::i18n::tr("não encontrada")) }
        }
        Act::Dword(k, n, v) => reg_dword(k, n, *v).map(|_| true),
        Act::Binary(k, n, v) => reg_binary(k, n, v.as_deref()).map(|_| true),
        Act::Compact(p) => compact(p).map(|_| true),
    }
}

#[cfg(windows)]
fn reg_dword(key: &str, name: &str, v: Option<u32>) -> Result<(), String> {
    let hk = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    match v {
        Some(v) => hk.create_subkey(key).and_then(|(k, _)| k.set_value(name, &v)).map_err(|e| e.to_string()),
        None => match hk.open_subkey_with_flags(key, winreg::enums::KEY_SET_VALUE) {
            Ok(k) => {
                let _ = k.delete_value(name);
                Ok(())
            }
            Err(_) => Ok(()),
        },
    }
}

#[cfg(windows)]
fn reg_binary(key: &str, name: &str, v: Option<&[u8]>) -> Result<(), String> {
    let hk = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
    match v {
        Some(v) => hk
            .create_subkey(key)
            .and_then(|(k, _)| k.set_raw_value(name, &winreg::RegValue { bytes: v.to_vec().into(), vtype: winreg::enums::REG_BINARY }))
            .map_err(|e| e.to_string()),
        None => {
            if let Ok(k) = hk.open_subkey_with_flags(key, winreg::enums::KEY_SET_VALUE) {
                let _ = k.delete_value(name);
            }
            Ok(())
        }
    }
}

#[cfg(not(windows))]
fn reg_dword(_: &str, _: &str, _: Option<u32>) -> Result<(), String> {
    Err("Windows".into())
}

#[cfg(not(windows))]
fn reg_binary(_: &str, _: &str, _: Option<&[u8]>) -> Result<(), String> {
    Err("Windows".into())
}

// i18n: fora
fn restore_point() -> Result<(), String> {
    let out = crate::tools::command(Path::new("powershell"))
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", "Checkpoint-Computer -Description 'Conver - Clean Windows' -RestorePointType MODIFY_SETTINGS"])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(crate::i18n::tr("não criado (a Proteção do sistema pode estar desligada)"))
    }
}

fn compact(path: &str) -> Result<(), String> {
    let script = std::env::temp_dir().join(format!("conver_compactar_{}.txt", crate::tools::temp_tag()));
    std::fs::write(&script, format!("select vdisk file=\"{path}\"\r\nattach vdisk readonly\r\ncompact vdisk\r\ndetach vdisk\r\n")).map_err(|e| e.to_string())?;
    let ok = crate::tools::command(Path::new("diskpart")).arg("/s").arg(&script).status().map(|s| s.success()).unwrap_or(false);
    let _ = std::fs::remove_file(&script);
    if ok { Ok(()) } else { Err(crate::i18n::tr("o diskpart falhou")) }
}
// i18n: dentro

/// Esvazia a lista de memória em espera (como o RAMMap): precisa do privilégio de perfil do sistema.
#[cfg(windows)]
fn purge() -> Result<(), String> {
    use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
    use windows::Win32::Security::{AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{s, w};
    type NtSet = unsafe extern "system" fn(u32, *const std::ffi::c_void, u32) -> i32;
    // SAFETY: liga o privilégio no próprio token e chama a função do ntdll com o comando 4 (MemoryPurgeStandbyList).
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).map_err(|e| e.to_string())?;
        let mut luid = LUID::default();
        LookupPrivilegeValueW(None, w!("SeProfileSingleProcessPrivilege"), &mut luid).map_err(|e| e.to_string())?;
        let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
        let _ = AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None);
        let _ = CloseHandle(token);
        let ntdll = GetModuleHandleW(w!("ntdll.dll")).map_err(|e| e.to_string())?;
        let f = GetProcAddress(ntdll, s!("NtSetSystemInformation")).ok_or("ntdll")?;
        let f: NtSet = std::mem::transmute(f);
        let cmd: u32 = 4;
        let st = f(80, (&cmd as *const u32).cast(), 4);
        if st == 0 { Ok(()) } else { Err(format!("0x{:08X}", st as u32)) }
    }
}

#[cfg(not(windows))]
fn purge() -> Result<(), String> {
    Err("Windows".into())
}

/// Serviços do Windows (consulta sem administrador; mudanças pelo ajudante).
pub mod svc {
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct State {
        pub start: u32,
        pub running: bool,
        pub pid: u32,
    }

    #[cfg(windows)]
    use windows::Win32::System::Services::*;

    #[cfg(windows)]
    struct Handle(SC_HANDLE);

    #[cfg(windows)]
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: identificador aberto por `open`.
            unsafe {
                let _ = CloseServiceHandle(self.0);
            }
        }
    }

    #[cfg(windows)]
    fn open(name: &str, access: u32) -> Result<(Handle, Handle), String> {
        use windows::core::{HSTRING, PCWSTR};
        // SAFETY: abre o gerenciador e o serviço; os dois fecham no `Drop`.
        unsafe {
            let scm = Handle(OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT).map_err(|e| e.message())?);
            let s = OpenServiceW(scm.0, &HSTRING::from(name), access).map_err(|e| e.message())?;
            Ok((scm, Handle(s)))
        }
    }

    /// Tipo de início e se está rodando; `None` = não existe neste Windows.
    #[cfg(windows)]
    pub fn state(name: &str) -> Option<State> {
        let (_scm, h) = open(name, SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS).ok()?;
        // SAFETY: buffers locais do tamanho informado às funções.
        unsafe {
            let mut buf = vec![0u64; 1024];
            let mut need = 0u32;
            QueryServiceConfigW(h.0, Some(buf.as_mut_ptr().cast()), (buf.len() * 8) as u32, &mut need).ok()?;
            let cfg = &*(buf.as_ptr().cast::<QUERY_SERVICE_CONFIGW>());
            let mut st = SERVICE_STATUS_PROCESS::default();
            let mut need2 = 0u32;
            let bytes = std::slice::from_raw_parts_mut((&mut st as *mut SERVICE_STATUS_PROCESS).cast::<u8>(), std::mem::size_of::<SERVICE_STATUS_PROCESS>());
            let ok = QueryServiceStatusEx(h.0, SC_STATUS_PROCESS_INFO, Some(bytes), &mut need2).is_ok();
            Some(State { start: cfg.dwStartType.0, running: ok && st.dwCurrentState == SERVICE_RUNNING, pid: if ok { st.dwProcessId } else { 0 } })
        }
    }

    #[cfg(not(windows))]
    pub fn state(_name: &str) -> Option<State> {
        None
    }

    /// Quantos serviços rodam em cada processo (para saber se a memória do processo é só de um).
    #[cfg(windows)]
    pub fn per_process() -> std::collections::HashMap<u32, u32> {
        let mut map = std::collections::HashMap::new();
        // SAFETY: duas chamadas (tamanho e dados) num buffer alinhado; as cadeias apontam para dentro dele.
        unsafe {
            let Ok(scm) = OpenSCManagerW(windows::core::PCWSTR::null(), windows::core::PCWSTR::null(), SC_MANAGER_ENUMERATE_SERVICE) else { return map };
            let scm = Handle(scm);
            let (mut need, mut count, mut resume) = (0u32, 0u32, 0u32);
            let _ = EnumServicesStatusExW(scm.0, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_ACTIVE, None, &mut need, &mut count, Some(&mut resume), windows::core::PCWSTR::null());
            let mut buf = vec![0u64; need as usize / 8 + 64];
            resume = 0;
            let bytes = std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 8);
            if EnumServicesStatusExW(scm.0, SC_ENUM_PROCESS_INFO, SERVICE_WIN32, SERVICE_ACTIVE, Some(bytes), &mut need, &mut count, Some(&mut resume), windows::core::PCWSTR::null()).is_err() {
                return map;
            }
            let items = std::slice::from_raw_parts(buf.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize);
            for it in items {
                *map.entry(it.ServiceStatusProcess.dwProcessId).or_insert(0) += 1;
            }
        }
        map
    }

    #[cfg(not(windows))]
    pub fn per_process() -> std::collections::HashMap<u32, u32> {
        Default::default()
    }

    #[cfg(windows)]
    pub fn set_start(name: &str, t: u32) -> Result<(), String> {
        use windows::core::PCWSTR;
        let (_scm, h) = open(name, SERVICE_CHANGE_CONFIG)?;
        // SAFETY: muda só o tipo de início (o resto fica SERVICE_NO_CHANGE / nulo).
        unsafe {
            ChangeServiceConfigW(
                h.0,
                ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
                SERVICE_START_TYPE(t),
                SERVICE_ERROR(SERVICE_NO_CHANGE),
                PCWSTR::null(),
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
            )
            .map_err(|e| e.message())
        }
    }

    /// Para o serviço e espera até 15 s. `Ok(true)` = estava rodando.
    #[cfg(windows)]
    pub fn stop(name: &str) -> Result<bool, String> {
        let Some(st) = state(name) else { return Err(crate::i18n::tr("não existe")) };
        if !st.running {
            return Ok(false);
        }
        let (_scm, h) = open(name, SERVICE_STOP | SERVICE_QUERY_STATUS)?;
        // SAFETY: estrutura local para o retorno do comando.
        unsafe {
            let mut s = SERVICE_STATUS::default();
            ControlService(h.0, SERVICE_CONTROL_STOP, &mut s).map_err(|e| e.message())?;
        }
        let until = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while state(name).is_some_and(|s| s.running) && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        Ok(true)
    }

    #[cfg(windows)]
    pub fn start(name: &str) -> Result<(), String> {
        let (_scm, h) = open(name, SERVICE_START)?;
        // SAFETY: liga o serviço sem argumentos.
        unsafe { StartServiceW(h.0, None).map_err(|e| e.message()) }
    }

    #[cfg(not(windows))]
    pub fn set_start(_: &str, _: u32) -> Result<(), String> {
        Err("Windows".into())
    }
    #[cfg(not(windows))]
    pub fn stop(_: &str) -> Result<bool, String> {
        Err("Windows".into())
    }
    #[cfg(not(windows))]
    pub fn start(_: &str) -> Result<(), String> {
        Err("Windows".into())
    }
}

// ---------------------------------------------------------------- sem administrador

/// GUID de um texto do powercfg ("GUID do Esquema de Energia: 381b4222-… (Equilibrado)").
fn guid_in(s: &str) -> Option<String> {
    s.split(|c: char| !(c.is_ascii_hexdigit() || c == '-')).find(|w| w.len() == 36 && w.matches('-').count() == 4).map(str::to_lowercase)
}

fn powercfg(args: &[&str]) -> String {
    crate::tools::command(Path::new("powercfg")).args(args).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

pub fn power_active() -> Option<String> {
    guid_in(&powercfg(&["/getactivescheme"]))
}

pub fn power_set(guid: &str) -> bool {
    crate::tools::command(Path::new("powercfg")).args(["/setactive", guid]).status().is_ok_and(|s| s.success())
}

const HIGH: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
const ULTIMATE: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";

/// O plano de alto desempenho (ou o "desempenho máximo", se existir); cria o de alto desempenho se o Windows o escondeu.
pub fn power_high() -> Option<String> {
    let list = powercfg(&["/list"]).to_lowercase();
    let schemes: Vec<String> = list.lines().filter_map(guid_in).collect();
    if let Some(g) = schemes.iter().find(|g| *g == HIGH) {
        return Some(g.clone());
    }
    // cópias do "desempenho máximo" têm outro GUID: acha pelo nome não dá (muda com o idioma); usa o original se houver
    if let Some(g) = schemes.iter().find(|g| *g == ULTIMATE) {
        return Some(g.clone());
    }
    guid_in(&powercfg(&["-duplicatescheme", HIGH]))
}

/// Pede para os programas com estes nomes fecharem (como clicar no X) e espera até 8 s. Devolve os que ficaram.
pub fn close_programs(names: &[String]) -> Vec<String> {
    let targets: Vec<(u32, String)> = crate::sysmon::processes().into_iter().filter(|(pid, n)| *pid != std::process::id() && names.iter().any(|w| exe_eq(w, n))).collect();
    if targets.is_empty() {
        return Vec::new();
    }
    #[cfg(windows)]
    post_close(&targets.iter().map(|(p, _)| *p).collect::<Vec<_>>());
    let until = Instant::now() + Duration::from_secs(8);
    loop {
        let alive: Vec<String> = alive_of(names);
        if alive.is_empty() || Instant::now() >= until {
            return alive;
        }
        std::thread::sleep(Duration::from_millis(400));
    }
}

/// Nomes (sem ".exe") destes programas que ainda estão rodando.
pub fn alive_of(names: &[String]) -> Vec<String> {
    let mut v: Vec<String> = crate::sysmon::processes().into_iter().filter(|(pid, n)| *pid != std::process::id() && names.iter().any(|w| exe_eq(w, n))).map(|(_, n)| n.trim_end_matches(".exe").to_string()).collect();
    v.sort();
    v.dedup();
    v
}

/// "Chrome", "chrome.exe" e "chrome" são o mesmo programa.
pub fn exe_eq(a: &str, b: &str) -> bool {
    let n = |s: &str| s.trim().to_lowercase().trim_end_matches(".exe").to_string();
    n(a) == n(b)
}

#[cfg(windows)]
fn post_close(pids: &[u32]) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE};
    struct Ctx<'a> {
        pids: &'a [u32],
        found: Vec<HWND>,
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> windows::core::BOOL {
        // SAFETY: `l` aponta para o `Ctx` vivo durante o EnumWindows.
        unsafe {
            let ctx = &mut *(l.0 as *mut Ctx);
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if ctx.pids.contains(&pid) && IsWindowVisible(h).as_bool() && GetWindow(h, GW_OWNER).is_err() {
                ctx.found.push(h);
            }
        }
        true.into()
    }
    let mut ctx = Ctx { pids, found: Vec::new() };
    // SAFETY: o callback só lê o `Ctx` passado; WM_CLOSE é o mesmo pedido do X da janela.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut ctx as *mut Ctx as isize));
        for h in ctx.found {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Encerra à força (o que não for salvo se perde).
pub fn kill_programs(names: &[String]) {
    #[cfg(windows)]
    for (pid, n) in crate::sysmon::processes() {
        if pid != std::process::id() && names.iter().any(|w| exe_eq(w, &n)) {
            use windows::Win32::Foundation::CloseHandle;
            use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
            // SAFETY: abre, encerra e fecha o identificador.
            unsafe {
                if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                    let _ = TerminateProcess(h, 1);
                    let _ = CloseHandle(h);
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = names;
}

/// Prioridade de CPU dos processos com estes nomes (alta ou normal). Devolve quantos mudaram.
pub fn set_priority(names: &[String], high: bool) -> usize {
    #[allow(unused_mut)]
    let mut n = 0;
    #[cfg(windows)]
    for (pid, name) in crate::sysmon::processes() {
        if names.iter().any(|w| exe_eq(w, &name)) {
            use windows::Win32::Foundation::CloseHandle;
            use windows::Win32::System::Threading::{HIGH_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS, OpenProcess, PROCESS_SET_INFORMATION, SetPriorityClass};
            // SAFETY: abre com o direito de mudar a prioridade, muda e fecha.
            unsafe {
                if let Ok(h) = OpenProcess(PROCESS_SET_INFORMATION, false, pid) {
                    if SetPriorityClass(h, if high { HIGH_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS }).is_ok() {
                        n += 1;
                    }
                    let _ = CloseHandle(h);
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (names, high);
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_guid() {
        assert_eq!(guid_in("GUID do Esquema de Energia: 381b4222-f694-41f0-9685-ff5bb260df2e  (Equilibrado)").as_deref(), Some("381b4222-f694-41f0-9685-ff5bb260df2e"));
        assert_eq!(guid_in("nada aqui"), None);
        assert!(exe_eq("Chrome", "chrome.exe") && !exe_eq("chrome", "chromium.exe"));
    }

    /// O ajudante lê o pedido, faz as ações e escreve o resultado (aqui sem administrador e sem mexer em nada).
    #[cfg(windows)]
    #[test]
    fn admin_helper_protocol() {
        let req = std::env::temp_dir().join(format!("conver_pedido_{}.json", crate::tools::temp_tag()));
        let acts = vec![Act::Stop("ServicoQueNaoExiste".into()), Act::Task(r"\Conver\TarefaQueNaoExiste".into(), false)];
        std::fs::write(&req, serde_json::to_vec(&Request { acts, hold: None }).unwrap()).unwrap();
        assert_eq!(admin_main(&[req.display().to_string()]), 0);
        let log = read_result(&result_path(&req)).unwrap();
        assert_eq!(log.len(), 2);
        assert!(log.iter().all(|(ok, _)| !ok), "{log:?}");
        let _ = std::fs::remove_file(&req);
        let _ = std::fs::remove_file(result_path(&req));
        // serviços que existem em todo Windows
        let st = svc::state("Dnscache").or_else(|| svc::state("EventLog")).expect("serviço do Windows");
        assert!(st.start <= 4);
        assert!(power_active().is_some());
    }
}
