//! Clean Windows: serviços, tarefas de telemetria, apps em segundo plano, pré-carregamento e programas ao iniciar que
//! quase ninguém usa. Uma lista curada em níveis (seguro, depende do uso, nunca mexer), com detecção do que o PC tem
//! (impressora, Bluetooth, biometria, tela de toque, app do Xbox) e a memória real de cada um.
//! Tudo reversível: antes de mudar, o estado original vai para `otimizar\clean_backup.json` ("Restaurar tudo"), e um
//! ponto de restauração é criado quando há mudança que precisa de administrador.

use crate::winsys::{Act, svc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Safe,
    Depends,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Services,
    Tasks,
    Background,
    Startup,
}

pub const GROUPS: [(Group, &str); 4] = [
    (Group::Services, "Serviços"),
    (Group::Tasks, "Tarefas de telemetria"),
    (Group::Background, "Segundo plano e pré-carregamento"),
    (Group::Startup, "Programas ao iniciar"),
];

/// O que mexe.
#[derive(Clone, Debug)]
pub enum Kind {
    /// Serviços e o tipo de início que recebem (3 manual, 4 desativado).
    Services(Vec<&'static str>, u32),
    Tasks(Vec<&'static str>),
    /// DWORD no registro do usuário (chave, nome, valor que desliga).
    User(&'static str, &'static str, u32),
    /// DWORD em HKLM (administrador).
    Machine(&'static str, &'static str, u32),
    Startup(StartupEntry),
}

#[derive(Clone, Debug)]
pub struct StartupEntry {
    /// HKLM? (precisa de administrador)
    machine: bool,
    /// Subchave de StartupApproved (Run, Run32, StartupFolder).
    approved: &'static str,
    value: String,
    exe: String,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: String,
    pub group: Group,
    pub label: String,
    pub what: &'static str,
    pub level: Level,
    pub kind: Kind,
    /// Detectado que é usado neste PC (o motivo): não vem marcado.
    pub used: Option<&'static str>,
    pub ram: u64,
    /// Já está desligado (pelo Conver ou antes).
    pub off: bool,
    /// Desligado pelo Conver (está no backup).
    pub ours: bool,
    pub marked: bool,
}

struct Def {
    id: &'static str,
    group: Group,
    label: &'static str,
    what: &'static str,
    level: Level,
    kind: fn() -> Kind,
    detect: Option<fn() -> Option<&'static str>>,
}

#[cfg_attr(not(windows), allow(dead_code))]
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

fn defs() -> Vec<Def> {
    use Group::*;
    use Level::*;
    vec![
        // ---- serviços
        Def { id: "telemetria", group: Services, label: "Telemetria do Windows", what: "Envia dados de uso para a Microsoft.", level: Safe, kind: || Kind::Services(vec!["DiagTrack", "dmwappushservice"], 4), detect: None },
        Def { id: "demo", group: Services, label: "Modo de demonstração de loja", what: "Só usado nos PCs de vitrine das lojas.", level: Safe, kind: || Kind::Services(vec!["RetailDemo"], 4), detect: None },
        Def { id: "mapas", group: Services, label: "Mapas baixados", what: "Atualiza os mapas do app Mapas.", level: Safe, kind: || Kind::Services(vec!["MapsBroker"], 3), detect: None },
        Def { id: "carteira", group: Services, label: "Carteira e pagamentos por NFC", what: "Pagamento por aproximação, que PC quase nunca tem.", level: Safe, kind: || Kind::Services(vec!["WalletService", "SEMgrSvc"], 3), detect: None },
        Def { id: "registro_remoto", group: Services, label: "Registro remoto", what: "Deixa outro computador da rede mexer no registro deste.", level: Safe, kind: || Kind::Services(vec!["RemoteRegistry"], 4), detect: None },
        Def { id: "fax", group: Services, label: "Fax", what: "Enviar e receber fax pelo modem.", level: Safe, kind: || Kind::Services(vec!["Fax"], 4), detect: None },
        Def { id: "erros", group: Services, label: "Relatório de erros", what: "Envia à Microsoft os relatórios de programas que travaram.", level: Safe, kind: || Kind::Services(vec!["WerSvc"], 3), detect: None },
        Def { id: "insider", group: Services, label: "Programa Windows Insider", what: "Só para quem testa versões prévias do Windows.", level: Safe, kind: || Kind::Services(vec!["wisvc"], 3), detect: None },
        Def { id: "links", group: Services, label: "Rastreio de atalhos na rede", what: "Corrige atalhos para arquivos movidos em outros PCs da rede.", level: Safe, kind: || Kind::Services(vec!["TrkWks"], 3), detect: None },
        Def { id: "compat", group: Services, label: "Assistente de compatibilidade", what: "Avisa sobre programas antigos com problemas conhecidos.", level: Safe, kind: || Kind::Services(vec!["PcaSvc"], 3), detect: None },
        Def { id: "pais", group: Services, label: "Controle dos pais", what: "Limites de tempo e filtros da Família Microsoft.", level: Safe, kind: || Kind::Services(vec!["WpcMonSvc"], 3), detect: None },
        Def { id: "impressao", group: Services, label: "Impressão", what: "Fila de impressão. O \"Imprimir em PDF\" também usa.", level: Depends, kind: || Kind::Services(vec!["Spooler"], 3), detect: Some(printers) },
        Def { id: "bluetooth", group: Services, label: "Bluetooth", what: "Fones, mouses e controles sem fio por Bluetooth.", level: Depends, kind: || Kind::Services(vec!["bthserv", "BTAGService", "BthAvctpSvc"], 3), detect: Some(bluetooth) },
        Def { id: "biometria", group: Services, label: "Biometria", what: "Entrar com a digital ou o rosto (Windows Hello).", level: Depends, kind: || Kind::Services(vec!["WbioSrvc"], 3), detect: Some(biometric) },
        Def { id: "toque", group: Services, label: "Teclado de toque e escrita à mão", what: "Também abre o painel de emojis (Win + .).", level: Depends, kind: || Kind::Services(vec!["TabletInputService"], 3), detect: Some(touch) },
        Def { id: "xbox", group: Services, label: "Xbox Live e Game Pass", what: "Entrar na conta Xbox e salvar jogos na nuvem.", level: Depends, kind: || Kind::Services(vec!["XblAuthManager", "XblGameSave", "XboxNetApiSvc"], 3), detect: Some(xbox_app) },
        Def { id: "localizacao", group: Services, label: "Localização", what: "Clima, mapas e \"Localizar meu dispositivo\" usam.", level: Depends, kind: || Kind::Services(vec!["lfsvc"], 3), detect: Some(|| Some("Sem como saber se você usa")) },
        Def { id: "sysmain", group: Services, label: "SysMain", what: "Pré-carrega na RAM os programas que você mais abre.", level: Depends, kind: || Kind::Services(vec!["SysMain"], 4), detect: Some(|| Some("Ajuda em HD; em SSD quase não muda")) },
        Def { id: "indexacao", group: Services, label: "Indexação da busca", what: "Deixa a busca do Iniciar e do Explorer rápida.", level: Depends, kind: || Kind::Services(vec!["WSearch"], 4), detect: Some(|| Some("A busca do Windows fica lenta sem ela")) },
        // ---- tarefas agendadas
        Def { id: "t_compat", group: Tasks, label: "Coleta de compatibilidade", what: "Examina os programas instalados e envia o resultado.", level: Safe, kind: || Kind::Tasks(vec![r"\Microsoft\Windows\Application Experience\Microsoft Compatibility Appraiser", r"\Microsoft\Windows\Application Experience\ProgramDataUpdater"]), detect: None },
        Def { id: "t_ceip", group: Tasks, label: "Programa de aperfeiçoamento", what: "Coleta de uso do Programa de Aperfeiçoamento da Experiência.", level: Safe, kind: || Kind::Tasks(vec![r"\Microsoft\Windows\Customer Experience Improvement Program\Consolidator", r"\Microsoft\Windows\Customer Experience Improvement Program\UsbCeip", r"\Microsoft\Windows\Autochk\Proxy"]), detect: None },
        Def { id: "t_disco", group: Tasks, label: "Diagnóstico de disco", what: "Envia dados de diagnóstico do disco.", level: Safe, kind: || Kind::Tasks(vec![r"\Microsoft\Windows\DiskDiagnostic\Microsoft-Windows-DiskDiagnosticDataCollector"]), detect: None },
        Def { id: "t_feedback", group: Tasks, label: "Pesquisas de opinião", what: "Pede sua opinião sobre o Windows.", level: Safe, kind: || Kind::Tasks(vec![r"\Microsoft\Windows\Feedback\Siuf\DmClient", r"\Microsoft\Windows\Feedback\Siuf\DmClientOnScenarioDownload"]), detect: None },
        Def { id: "t_erros", group: Tasks, label: "Envio de relatórios de erro", what: "Envia os relatórios de erro guardados.", level: Safe, kind: || Kind::Tasks(vec![r"\Microsoft\Windows\Windows Error Reporting\QueueReporting"]), detect: None },
        // ---- segundo plano e pré-carregamento
        Def { id: "apps_fundo", group: Background, label: "Apps da loja em segundo plano", what: "Apps da loja rodando escondidos. Os fechados deixam de avisar.", level: Safe, kind: || Kind::User(r"Software\Microsoft\Windows\CurrentVersion\BackgroundAccessApplications", "GlobalUserDisabled", 1), detect: None },
        Def { id: "edge_rapido", group: Background, label: "Inicialização rápida do Edge", what: "O Edge fica carregado desde que o Windows liga.", level: Safe, kind: || Kind::Machine(r"SOFTWARE\Policies\Microsoft\Edge", "StartupBoostEnabled", 0), detect: None },
        Def { id: "edge_fundo", group: Background, label: "Edge aberto depois de fechado", what: "Extensões e avisos do Edge rodando com ele fechado.", level: Safe, kind: || Kind::Machine(r"SOFTWARE\Policies\Microsoft\Edge", "BackgroundModeEnabled", 0), detect: None },
        Def { id: "noticias", group: Background, label: "Notícias e interesses", what: "O clima e as notícias da barra de tarefas (Windows 10).", level: Safe, kind: || Kind::User(r"Software\Microsoft\Windows\CurrentVersion\Feeds", "ShellFeedsTaskbarViewMode", 2), detect: Some(win11) },
        Def { id: "widgets", group: Background, label: "Widgets", what: "O painel de widgets da barra de tarefas (Windows 11).", level: Safe, kind: || Kind::Machine(r"SOFTWARE\Policies\Microsoft\Dsh", "AllowNewsAndInterests", 0), detect: Some(win10) },
    ]
}

/// Serviços que o Clean Windows nunca toca (mostrados para a pessoa saber).
pub const PROTECTED: [&str; 5] = ["Windows Update", "Windows Defender", "Rede e internet", "Áudio", "Hyper-V, WSL e emulador Android"];

// ---------------------------------------------------------------- detecção

fn printers() -> Option<&'static str> {
    #[cfg(windows)]
    {
        let hk = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE);
        let virt = ["pdf", "xps", "onenote", "fax", "anydesk", "send to"];
        let real = hk.open_subkey(r"SYSTEM\CurrentControlSet\Control\Print\Printers").ok()?.enum_keys().flatten().any(|n| {
            let l = n.to_lowercase();
            !virt.iter().any(|v| l.contains(v))
        });
        real.then_some("Há impressora instalada")
    }
    #[cfg(not(windows))]
    None
}

#[cfg(windows)]
fn has_device(class: windows::core::GUID) -> bool {
    use windows::Win32::Devices::DeviceAndDriverInstallation::*;
    // SAFETY: lista os aparelhos presentes da classe e libera a lista.
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(Some(&class), windows::core::PCWSTR::null(), None, DIGCF_PRESENT) else { return false };
        let mut d = SP_DEVINFO_DATA { cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        let any = SetupDiEnumDeviceInfo(set, 0, &mut d).is_ok();
        let _ = SetupDiDestroyDeviceInfoList(set);
        any
    }
}

fn bluetooth() -> Option<&'static str> {
    #[cfg(windows)]
    {
        has_device(windows::core::GUID::from_u128(0xe0cbf06c_cd8b_4647_bb8a_263b43f0f974)).then_some("Há Bluetooth neste PC")
    }
    #[cfg(not(windows))]
    None
}

fn biometric() -> Option<&'static str> {
    #[cfg(windows)]
    {
        has_device(windows::core::GUID::from_u128(0x53d29ef7_377c_4d14_864b_eb3a85769359)).then_some("Há leitor de digital ou câmera do Hello")
    }
    #[cfg(not(windows))]
    None
}

fn touch() -> Option<&'static str> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_DIGITIZER};
        // SAFETY: só lê uma métrica do sistema.
        let d = unsafe { GetSystemMetrics(SM_DIGITIZER) };
        // NID_INTEGRATED_TOUCH ou NID_EXTERNAL_TOUCH, e NID_READY
        (d & 0x03 != 0 && d & 0x80 != 0).then_some("A tela é de toque")
    }
    #[cfg(not(windows))]
    None
}

fn xbox_app() -> Option<&'static str> {
    let pk = std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Packages"))?;
    std::fs::read_dir(pk).ok()?.flatten().any(|e| {
        let n = e.file_name().to_string_lossy().to_lowercase();
        n.starts_with("microsoft.gamingapp_") || n.starts_with("microsoft.xboxapp_")
    })
    .then_some("O app do Xbox está instalado")
}

fn build() -> u32 {
    #[cfg(windows)]
    {
        winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
            .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
            .and_then(|k| k.get_value::<String, _>("CurrentBuildNumber"))
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    }
    #[cfg(not(windows))]
    0
}

// i18n: fora (só filtram a lista, nunca aparecem)
fn win11() -> Option<&'static str> {
    (build() >= 22000).then_some("Não existe no Windows 11")
}

fn win10() -> Option<&'static str> {
    (build() < 22000).then_some("Não existe no Windows 10")
}

// i18n: dentro

// ---------------------------------------------------------------- registro

#[cfg(windows)]
fn hive(machine: bool) -> winreg::RegKey {
    winreg::RegKey::predef(if machine { winreg::enums::HKEY_LOCAL_MACHINE } else { winreg::enums::HKEY_CURRENT_USER })
}

fn get_dword(machine: bool, key: &str, name: &str) -> Option<u32> {
    #[cfg(windows)]
    {
        hive(machine).open_subkey(key).ok()?.get_value::<u32, _>(name).ok()
    }
    #[cfg(not(windows))]
    {
        let _ = (machine, key, name);
        None
    }
}

fn set_user_dword(key: &str, name: &str, v: Option<u32>) {
    #[cfg(windows)]
    {
        let hk = hive(false);
        match v {
            Some(v) => {
                let _ = hk.create_subkey(key).and_then(|(k, _)| k.set_value(name, &v));
            }
            None => {
                if let Ok(k) = hk.open_subkey_with_flags(key, winreg::enums::KEY_SET_VALUE) {
                    let _ = k.delete_value(name);
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (key, name, v);
}

fn get_binary(machine: bool, key: &str, name: &str) -> Option<Vec<u8>> {
    #[cfg(windows)]
    {
        Some(hive(machine).open_subkey(key).ok()?.get_raw_value(name).ok()?.bytes.to_vec())
    }
    #[cfg(not(windows))]
    {
        let _ = (machine, key, name);
        None
    }
}

fn set_user_binary(key: &str, name: &str, v: Option<&[u8]>) {
    #[cfg(windows)]
    {
        let hk = hive(false);
        match v {
            Some(v) => {
                let _ = hk.create_subkey(key).and_then(|(k, _)| k.set_raw_value(name, &winreg::RegValue { bytes: v.to_vec().into(), vtype: winreg::enums::REG_BINARY }));
            }
            None => {
                if let Ok(k) = hk.open_subkey_with_flags(key, winreg::enums::KEY_SET_VALUE) {
                    let _ = k.delete_value(name);
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (key, name, v);
}

/// Bytes do StartupApproved que desligam (como o Gerenciador de Tarefas: 03 e a hora).
fn disabled_bytes() -> Vec<u8> {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let ft = (t + 11_644_473_600) * 10_000_000;
    let mut v = vec![3, 0, 0, 0];
    v.extend_from_slice(&ft.to_le_bytes());
    v
}

// ---------------------------------------------------------------- programas ao iniciar

fn startup_entries() -> Vec<(String, StartupEntry)> {
    let mut v: Vec<(String, StartupEntry)> = Vec::new();
    #[cfg(windows)]
    {
        let sources = [(false, RUN, "Run"), (true, RUN, "Run"), (true, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run", "Run32")];
        for (machine, key, approved) in sources {
            if let Ok(k) = hive(machine).open_subkey(key) {
                for (name, val) in k.enum_values().flatten() {
                    let cmd = val.to_string();
                    v.push((name.clone(), StartupEntry { machine, approved, value: name, exe: exe_in(&cmd) }));
                }
            }
        }
        let folders = [
            (false, std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs\Startup"))),
            (true, std::env::var_os("ProgramData").map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs\Startup"))),
        ];
        for (machine, dir) in folders {
            for e in dir.and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
                let file = e.file_name().to_string_lossy().into_owned();
                if file.eq_ignore_ascii_case("desktop.ini") {
                    continue;
                }
                let stem = e.path().file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                v.push((stem.clone(), StartupEntry { machine, approved: "StartupFolder", value: file, exe: format!("{}.exe", stem.to_lowercase()) }));
            }
        }
    }
    v.retain(|(n, _)| !n.to_lowercase().contains("conver"));
    v
}

/// O executável de uma linha de comando ("C:\…\Steam.exe" -silent → steam.exe).
#[cfg_attr(not(windows), allow(dead_code))]
fn exe_in(cmd: &str) -> String {
    let l = cmd.to_lowercase();
    // atualizadores do Squirrel (Discord, Teams…): "Update.exe --processStart Discord.exe"
    if let Some(rest) = l.split("--processstart").nth(1) {
        let name = rest.trim().trim_matches('\u{22}').split([' ', '\u{22}']).next().unwrap_or("");
        if name.ends_with(".exe") {
            return name.to_string();
        }
    }
    let end = l.find(".exe").map(|i| i + 4).unwrap_or(l.len());
    let path = l[..end].trim_start_matches('\u{22}');
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

fn startup_off(e: &StartupEntry) -> bool {
    get_binary(e.machine, &format!(r"{APPROVED}\{}", e.approved), &e.value).is_some_and(|b| b.first().is_some_and(|x| x & 1 == 1))
}

// ---------------------------------------------------------------- tarefas

// i18n: fora
/// Estado das tarefas (caminho completo → ligada), numa chamada só do PowerShell.
fn task_states(paths: &[&str]) -> HashMap<String, bool> {
    #[allow(unused_mut)]
    let mut m = HashMap::new();
    #[cfg(windows)]
    {
        let names: Vec<String> = paths.iter().map(|p| format!("'{}'", p.replace('\'', "''"))).collect();
        let script = format!(
            "$w=@({});Get-ScheduledTask -ErrorAction SilentlyContinue | ? {{ $w -contains ($_.TaskPath + $_.TaskName) }} | % {{ ($_.TaskPath + $_.TaskName) + '|' + [int]$_.State }}",
            names.join(",")
        );
        if let Ok(o) = crate::tools::command(std::path::Path::new("powershell")).args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &script]).output() {
            for line in String::from_utf8_lossy(&o.stdout).lines() {
                if let Some((p, s)) = line.trim().rsplit_once('|') {
                    m.insert(p.to_string(), s.trim() != "1");
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = paths;
    m
}
// i18n: dentro

// ---------------------------------------------------------------- backup

/// Estado original de um item antes do Conver mexer.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Original {
    #[serde(default)]
    services: Vec<(String, u32)>,
    #[serde(default)]
    tasks: Vec<(String, bool)>,
    #[serde(default)]
    dword: Option<u32>,
    #[serde(default)]
    binary: Option<Vec<u8>>,
}

fn backup_path() -> PathBuf {
    crate::tools::app_dir().join("otimizar").join("clean_backup.json")
}

fn load_backup() -> BTreeMap<String, Original> {
    std::fs::read(backup_path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
}

fn save_backup(b: &BTreeMap<String, Original>) {
    let p = backup_path();
    if b.is_empty() {
        let _ = std::fs::remove_file(&p);
        return;
    }
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(b).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&tmp, &p);
    }
}

pub fn has_backup() -> bool {
    !load_backup().is_empty()
}

// ---------------------------------------------------------------- verificar

/// Monta a lista com o estado atual de cada item.
pub fn scan() -> Vec<Item> {
    let backup = load_backup();
    let per_proc = svc::per_process();
    let all_tasks: Vec<&str> = defs().iter().flat_map(|d| if let Kind::Tasks(t) = (d.kind)() { t } else { Vec::new() }).collect();
    let tasks = task_states(&all_tasks);
    let mut out = Vec::new();
    for d in defs() {
        let kind = (d.kind)();
        let used = d.detect.and_then(|f| f());
        let (present, off, ram) = match &kind {
            Kind::Services(names, target) => {
                let st: Vec<svc::State> = names.iter().filter_map(|n| svc::state(n)).collect();
                let ram = st.iter().filter(|s| s.running && s.pid != 0 && per_proc.get(&s.pid).copied().unwrap_or(1) == 1).map(|s| crate::sysmon::ram_of(s.pid)).sum();
                (!st.is_empty(), !st.is_empty() && st.iter().all(|s| s.start >= *target && !s.running), ram)
            }
            Kind::Tasks(paths) => {
                let st: Vec<bool> = paths.iter().filter_map(|p| tasks.get(*p).copied()).collect();
                (!st.is_empty(), !st.is_empty() && st.iter().all(|on| !on), 0)
            }
            Kind::User(k, n, v) => (true, get_dword(false, k, n) == Some(*v), 0),
            Kind::Machine(k, n, v) => (true, get_dword(true, k, n) == Some(*v), 0),
            Kind::Startup(_) => (true, false, 0),
        };
        // "não existe no Windows 11" e afins: nem aparece
        if !present || used.is_some_and(|u| u.starts_with("Não existe")) {
            continue;
        }
        let marked = !off && d.level == Level::Safe || (!off && d.level == Level::Depends && d.detect.is_some() && used.is_none());
        out.push(Item { id: d.id.into(), group: d.group, label: d.label.into(), what: d.what, level: d.level, kind, used, ram, off, ours: backup.contains_key(d.id), marked });
    }
    let ram = crate::sysmon::ram_by_name();
    for (label, e) in startup_entries() {
        let id = format!("ini:{}:{}:{}", if e.machine { "m" } else { "u" }, e.approved, e.value);
        let off = startup_off(&e);
        let r = ram.get(&e.exe).copied().unwrap_or(0);
        out.push(Item { ours: backup.contains_key(&id), id, group: Group::Startup, label, what: "Abre junto com o Windows.", level: Level::Depends, kind: Kind::Startup(e), used: None, ram: r, off, marked: false });
    }
    out
}

/// Itens que o Conver desligou e o Windows (uma atualização) religou.
pub fn reverted() -> Vec<String> {
    if !has_backup() {
        return Vec::new();
    }
    scan().into_iter().filter(|i| i.ours && !i.off).map(|i| i.id).collect()
}

// ---------------------------------------------------------------- aplicar e restaurar

/// Desliga os itens marcados. Devolve o que aconteceu.
pub fn apply(items: &[Item]) -> Vec<(bool, String)> {
    let tr = |s: &str| crate::i18n::tr(s);
    let mut backup = load_backup();
    let mut log = Vec::new();
    let mut acts = Vec::new();
    for it in items.iter().filter(|i| i.marked && !i.off) {
        let mut orig = Original::default();
        match &it.kind {
            Kind::Services(names, target) => {
                for n in names {
                    if let Some(st) = svc::state(n) {
                        orig.services.push((n.to_string(), st.start));
                        if st.start < *target {
                            acts.push(Act::StartType(n.to_string(), *target));
                        }
                        if st.running {
                            acts.push(Act::Stop(n.to_string()));
                        }
                    }
                }
            }
            Kind::Tasks(paths) => {
                let st = task_states(paths);
                for p in paths {
                    if let Some(on) = st.get(*p) {
                        orig.tasks.push((p.to_string(), *on));
                        if *on {
                            acts.push(Act::Task(p.to_string(), false));
                        }
                    }
                }
            }
            Kind::User(k, n, v) => {
                orig.dword = get_dword(false, k, n);
                set_user_dword(k, n, Some(*v));
                log.push((true, tr(&it.label)));
            }
            Kind::Machine(k, n, v) => {
                orig.dword = get_dword(true, k, n);
                acts.push(Act::Dword(k.to_string(), n.to_string(), Some(*v)));
            }
            Kind::Startup(e) => {
                let key = format!(r"{APPROVED}\{}", e.approved);
                orig.binary = get_binary(e.machine, &key, &e.value);
                if e.machine {
                    acts.push(Act::Binary(key, e.value.clone(), Some(disabled_bytes())));
                } else {
                    set_user_binary(&key, &e.value, Some(&disabled_bytes()));
                    log.push((true, it.label.clone()));
                }
            }
        }
        // guarda só o estado de antes da primeira vez
        backup.entry(it.id.clone()).or_insert(orig);
    }
    save_backup(&backup);
    if !acts.is_empty() {
        acts.insert(0, Act::RestorePoint);
        match crate::winsys::elevated(acts) {
            Ok(l) => log.extend(l),
            Err(e) => log.push((false, e)),
        }
    }
    log
}

/// Volta tudo o que o Conver mudou ao estado de antes.
pub fn restore_all() -> Vec<(bool, String)> {
    let tr = |s: &str| crate::i18n::tr(s);
    let backup = load_backup();
    let current: HashMap<String, Item> = scan().into_iter().map(|i| (i.id.clone(), i)).collect();
    let mut log = Vec::new();
    let mut acts = Vec::new();
    for (id, orig) in &backup {
        for (n, start) in &orig.services {
            acts.push(Act::StartType(n.clone(), *start));
            if *start == 2 {
                acts.push(Act::Start(n.clone()));
            }
        }
        for (p, on) in &orig.tasks {
            acts.push(Act::Task(p.clone(), *on));
        }
        let Some(it) = current.get(id) else { continue };
        match &it.kind {
            Kind::User(k, n, _) => {
                set_user_dword(k, n, orig.dword);
                log.push((true, tr(&it.label)));
            }
            Kind::Machine(k, n, _) => acts.push(Act::Dword(k.to_string(), n.to_string(), orig.dword)),
            Kind::Startup(e) => {
                let key = format!(r"{APPROVED}\{}", e.approved);
                if e.machine {
                    acts.push(Act::Binary(key, e.value.clone(), orig.binary.clone()));
                } else {
                    set_user_binary(&key, &e.value, orig.binary.as_deref());
                    log.push((true, it.label.clone()));
                }
            }
            _ => {}
        }
    }
    let ok = if acts.is_empty() {
        true
    } else {
        match crate::winsys::elevated(acts) {
            Ok(l) => {
                log.extend(l);
                true
            }
            Err(e) => {
                log.push((false, e));
                false
            }
        }
    };
    if ok {
        save_backup(&BTreeMap::new());
    }
    log
}

#[cfg(test)]
mod tests {
    #[test]
    fn exe_from_command() {
        assert_eq!(super::exe_in(r#""C:\Program Files (x86)\Steam\steam.exe" -silent"#), "steam.exe");
        assert_eq!(super::exe_in(r"C:\Users\x\AppData\Local\Discord\Update.exe --processStart Discord.exe"), "discord.exe");
        assert_eq!(super::exe_in("rundll32"), "rundll32");
    }
}
