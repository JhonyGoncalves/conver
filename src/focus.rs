//! Modo foco: fecha os programas escolhidos, liga o alto desempenho, pausa a indexação e o Windows Update, esvazia a
//! memória em espera e dá prioridade alta a quem trabalha. Desligar devolve o plano de energia, os serviços e a
//! prioridade. O estado fica em `otimizar\foco.json` enquanto está ligado (se o Conver fechar, ligado continua, e o
//! ajudante de administrador religa os serviços sozinho).

use crate::winsys::{self, Act};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;

/// Ajustes da aba Otimizar (`otimizar.json`).
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Programas que o Modo foco fecha (nome do executável).
    pub close: Vec<String>,
    /// Programas que ganham prioridade alta.
    pub boost: Vec<String>,
    pub power: bool,
    pub pause: bool,
    pub purge: bool,
    /// Pastas de projetos onde procurar compilações.
    pub folders: Vec<PathBuf>,
    /// Posição do mini monitor.
    pub mini_pos: Option<[f32; 2]>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { close: Vec::new(), boost: Vec::new(), power: true, pause: true, purge: true, folders: Vec::new(), mini_pos: None }
    }
}

fn settings_path() -> PathBuf {
    crate::tools::app_dir().join("otimizar.json")
}

pub fn load() -> Settings {
    std::fs::read(settings_path()).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default()
}

pub fn save(s: &Settings) {
    let path = settings_path();
    let tmp = path.with_extension("json.tmp");
    if let Ok(d) = serde_json::to_vec_pretty(s) {
        if std::fs::write(&tmp, d).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// O que precisa ser desfeito ao desligar.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Saved {
    power: Option<String>,
    stop_file: Option<PathBuf>,
    boost: Vec<String>,
}

fn saved_path() -> PathBuf {
    crate::tools::app_dir().join("otimizar").join("foco.json")
}

#[derive(Default)]
pub struct Status {
    pub active: bool,
    pub busy: bool,
    pub log: Vec<(bool, String)>,
    /// Programas que não fecharam (talvez perguntando se quer salvar).
    pub left_open: Vec<String>,
    saved: Option<Saved>,
    loaded: bool,
}

static STATUS: Mutex<Option<Status>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Status) -> R) -> R {
    let mut g = STATUS.lock().unwrap();
    let s = g.get_or_insert_with(Status::default);
    if !s.loaded {
        s.loaded = true;
        // ligado numa abertura anterior do Conver
        if let Some(saved) = std::fs::read(saved_path()).ok().and_then(|d| serde_json::from_slice::<Saved>(&d).ok()) {
            s.active = true;
            s.saved = Some(saved);
            start_booster();
        }
    }
    f(s)
}

/// Ligado, ocupado, registro e programas que ficaram abertos.
pub fn status() -> (bool, bool, Vec<(bool, String)>, Vec<String>) {
    with(|s| (s.active, s.busy, s.log.clone(), s.left_open.clone()))
}

pub fn on(cfg: Settings, repaint: impl Fn() + Send + 'static) {
    if with(|s| std::mem::replace(&mut s.busy, true)) {
        return;
    }
    with(|s| {
        s.log.clear();
        s.left_open.clear();
    });
    std::thread::spawn(move || {
        let tr = |s: &str| crate::i18n::tr(s);
        let push = |ok: bool, t: String| with(|s| s.log.push((ok, t)));
        let mut saved = Saved { boost: cfg.boost.clone(), ..Default::default() };
        // 1. fechar programas
        if !cfg.close.is_empty() {
            let running = winsys::alive_of(&cfg.close);
            if !running.is_empty() {
                let left = winsys::close_programs(&cfg.close);
                let closed = running.len().saturating_sub(left.len());
                if closed > 0 {
                    push(true, tr(&format!("Programas fechados: {closed}")));
                }
                with(|s| s.left_open = left);
            }
        }
        // 2. plano de energia
        if cfg.power {
            let before = winsys::power_active();
            match winsys::power_high() {
                Some(hi) if Some(&hi) == before.as_ref() => push(true, tr("O plano de energia já era de alto desempenho")),
                Some(hi) if winsys::power_set(&hi) => {
                    saved.power = before;
                    push(true, tr("Plano de energia: alto desempenho"));
                }
                _ => push(false, tr("Não deu para trocar o plano de energia")),
            }
        }
        // 3. administrador: pausar a indexação e o Windows Update, esvaziar a memória em espera
        let mut acts = Vec::new();
        if cfg.pause {
            acts.extend(["WSearch", "wuauserv", "UsoSvc"].map(|s| Act::Stop(s.into())));
        }
        if cfg.purge {
            acts.push(Act::Purge);
        }
        if !acts.is_empty() {
            let r = if cfg.pause { winsys::elevated_hold(acts).map(|(l, stop)| (l, Some(stop))) } else { winsys::elevated(acts).map(|l| (l, None)) };
            match r {
                Ok((log, stop)) => {
                    saved.stop_file = stop;
                    for (ok, t) in log {
                        push(ok, t);
                    }
                }
                Err(e) => push(false, e),
            }
        }
        // 4. prioridade alta
        if !cfg.boost.is_empty() {
            let n = winsys::set_priority(&cfg.boost, true);
            push(n > 0, if n > 0 { tr(&format!("Prioridade alta: {n} processos")) } else { tr("Os programas da prioridade alta ainda não estão abertos (ganham quando abrirem)") });
        }
        if let Some(d) = saved_path().parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(saved_path(), serde_json::to_vec(&saved).unwrap_or_default());
        with(|s| {
            s.saved = Some(saved);
            s.active = true;
            s.busy = false;
        });
        start_booster();
        repaint();
    });
}

pub fn off(repaint: impl Fn() + Send + 'static) {
    if with(|s| s.busy || !s.active) {
        return;
    }
    with(|s| s.busy = true);
    std::thread::spawn(move || {
        let tr = |s: &str| crate::i18n::tr(s);
        let saved = with(|s| s.saved.take()).unwrap_or_default();
        let mut log = Vec::new();
        if let Some(g) = &saved.power {
            log.push((winsys::power_set(g), tr("Plano de energia de volta ao de antes")));
        }
        if let Some(f) = &saved.stop_file {
            // o ajudante de administrador religa a indexação e o Windows Update ao ver este arquivo
            let _ = std::fs::write(f, b"");
            log.push((true, tr("Indexação e Windows Update de volta")));
        }
        if !saved.boost.is_empty() {
            winsys::set_priority(&saved.boost, false);
            log.push((true, tr("Prioridade normal de novo")));
        }
        let _ = std::fs::remove_file(saved_path());
        with(|s| {
            s.active = false;
            s.busy = false;
            s.left_open.clear();
            s.log = log;
        });
        repaint();
    });
}

/// Fecha à força os que não fecharam.
pub fn force_close() {
    let left = with(|s| std::mem::take(&mut s.left_open));
    winsys::kill_programs(&left);
}

/// Enquanto o foco está ligado, os programas da prioridade alta que abrirem depois (cada `rustc` de uma compilação,
/// por exemplo) também ganham prioridade.
fn start_booster() {
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if RUNNING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3));
            let boost = {
                let g = STATUS.lock().unwrap();
                match g.as_ref() {
                    Some(s) if s.active => s.saved.as_ref().map(|v| v.boost.clone()).unwrap_or_default(),
                    _ => break,
                }
            };
            if !boost.is_empty() {
                winsys::set_priority(&boost, true);
            }
        }
        RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
}
