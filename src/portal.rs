//! Linux (Wayland): a tela pelo portal do sistema (xdg-desktop-portal, ScreenCast) e o PipeWire, lido pelo
//! GStreamer (`gst-launch-1.0 pipewiresrc`) em RGBA. No Wayland nenhum programa copia a tela por conta própria: o
//! sistema pergunta o que mostrar (um monitor ou uma janela) e a resposta fica guardada (`restore_token`), então
//! a pergunta só volta se a pessoa pedir para escolher de novo.

use std::collections::HashMap;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{ObjectPath, OwnedFd, OwnedValue, Value};

use crate::tools;

/// A sessão gráfica é Wayland (no X11, o x11grab do ffmpeg grava direto).
pub fn active() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t.eq_ignore_ascii_case("wayland"))
}

/// Um quadro da tela compartilhada, RGBA.
#[derive(Clone)]
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub rgba: Arc<Vec<u8>>,
    /// Posição do monitor na área de trabalho (0, 0 para uma janela).
    pub pos: (i32, i32),
}

struct Capture {
    child: Child,
    // a sessão do portal vive enquanto a conexão existir; o fd é o do PipeWire, passado ao GStreamer
    _conn: Connection,
    _fd: OwnedFd,
    latest: Arc<Mutex<Option<Frame>>>,
    frames: Arc<AtomicU64>,
    alive: Arc<AtomicBool>,
    cursor: bool,
    used: Instant,
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);

fn token_file() -> std::path::PathBuf {
    tools::app_dir().join("portal_tela.txt")
}

/// Esquece a tela escolhida: a próxima captura pergunta de novo.
pub fn choose_again() {
    let _ = std::fs::remove_file(token_file());
    *CAPTURE.lock().unwrap() = None;
}

/// Solta a tela se ninguém pediu um quadro há um tempo (o ícone de "compartilhando a tela" some).
pub fn release_idle() {
    let mut cap = CAPTURE.lock().unwrap();
    if cap.as_ref().is_some_and(|c| c.used.elapsed() > Duration::from_secs(5)) {
        *cap = None;
    }
}

/// O quadro mais recente. Na primeira vez abre a pergunta do sistema e espera a resposta.
pub fn frame(cursor: bool) -> Result<Frame, String> {
    let mut cap = CAPTURE.lock().unwrap();
    let reuse = cap.as_mut().is_some_and(|c| c.alive.load(Ordering::Relaxed) && c.cursor == cursor);
    if !reuse {
        *cap = None;
        *cap = Some(start(cursor)?);
    }
    let c = cap.as_mut().unwrap();
    c.used = Instant::now();
    // o primeiro quadro leva um instante para chegar
    let deadline = Instant::now() + Duration::from_secs(5);
    while c.frames.load(Ordering::Relaxed) == 0 {
        if !c.alive.load(Ordering::Relaxed) {
            let e = "o GStreamer parou (no Ubuntu: sudo apt install gstreamer1.0-tools gstreamer1.0-pipewire).".to_string();
            *cap = None;
            return Err(e);
        }
        if Instant::now() > deadline {
            *cap = None;
            return Err("a tela compartilhada não mandou nenhuma imagem.".into());
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(c.latest.lock().unwrap().clone().unwrap())
}

const DEST: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";

fn err(e: impl std::fmt::Display) -> String {
    format!("portal de captura de tela: {e}")
}

/// Chama um método do portal que responde pelo sinal `Response` de um objeto `Request` e devolve os resultados.
fn request(conn: &Connection, token: &str, call: impl FnOnce() -> zbus::Result<()>) -> Result<HashMap<String, OwnedValue>, String> {
    let unique = conn.unique_name().ok_or_else(|| err("sem nome no D-Bus"))?.as_str().trim_start_matches(':').replace('.', "_");
    let path = format!("{PATH}/request/{unique}/{token}");
    let req = Proxy::new(conn, DEST, path, "org.freedesktop.portal.Request").map_err(err)?;
    // escuta antes de chamar, para não perder a resposta
    let mut signals = req.receive_signal("Response").map_err(err)?;
    call().map_err(err)?;
    let msg = signals.next().ok_or_else(|| err("sem resposta"))?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg.body().deserialize().map_err(err)?;
    match code {
        0 => Ok(results),
        1 => Err("a gravação da tela foi recusada (escolha a tela ou a janela e clique em Compartilhar).".into()),
        _ => Err(err("a pergunta foi fechada")),
    }
}

fn string_of(v: &Value) -> Option<String> {
    match v {
        Value::Str(s) => Some(s.to_string()),
        Value::ObjectPath(p) => Some(p.to_string()),
        _ => None,
    }
}

fn pair_of(v: &Value) -> Option<(i32, i32)> {
    let Value::Structure(s) = v else { return None };
    match s.fields() {
        [Value::I32(a), Value::I32(b)] => Some((*a, *b)),
        _ => None,
    }
}

/// O primeiro fluxo da resposta do `Start`: (nó do PipeWire, tamanho, posição).
fn first_stream(v: &Value) -> Option<(u32, Option<(i32, i32)>, (i32, i32))> {
    let Value::Array(list) = v else { return None };
    let Value::Structure(s) = list.iter().next()? else { return None };
    let [Value::U32(node), props] = s.fields() else { return None };
    let Value::Dict(props) = props else { return None };
    let get = |k: &str| -> Option<&Value> {
        props.iter().find(|(key, _)| matches!(key, Value::Str(s) if s.as_str() == k)).map(|(_, v)| match v {
            Value::Value(inner) => &**inner,
            other => other,
        })
    };
    let size = get("size").and_then(pair_of);
    let pos = get("position").and_then(pair_of).unwrap_or((0, 0));
    Some((*node, size, pos))
}

fn start(cursor: bool) -> Result<Capture, String> {
    let conn = Connection::session().map_err(err)?;
    let sc = Proxy::new(&conn, DEST, PATH, "org.freedesktop.portal.ScreenCast").map_err(err)?;
    let stamp = format!("conver{}", tools::temp_tag().replace(|c: char| !c.is_ascii_alphanumeric(), ""));

    // 1. sessão
    let t1 = format!("{stamp}a");
    let res = request(&conn, &t1, || {
        let mut o: HashMap<&str, Value> = HashMap::new();
        o.insert("handle_token", Value::from(t1.as_str()));
        o.insert("session_handle_token", Value::from(format!("{stamp}s")));
        sc.call_method("CreateSession", &(o,)).map(|_| ())
    })?;
    let session = res.get("session_handle").and_then(|v| string_of(v)).ok_or_else(|| err("sem sessão"))?;
    let session = ObjectPath::try_from(session.as_str()).map_err(err)?;

    // 2. o que gravar: monitor ou janela, lembrando a escolha anterior
    let modes: u32 = sc.get_property("AvailableCursorModes").unwrap_or(0);
    let want = if cursor { 2 } else { 1 };
    let saved = std::fs::read_to_string(token_file()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let t2 = format!("{stamp}b");
    request(&conn, &t2, || {
        let mut o: HashMap<&str, Value> = HashMap::new();
        o.insert("handle_token", Value::from(t2.as_str()));
        o.insert("types", Value::from(1u32 | 2u32));
        o.insert("multiple", Value::from(false));
        o.insert("persist_mode", Value::from(2u32));
        if modes & want != 0 {
            o.insert("cursor_mode", Value::from(want));
        }
        if let Some(t) = &saved {
            o.insert("restore_token", Value::from(t.as_str()));
        }
        sc.call_method("SelectSources", &(&session, o)).map(|_| ())
    })?;

    // 3. começar (aqui o sistema mostra a pergunta, se precisar)
    let t3 = format!("{stamp}c");
    let res = request(&conn, &t3, || {
        let mut o: HashMap<&str, Value> = HashMap::new();
        o.insert("handle_token", Value::from(t3.as_str()));
        sc.call_method("Start", &(&session, "", o)).map(|_| ())
    })?;
    if let Some(t) = res.get("restore_token").and_then(|v| string_of(v)) {
        let _ = std::fs::create_dir_all(tools::app_dir());
        let _ = std::fs::write(token_file(), t);
    }
    let (node, size, pos) = res.get("streams").and_then(|v| first_stream(v)).ok_or_else(|| err("nenhuma tela escolhida"))?;
    let (w, h) = size.map(|(w, h)| (w.max(16) as u32 & !1, h.max(16) as u32 & !1)).unwrap_or((1920, 1080));

    // 4. o PipeWire
    let empty: HashMap<&str, Value> = HashMap::new();
    let reply = sc.call_method("OpenPipeWireRemote", &(&session, empty)).map_err(err)?;
    let fd: OwnedFd = reply.body().deserialize().map_err(err)?;
    let raw = fd.as_raw_fd();

    let gst = tools::find_tool("gst-launch-1.0").ok_or("o GStreamer não está instalado (no Ubuntu: sudo apt install gstreamer1.0-tools gstreamer1.0-pipewire).")?;
    let mut cmd = std::process::Command::new(gst);
    cmd.args(["-q", "pipewiresrc", "fd=3", &format!("path={node}"), "do-timestamp=true", "keepalive-time=500", "always-copy=true"])
        .args(["!", "videoconvert", "!", "videoscale", "!", &format!("video/x-raw,format=RGBA,width={w},height={h}"), "!", "fdsink", "fd=1", "sync=false"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: só chamadas seguras depois do fork (dup2/fcntl); o fd do PipeWire vira o 3 do filho
    unsafe {
        cmd.pre_exec(move || {
            if raw == 3 {
                libc::fcntl(3, libc::F_SETFD, 0);
            } else if libc::dup2(raw, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("não foi possível iniciar o GStreamer: {e}"))?;
    let mut out = child.stdout.take().unwrap();
    let latest: Arc<Mutex<Option<Frame>>> = Arc::default();
    let frames = Arc::new(AtomicU64::new(0));
    let alive = Arc::new(AtomicBool::new(true));
    let (l, f, a) = (latest.clone(), frames.clone(), alive.clone());
    std::thread::spawn(move || {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        while out.read_exact(&mut buf).is_ok() {
            *l.lock().unwrap() = Some(Frame { w, h, rgba: Arc::new(buf.clone()), pos });
            f.fetch_add(1, Ordering::Relaxed);
        }
        a.store(false, Ordering::Relaxed);
    });
    Ok(Capture { child, _conn: conn, _fd: fd, latest, frames, alive, cursor, used: Instant::now() })
}
