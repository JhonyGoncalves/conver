//! Monitor do PC: RAM, VRAM, CPU, GPU e disco, medidos uma vez por segundo numa thread (contadores do Windows, os
//! mesmos do Gerenciador de Tarefas), e o registro de sessão (grava as amostras e os picos de cada programa).
//! A thread só roda enquanto alguém pede (`want`): a tela, o mini monitor, uma gravação ou o Modo foco.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Uma amostra do PC inteiro.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct Totals {
    /// Segundos desde o começo (da gravação, numa sessão).
    pub t: f32,
    pub ram_used: u64,
    pub ram_total: u64,
    pub vram_used: u64,
    pub vram_total: u64,
    pub cpu: f32,
    pub gpu: f32,
    /// O disco mais ocupado, em %.
    pub disk: f32,
    /// Páginas lidas do disco por segundo: alto com a RAM cheia = o Windows usando o disco como memória.
    pub paging: f32,
}

impl Totals {
    pub fn ram_pct(&self) -> f32 {
        pct(self.ram_used, self.ram_total)
    }
    pub fn vram_pct(&self) -> f32 {
        pct(self.vram_used, self.vram_total)
    }
    /// A RAM acabou e o Windows está trocando com o disco.
    pub fn swapping(&self) -> bool {
        self.ram_pct() > 85.0 && self.paging > 400.0
    }
}

fn pct(a: u64, b: u64) -> f32 {
    if b == 0 { 0.0 } else { (a as f64 / b as f64 * 100.0) as f32 }
}

/// Um programa (todos os processos com o mesmo nome somados).
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Proc {
    pub name: String,
    pub count: u32,
    pub ram: u64,
    pub vram: u64,
    pub cpu: f32,
    pub gpu: f32,
}

/// Sessão gravada.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub started: String,
    pub secs: f32,
    pub samples: Vec<Totals>,
    /// Picos de cada programa: nome, RAM, VRAM, CPU e GPU (cada um o maior visto, não necessariamente juntos).
    pub top: Vec<Proc>,
}

impl Session {
    pub fn peak(&self, f: impl Fn(&Totals) -> f32) -> f32 {
        self.samples.iter().map(f).fold(0.0, f32::max)
    }
}

struct Recording {
    start: Instant,
    started: String,
    samples: Vec<Totals>,
    peaks: HashMap<String, Proc>,
}

#[derive(Default)]
struct Shared {
    now: Totals,
    /// Os últimos 120 s, para os gráficos.
    history: VecDeque<Totals>,
    procs: Vec<Proc>,
    procs_until: Option<Instant>,
    want_until: Option<Instant>,
    running: bool,
    rec: Option<Recording>,
}

fn shared() -> &'static Arc<Mutex<Shared>> {
    static S: OnceLock<Arc<Mutex<Shared>>> = OnceLock::new();
    S.get_or_init(Arc::default)
}

/// Mantém a medição ligada por mais alguns segundos (chame a cada quadro de quem mostra os números).
/// `procs`: também a lista de programas, que custa mais.
pub fn want(procs: bool) {
    let mut s = shared().lock().unwrap();
    let until = Instant::now() + Duration::from_secs(4);
    s.want_until = Some(until);
    if procs {
        s.procs_until = Some(until);
    }
    if !s.running {
        s.running = true;
        std::thread::Builder::new().name("conver-monitor".into()).spawn(run).ok();
    }
}

pub fn now() -> Totals {
    shared().lock().unwrap().now
}

pub fn history() -> Vec<Totals> {
    shared().lock().unwrap().history.iter().copied().collect()
}

pub fn procs() -> Vec<Proc> {
    shared().lock().unwrap().procs.clone()
}

pub fn recording() -> Option<f32> {
    shared().lock().unwrap().rec.as_ref().map(|r| r.start.elapsed().as_secs_f32())
}

pub fn start_recording() {
    {
        let mut s = shared().lock().unwrap();
        if s.rec.is_some() {
            return;
        }
        s.rec = Some(Recording { start: Instant::now(), started: crate::tools::now_string(), samples: Vec::new(), peaks: HashMap::new() });
    }
    want(true);
}

/// Para a gravação e salva a sessão em `otimizar\sessoes`.
pub fn stop_recording() -> Option<PathBuf> {
    let rec = shared().lock().unwrap().rec.take()?;
    let mut top: Vec<Proc> = rec.peaks.into_values().collect();
    top.sort_by(|a, b| b.ram.cmp(&a.ram));
    top.truncate(40);
    let s = Session { started: rec.started, secs: rec.start.elapsed().as_secs_f32(), samples: rec.samples, top };
    let dir = sessions_dir();
    std::fs::create_dir_all(&dir).ok()?;
    let name = format!("sessao_{}.json", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0));
    let path = dir.join(name);
    std::fs::write(&path, serde_json::to_vec(&s).ok()?).ok()?;
    Some(path)
}

pub fn sessions_dir() -> PathBuf {
    crate::tools::app_dir().join("otimizar").join("sessoes")
}

/// Sessões salvas, a mais nova primeiro.
pub fn sessions() -> Vec<(PathBuf, Session)> {
    let mut v: Vec<(PathBuf, Session)> = std::fs::read_dir(sessions_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| Some((p.clone(), serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?)))
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v
}

fn run() {
    let mut probe = Probe::new();
    loop {
        let (go, with_procs) = {
            let mut s = shared().lock().unwrap();
            let now = Instant::now();
            let go = s.rec.is_some() || s.want_until.is_some_and(|u| u > now);
            if !go {
                s.running = false;
                return;
            }
            (go, s.rec.is_some() || s.procs_until.is_some_and(|u| u > now))
        };
        if go {
            let (mut tot, list) = probe.sample(with_procs);
            let mut s = shared().lock().unwrap();
            if let Some(r) = s.rec.as_mut() {
                tot.t = r.start.elapsed().as_secs_f32();
                r.samples.push(tot);
                for p in &list {
                    let e = r.peaks.entry(p.name.clone()).or_insert_with(|| Proc { name: p.name.clone(), ..Default::default() });
                    e.count = e.count.max(p.count);
                    e.ram = e.ram.max(p.ram);
                    e.vram = e.vram.max(p.vram);
                    e.cpu = e.cpu.max(p.cpu);
                    e.gpu = e.gpu.max(p.gpu);
                }
            }
            s.now = tot;
            s.history.push_back(tot);
            while s.history.len() > 120 {
                s.history.pop_front();
            }
            if with_procs {
                s.procs = list;
            }
        }
        std::thread::sleep(Duration::from_millis(1000));
    }
}

/// Os processos que estão rodando: pid e nome do executável (com ".exe", em minúsculas).
pub fn processes() -> Vec<(u32, String)> {
    #[cfg(windows)]
    {
        win::processes()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Memória de um processo (conjunto de trabalho particular).
pub fn ram_of(pid: u32) -> u64 {
    #[cfg(windows)]
    {
        win::proc_info(pid).0
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        0
    }
}

/// Memória somada por nome de executável (minúsculas, com ".exe").
pub fn ram_by_name() -> HashMap<String, u64> {
    let mut m = HashMap::new();
    for (pid, name) in processes() {
        *m.entry(name).or_insert(0) += ram_of(pid);
    }
    m
}

#[cfg(not(windows))]
struct Probe;

#[cfg(not(windows))]
impl Probe {
    fn new() -> Self {
        Probe
    }
    fn sample(&mut self, _procs: bool) -> (Totals, Vec<Proc>) {
        (Totals::default(), Vec::new())
    }
}

#[cfg(windows)]
use win::Probe;

#[cfg(windows)]
mod win {
    use super::{Proc, Totals};
    use std::collections::HashMap;
    use std::time::Instant;
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    use windows::Win32::System::Performance::*;
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2};
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::core::{HSTRING, PCWSTR};

    pub struct Probe {
        query: PDH_HQUERY,
        cpu: Option<PDH_HCOUNTER>,
        disk: Option<PDH_HCOUNTER>,
        paging: Option<PDH_HCOUNTER>,
        engine: Option<PDH_HCOUNTER>,
        proc_mem: Option<PDH_HCOUNTER>,
        adapter_mem: Option<PDH_HCOUNTER>,
        vram_total: u64,
        times: HashMap<u32, u64>,
        last: Instant,
        cpus: f64,
    }

    // SAFETY (todo o módulo): chamadas da API do Windows com estruturas locais do tamanho que cada função pede;
    // os identificadores abertos aqui são fechados aqui.
    impl Probe {
        pub fn new() -> Self {
            let mut query = PDH_HQUERY::default();
            unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
            let add = |path: &str| -> Option<PDH_HCOUNTER> {
                let mut c = PDH_HCOUNTER::default();
                (unsafe { PdhAddEnglishCounterW(query, &HSTRING::from(path), 0, &mut c) } == 0).then_some(c)
            };
            let cpu = add(r"\Processor Information(_Total)\% Processor Utility").or_else(|| add(r"\Processor(_Total)\% Processor Time"));
            let s = Self {
                query,
                cpu,
                disk: add(r"\PhysicalDisk(*)\% Idle Time"),
                paging: add(r"\Memory\Pages Input/sec"),
                engine: add(r"\GPU Engine(*)\Utilization Percentage"),
                proc_mem: add(r"\GPU Process Memory(*)\Dedicated Usage"),
                adapter_mem: add(r"\GPU Adapter Memory(*)\Dedicated Usage"),
                vram_total: vram_total(),
                times: HashMap::new(),
                last: Instant::now(),
                cpus: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64,
            };
            unsafe { PdhCollectQueryData(s.query) };
            s
        }

        pub fn sample(&mut self, with_procs: bool) -> (Totals, Vec<Proc>) {
            unsafe { PdhCollectQueryData(self.query) };
            let mut t = Totals::default();
            let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if unsafe { GlobalMemoryStatusEx(&mut m) }.is_ok() {
                t.ram_total = m.ullTotalPhys;
                t.ram_used = m.ullTotalPhys - m.ullAvailPhys;
            }
            t.cpu = self.cpu.map_or(0.0, value).clamp(0.0, 100.0) as f32;
            t.paging = self.paging.map_or(0.0, value) as f32;
            t.disk = self.disk.map(array).unwrap_or_default().iter().filter(|(n, _)| n != "_Total").map(|(_, idle)| (100.0 - idle).clamp(0.0, 100.0)).fold(0.0, f64::max) as f32;
            t.vram_total = self.vram_total;
            t.vram_used = self.adapter_mem.map(array).unwrap_or_default().iter().map(|(_, v)| *v as u64).max().unwrap_or(0);
            // GPU: por tipo de motor (3D, cópia, vídeo…) a soma dos processos; o total é o motor mais ocupado
            let engines = self.engine.map(array).unwrap_or_default();
            let mut by_type: HashMap<String, f64> = HashMap::new();
            let mut by_pid: HashMap<u32, HashMap<String, f64>> = HashMap::new();
            for (name, v) in &engines {
                let ty = name.rsplit("engtype_").next().unwrap_or("").to_string();
                *by_type.entry(ty.clone()).or_default() += v;
                if let Some(pid) = pid_of(name) {
                    *by_pid.entry(pid).or_default().entry(ty).or_default() += v;
                }
            }
            t.gpu = by_type.values().copied().fold(0.0, f64::max).clamp(0.0, 100.0) as f32;
            if !with_procs {
                return (t, Vec::new());
            }
            let mut vram: HashMap<u32, u64> = HashMap::new();
            for (name, v) in self.proc_mem.map(array).unwrap_or_default() {
                if let Some(pid) = pid_of(&name) {
                    *vram.entry(pid).or_default() += v as u64;
                }
            }
            let elapsed = self.last.elapsed().as_secs_f64().max(0.2) * 10_000_000.0 * self.cpus;
            self.last = Instant::now();
            let mut times = HashMap::new();
            let mut out: HashMap<String, Proc> = HashMap::new();
            for (pid, name) in processes() {
                if pid == 0 {
                    continue;
                }
                let (ram, cpu_time) = proc_info(pid);
                let cpu = match (cpu_time, self.times.get(&pid)) {
                    (Some(now), Some(before)) if now >= *before => ((now - before) as f64 / elapsed * 100.0) as f32,
                    _ => 0.0,
                };
                if let Some(c) = cpu_time {
                    times.insert(pid, c);
                }
                let gpu = by_pid.get(&pid).map_or(0.0, |m| m.values().copied().fold(0.0, f64::max)) as f32;
                let label = name.strip_suffix(".exe").unwrap_or(&name).to_string();
                let e = out.entry(label.clone()).or_insert_with(|| Proc { name: label, ..Default::default() });
                e.count += 1;
                e.ram += ram;
                e.vram += vram.get(&pid).copied().unwrap_or(0);
                e.cpu += cpu;
                e.gpu = (e.gpu + gpu).min(100.0);
            }
            self.times = times;
            let mut list: Vec<Proc> = out.into_values().collect();
            list.sort_by(|a, b| b.ram.cmp(&a.ram));
            (t, list)
        }
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            unsafe { PdhCloseQuery(self.query) };
        }
    }

    /// "pid_1234_luid_…" → 1234.
    fn pid_of(instance: &str) -> Option<u32> {
        instance.strip_prefix("pid_")?.split('_').next()?.parse().ok()
    }

    fn value(c: PDH_HCOUNTER) -> f64 {
        let mut v = PDH_FMT_COUNTERVALUE::default();
        if unsafe { PdhGetFormattedCounterValue(c, PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000), None, &mut v) } != 0 || v.CStatus > 1 {
            return 0.0;
        }
        unsafe { v.Anonymous.doubleValue }
    }

    fn array(c: PDH_HCOUNTER) -> Vec<(String, f64)> {
        let fmt = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000); // sem o teto de 100%
        let (mut size, mut count) = (0u32, 0u32);
        if unsafe { PdhGetFormattedCounterArrayW(c, fmt, &mut size, &mut count, None) } != PDH_MORE_DATA {
            return Vec::new();
        }
        // alinhado a 8 bytes (a estrutura tem f64)
        let mut buf = vec![0u64; (size as usize).div_ceil(8) + 1];
        if unsafe { PdhGetFormattedCounterArrayW(c, fmt, &mut size, &mut count, Some(buf.as_mut_ptr().cast())) } != 0 {
            return Vec::new();
        }
        let items = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>(), count as usize) };
        items
            .iter()
            .filter(|it| it.FmtValue.CStatus <= 1)
            .map(|it| (unsafe { it.szName.to_string() }.unwrap_or_default(), unsafe { it.FmtValue.Anonymous.doubleValue }))
            .collect()
    }

    /// Memória de vídeo da placa com mais memória (a dedicada).
    fn vram_total() -> u64 {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
        let Ok(f) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return 0 };
        (0..8).map_while(|i| unsafe { f.EnumAdapters1(i) }.ok()).filter_map(|a| unsafe { a.GetDesc1() }.ok()).map(|d| d.DedicatedVideoMemory as u64).max().unwrap_or(0)
    }

    pub fn processes() -> Vec<(u32, String)> {
        let mut v = Vec::new();
        let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else { return v };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = unsafe { Process32FirstW(snap, &mut e) }.is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            v.push((e.th32ProcessID, String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase()));
            ok = unsafe { Process32NextW(snap, &mut e) }.is_ok();
        }
        unsafe {
            let _ = CloseHandle(snap);
        }
        v
    }

    /// Memória (conjunto de trabalho particular, como o Gerenciador de Tarefas) e tempo de CPU (100 ns).
    pub fn proc_info(pid: u32) -> (u64, Option<u64>) {
        let Ok(h) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else { return (0, None) };
        let mut m = PROCESS_MEMORY_COUNTERS_EX2 { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
        let ram = if unsafe { GetProcessMemoryInfo(h, (&mut m as *mut PROCESS_MEMORY_COUNTERS_EX2).cast::<PROCESS_MEMORY_COUNTERS>(), m.cb) }.is_ok() {
            if m.PrivateWorkingSetSize > 0 { m.PrivateWorkingSetSize } else { m.WorkingSetSize }
        } else {
            0
        } as u64;
        let cpu = times(h);
        unsafe {
            let _ = CloseHandle(h);
        }
        (ram, cpu)
    }

    fn times(h: HANDLE) -> Option<u64> {
        let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
        unsafe { GetProcessTimes(h, &mut a, &mut b, &mut k, &mut u) }.ok()?;
        let f = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
        Some(f(k) + f(u))
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn measures_the_pc() {
        let mut probe = super::Probe::new();
        std::thread::sleep(std::time::Duration::from_millis(600));
        let (t, list) = probe.sample(true);
        assert!(t.ram_total > 1 << 30 && t.ram_used > 0 && t.ram_used <= t.ram_total);
        assert!((0.0..=100.0).contains(&t.cpu) && (0.0..=100.0).contains(&t.disk));
        assert!(list.iter().any(|p| p.ram > 0), "nenhum programa com memória");
        assert!(super::processes().iter().any(|(pid, _)| *pid == std::process::id()));
    }
}
