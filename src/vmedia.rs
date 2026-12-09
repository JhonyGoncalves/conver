//! Editor de vídeo: o que se calcula uma vez por arquivo e fica guardado em disco, em segundo plano, numa fila só:
//! a onda do áudio, as miniaturas da linha do tempo (só dos quadros-chave, para um vídeo de horas ficar pronto
//! rápido) e a cópia leve (proxy, 720p com quadro-chave a cada meio segundo) dos vídeos grandes, que é o que a
//! prévia toca. A exportação sempre usa o original.

use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use sha2::Digest;

use crate::tools;
use crate::vedit::{Media, MediaKind};

pub const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif", "tif", "tiff", "conver"];
pub const AUDIO_EXTS: &[&str] = &["mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "wma"];
pub const VIDEO_EXTS: &[&str] = &["mp4", "mov", "mkv", "webm", "avi", "m4v", "wmv", "flv", "ts", "mts", "m2ts", "3gp", "mpg", "mpeg"];

pub fn accepts(p: &Path) -> bool {
    let e = tools::ext_lower(p);
    IMAGE_EXTS.contains(&e.as_str()) || AUDIO_EXTS.contains(&e.as_str()) || VIDEO_EXTS.contains(&e.as_str())
}

fn ffmpeg() -> Result<PathBuf, String> {
    tools::find_tool("ffmpeg").ok_or_else(|| "ffmpeg não encontrado (deveria estar na pasta bin).".to_string())
}

/// Lê o arquivo: tipo, duração, tamanho, quadros por segundo e se tem som.
pub fn probe(path: &Path) -> Result<Media, String> {
    let ext = tools::ext_lower(path);
    if ext == "conver" || (IMAGE_EXTS.contains(&ext.as_str()) && ext != "gif") {
        let (w, h) = if ext == "conver" {
            let mut assets = Default::default();
            let d = crate::photo::load_project(path, &mut assets)?;
            (d.width, d.height)
        } else {
            image::image_dimensions(path).map_err(|e| e.to_string())?
        };
        return Ok(Media { id: 0, path: path.to_path_buf(), kind: MediaKind::Image, dur: 0.0, w, h, fps: 0.0, audio: false });
    }
    let ff = ffmpeg()?;
    // prioridade normal: quem espera é a tela (com uma exportação rodando, a prioridade baixa levava segundos)
    let out = tools::command(&ff).args(["-hide_banner", "-i"]).arg(path).output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stderr);
    let mut m = Media { id: 0, path: path.to_path_buf(), kind: MediaKind::Audio, dur: 0.0, w: 0, h: 0, fps: 0.0, audio: false };
    if let Some(i) = text.find("Duration: ") {
        let t = text.get(i + 10..i + 21).unwrap_or("");
        m.dur = crate::video::parse_timecode(t.trim()).unwrap_or(0.0);
    }
    for line in text.lines().filter(|l| l.trim_start().starts_with("Stream #")) {
        if line.contains("Audio:") {
            m.audio = true;
        }
        if line.contains("Video:") && !line.contains("attached pic") && m.kind != MediaKind::Video {
            m.kind = MediaKind::Video;
            if let Some((w, h)) = line.split([' ', ',']).find_map(|tok| {
                let (a, b) = tok.split_once('x')?;
                if a.len() < 2 || b.is_empty() {
                    return None;
                }
                Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))
            }) {
                (m.w, m.h) = (w, h);
            }
            // girado 90° (celular): largura e altura trocam
            if text.contains("rotation of -90") || text.contains("rotation of 90") || text.contains("rotate          : 90") || text.contains("rotate          : 270") {
                (m.w, m.h) = (m.h, m.w);
            }
            let parts: Vec<&str> = line.split(',').map(str::trim).collect();
            m.fps = parts.iter().find_map(|p| p.strip_suffix(" fps").and_then(|v| v.parse::<f32>().ok())).or_else(|| parts.iter().find_map(|p| p.strip_suffix(" tbr").and_then(|v| v.parse::<f32>().ok()))).unwrap_or(30.0);
        }
    }
    if m.kind == MediaKind::Audio && !m.audio {
        return Err(format!("{}: não tem vídeo nem áudio.", tools::file_name(path)));
    }
    if ext == "gif" {
        m.audio = false;
    }
    if m.dur <= 0.0 {
        return Err(format!("{}: não foi possível ler a duração.", tools::file_name(path)));
    }
    Ok(m)
}

// ------------------------------------------------------------------ o que fica guardado

/// Miniaturas da linha do tempo: uma a cada `every` segundos, RGB `w`×`h`.
pub struct Strip {
    pub every: f64,
    pub w: u32,
    pub h: u32,
    pub frames: Vec<Vec<u8>>,
    /// Pronta (as miniaturas saem dos quadros-chave: a última pode valer por mais de um passo até o fim do arquivo).
    pub done: bool,
}

/// Onda do áudio: o pico de cada centésimo de segundo (0 a 255), e níveis resumidos (décimo de segundo e segundo)
/// para o zoom afastado da linha do tempo não percorrer milhares de picos por coluna.
pub struct Wave {
    pub peaks: Vec<u8>,
    levels: [Vec<u8>; 2],
    /// A média dos picos nos mesmos três níveis: o corpo do som, sem os estalos.
    means: [Vec<u8>; 3],
    /// O som mais alto do arquivo (0 a 1), sem contar estalos: a onda usa a altura toda mesmo numa gravação baixa.
    pub loud: f32,
}

impl Wave {
    pub const PER_SEC: f64 = 100.0;

    pub fn new(peaks: Vec<u8>) -> Wave {
        let down = |v: &[u8], k: usize| v.chunks(k).map(|c| c.iter().copied().max().unwrap_or(0)).collect::<Vec<u8>>();
        let l1 = down(&peaks, 10);
        let l2 = down(&l1, 10);
        let mean = |v: &[u8], k: usize| v.chunks(k).map(|c| (c.iter().map(|x| *x as u32).sum::<u32>() / c.len() as u32) as u8).collect::<Vec<u8>>();
        // ao lado de cada pico, para o corpo ser uma curva e não dentes
        let m0: Vec<u8> = (0..peaks.len()).map(|i| { let s = &peaks[i.saturating_sub(1)..(i + 2).min(peaks.len())]; (s.iter().map(|x| *x as u32).sum::<u32>() / s.len() as u32) as u8 }).collect();
        let m1 = mean(&m0, 10);
        let m2 = mean(&m1, 10);
        let mut sorted = peaks.clone();
        sorted.sort_unstable();
        let loud = sorted.get(sorted.len() * 995 / 1000).map_or(1.0, |v| (*v as f32 / 255.0).powi(2)).clamp(0.12, 1.0);
        Wave { peaks, levels: [l1, l2], means: [m0, m1, m2], loud }
    }

    /// O corpo do som entre `a` e `b`: a média dos picos. Bem de perto, entre um centésimo e outro, é uma curva.
    pub fn body(&self, a: f64, b: f64) -> f32 {
        let span = b - a;
        let (v, per) = if span > 20.0 {
            (&self.means[2], 1.0)
        } else if span > 2.0 {
            (&self.means[1], 10.0)
        } else {
            (&self.means[0], Self::PER_SEC)
        };
        if v.is_empty() {
            return 0.0;
        }
        if span * per <= 1.5 {
            return lerp(v, (a + b) / 2.0 * per);
        }
        let i0 = ((a * per).max(0.0) as usize).min(v.len() - 1);
        let i1 = ((b * per).ceil() as usize).clamp(i0 + 1, v.len());
        v[i0..i1].iter().map(|x| *x as f32).sum::<f32>() / (i1 - i0) as f32
    }

    /// O pico entre `a` e `b`, também em curva quando a linha do tempo está bem de perto.
    pub fn top(&self, a: f64, b: f64) -> f32 {
        if (b - a) * Self::PER_SEC <= 1.5 { lerp(&self.peaks, (a + b) / 2.0 * Self::PER_SEC) } else { self.peak(a, b) as f32 }
    }

    /// O maior pico entre `a` e `b` (segundos do arquivo).
    pub fn peak(&self, a: f64, b: f64) -> u8 {
        let span = b - a;
        let (v, per): (&[u8], f64) = if span > 20.0 {
            (&self.levels[1], 1.0)
        } else if span > 2.0 {
            (&self.levels[0], 10.0)
        } else {
            (&self.peaks, Self::PER_SEC)
        };
        let i0 = ((a * per).max(0.0) as usize).min(v.len());
        let i1 = ((b * per).ceil() as usize).clamp(i0 + 1, v.len().max(i0 + 1)).min(v.len());
        v.get(i0..i1).and_then(|s| s.iter().max().copied()).unwrap_or(0)
    }
}

fn lerp(v: &[u8], at: f64) -> f32 {
    let at = (at - 0.5).max(0.0);
    let i = at as usize;
    let get = |i: usize| v.get(i).copied().unwrap_or(0) as f32;
    get(i) + (get(i + 1) - get(i)) * at.fract() as f32
}

#[derive(Default)]
struct Entry {
    strip: Option<Arc<Strip>>,
    wave: Option<Arc<Wave>>,
    proxy: Option<PathBuf>,
    /// Andamento da cópia leve (0 a 1) enquanto ela é feita.
    proxy_progress: Option<f32>,
    queued: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Task {
    Wave,
    Strip,
    Proxy,
}

struct Cache {
    entries: Mutex<HashMap<PathBuf, Entry>>,
    queue: Mutex<VecDeque<(Media, Task)>>,
    wake: Condvar,
}

fn cache() -> &'static Cache {
    static C: OnceLock<Cache> = OnceLock::new();
    C.get_or_init(|| {
        std::thread::spawn(worker);
        std::thread::spawn(prune);
        Cache { entries: Mutex::new(HashMap::new()), queue: Mutex::new(VecDeque::new()), wake: Condvar::new() }
    })
}

pub fn cache_dir() -> PathBuf {
    tools::app_dir().join("cache").join("video")
}

/// Limpa o cache (cópias leves, ondas, miniaturas): o que não foi usado há 30 dias sai, e o total fica em até 20 GB
/// (saem os mais antigos). Roda uma vez por sessão, em segundo plano.
fn prune() {
    const KEEP_DAYS: u64 = 30;
    const MAX_BYTES: u64 = 20 << 30;
    let now = std::time::SystemTime::now();
    let mut files: Vec<(PathBuf, std::time::SystemTime, u64)> = std::fs::read_dir(cache_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            // o acesso nem sempre é registrado pelo Windows: vale o mais recente entre acesso e gravação
            let used = m.accessed().ok().into_iter().chain(m.modified().ok()).max()?;
            Some((e.path(), used, m.len()))
        })
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.1));
    let mut total = 0;
    for (path, used, len) in files {
        let old = now.duration_since(used).is_ok_and(|d| d.as_secs() > KEEP_DAYS * 86_400);
        total += len;
        if old || total > MAX_BYTES {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Nome do arquivo guardado: muda se o arquivo original mudar (tamanho ou data).
fn key(path: &Path) -> String {
    let meta = std::fs::metadata(path).ok();
    let modified = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
    let mut h = sha2::Sha256::new();
    h.update(path.to_string_lossy().as_bytes());
    h.update(meta.map(|m| m.len()).unwrap_or(0).to_le_bytes());
    h.update(modified.to_le_bytes());
    h.finalize().iter().take(10).map(|b| format!("{b:02x}")).collect()
}

/// Vídeos maiores que 1080p ganham uma cópia leve para a prévia.
pub fn needs_proxy(m: &Media) -> bool {
    m.kind == MediaKind::Video && (m.w.max(m.h) > 1920 || m.w.min(m.h) > 1080)
}

/// Pede tudo o que esta mídia precisa (o que já está em disco é só lido).
pub fn request(m: &Media) {
    let c = cache();
    {
        let mut e = c.entries.lock().unwrap();
        let entry = e.entry(m.path.clone()).or_default();
        if entry.queued {
            return;
        }
        entry.queued = true;
    }
    let mut q = c.queue.lock().unwrap();
    if m.audio {
        q.push_back((m.clone(), Task::Wave));
    }
    if m.kind == MediaKind::Video {
        q.push_back((m.clone(), Task::Strip));
    }
    if m.kind == MediaKind::Video && (needs_proxy(m) || m.dur > 20.0) {
        // as cópias leves vão por último: miniaturas e ondas de tudo primeiro (quem precisa é decidido lá)
        q.push_back((m.clone(), Task::Proxy));
    }
    c.wake.notify_one();
}

pub fn strip(path: &Path) -> Option<Arc<Strip>> {
    cache().entries.lock().unwrap().get(path).and_then(|e| e.strip.clone())
}
pub fn wave(path: &Path) -> Option<Arc<Wave>> {
    cache().entries.lock().unwrap().get(path).and_then(|e| e.wave.clone())
}
/// O arquivo que a prévia deve tocar: a cópia leve, se já estiver pronta.
pub fn playable(path: &Path) -> PathBuf {
    cache().entries.lock().unwrap().get(path).and_then(|e| e.proxy.clone()).unwrap_or_else(|| path.to_path_buf())
}
pub fn proxy_progress(path: &Path) -> Option<f32> {
    cache().entries.lock().unwrap().get(path).and_then(|e| e.proxy_progress)
}
/// Quantas tarefas ainda faltam na fila (para mostrar "preparando…").
pub fn pending() -> usize {
    cache().queue.lock().unwrap().len()
}

/// Segura o trabalho de fundo (prévia tocando, gravação de tela): a próxima tarefa só começa quando soltar.
static HOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn hold(on: bool) {
    HOLD.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// O ffmpeg de fundo rodando agora (um por vez), para o Conver encerrar ao fechar: a cópia leve grava num arquivo e
/// seguiria rodando sozinha depois do app.
static CURRENT: Mutex<Option<std::process::Child>> = Mutex::new(None);

/// Encerra o trabalho de fundo (o app está fechando).
pub fn shutdown() {
    if let Some(c) = CURRENT.lock().unwrap().as_mut() {
        let _ = c.kill();
    }
}

fn adopt(child: std::process::Child) {
    *CURRENT.lock().unwrap() = Some(child);
}

fn release() -> bool {
    CURRENT.lock().unwrap().take().map(|mut c| c.wait().map(|s| s.success()).unwrap_or(false)).unwrap_or(false)
}

fn worker() {
    let c = cache();
    loop {
        let (m, task) = {
            let mut q = c.queue.lock().unwrap();
            loop {
                // segurando (gravando a tela, prévia tocando): só as cópias leves esperam
                let held = HOLD.load(std::sync::atomic::Ordering::Relaxed);
                if let Some(i) = q.iter().position(|(_, t)| !held || *t != Task::Proxy) {
                    break q.remove(i).unwrap();
                }
                if q.is_empty() {
                    q = c.wake.wait(q).unwrap();
                } else {
                    q = c.wake.wait_timeout(q, std::time::Duration::from_millis(400)).unwrap().0;
                }
            }
        };
        let _ = std::fs::create_dir_all(cache_dir());
        let k = key(&m.path);
        match task {
            Task::Wave => {
                let f = cache_dir().join(format!("{k}.onda"));
                let peaks = std::fs::read(&f).ok().or_else(|| make_wave(&m).ok().inspect(|p| {
                    let _ = std::fs::write(&f, p);
                }));
                if let Some(peaks) = peaks {
                    c.entries.lock().unwrap().entry(m.path.clone()).or_default().wave = Some(Arc::new(Wave::new(peaks)));
                }
            }
            Task::Strip => {
                let f = cache_dir().join(format!("{k}.mini"));
                let s = read_strip(&f).or_else(|| make_strip(&m, &f).ok());
                if let Some(s) = s {
                    c.entries.lock().unwrap().entry(m.path.clone()).or_default().strip = Some(Arc::new(s));
                }
            }
            Task::Proxy => {
                let f = cache_dir().join(format!("{k}.leve.mp4"));
                if !f.is_file() && !needs_proxy(&m) && !long_gop(&m.path) {
                    continue;
                }
                if f.is_file() || make_proxy(&m, &f).is_ok() {
                    let mut e = c.entries.lock().unwrap();
                    let entry = e.entry(m.path.clone()).or_default();
                    entry.proxy = Some(f);
                    entry.proxy_progress = None;
                } else {
                    c.entries.lock().unwrap().entry(m.path.clone()).or_default().proxy_progress = None;
                }
            }
        }
    }
}

fn make_wave(m: &Media) -> Result<Vec<u8>, String> {
    let ff = ffmpeg()?;
    let mut child = tools::background_command(&ff)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(&m.path)
        .args(["-vn", "-ac", "1", "-ar", "8000", "-f", "s16le", "-"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().unwrap();
    adopt(child);
    let mut peaks = Vec::with_capacity((m.dur * Wave::PER_SEC) as usize + 16);
    let mut buf = vec![0u8; 80 * 2 * 256];
    let mut carry: Vec<u8> = Vec::new();
    loop {
        let n = out.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        carry.extend_from_slice(&buf[..n]);
        let whole = carry.len() / 160 * 160;
        for blk in carry[..whole].chunks_exact(160) {
            let mut mx = 0i32;
            for s in blk.chunks_exact(2) {
                mx = mx.max((i16::from_le_bytes([s[0], s[1]]) as i32).abs());
            }
            // escala de raiz: fala baixa ainda aparece
            peaks.push(((mx as f32 / 32768.0).sqrt() * 255.0) as u8);
        }
        carry.drain(..whole);
    }
    release();
    if peaks.is_empty() {
        return Err("sem áudio".into());
    }
    Ok(peaks)
}

const STRIP_H: u32 = 54;

fn read_strip(f: &Path) -> Option<Strip> {
    let b = std::fs::read(f).ok()?;
    if b.len() < 20 {
        return None;
    }
    let w = u32::from_le_bytes(b[0..4].try_into().ok()?);
    let h = u32::from_le_bytes(b[4..8].try_into().ok()?);
    let every = f64::from_le_bytes(b[8..16].try_into().ok()?);
    let n = u32::from_le_bytes(b[16..20].try_into().ok()?) as usize;
    let size = (w * h * 3) as usize;
    if b.len() < 20 + n * size || size == 0 {
        return None;
    }
    Some(Strip { every, w, h, frames: (0..n).map(|i| b[20 + i * size..20 + (i + 1) * size].to_vec()).collect(), done: true })
}

fn make_strip(m: &Media, f: &Path) -> Result<Strip, String> {
    let ff = ffmpeg()?;
    let h = STRIP_H;
    let w = (((h as f32 * m.w.max(1) as f32 / m.h.max(1) as f32) / 2.0).round() as u32 * 2).clamp(16, 200);
    // no máximo ~1500 miniaturas, de no mínimo 1 em 1 segundo
    let every = (m.dur / 1500.0).max(1.0);
    let src = playable(&m.path);
    let mut child = tools::background_command(&ff)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-skip_frame", "nokey", "-i"])
        .arg(&src)
        .args(["-an", "-sn", "-vf", &format!("fps=1/{every:.3},scale={w}:{h}:flags=fast_bilinear"), "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().unwrap();
    adopt(child);
    let size = (w * h * 3) as usize;
    let mut frames = Vec::new();
    let mut buf = vec![0u8; size];
    let c = cache();
    loop {
        if out.read_exact(&mut buf).is_err() {
            break;
        }
        frames.push(buf.clone());
        // mostra aos poucos: um vídeo de horas tem miniaturas na tela antes de terminar
        if frames.len() % 60 == 0 {
            c.entries.lock().unwrap().entry(m.path.clone()).or_default().strip = Some(Arc::new(Strip { every, w, h, frames: frames.clone(), done: false }));
        }
    }
    release();
    if frames.is_empty() {
        return Err("sem miniaturas".into());
    }
    let mut b = Vec::with_capacity(20 + frames.len() * size);
    b.extend_from_slice(&w.to_le_bytes());
    b.extend_from_slice(&h.to_le_bytes());
    b.extend_from_slice(&every.to_le_bytes());
    b.extend_from_slice(&(frames.len() as u32).to_le_bytes());
    for fr in &frames {
        b.extend_from_slice(fr);
    }
    let _ = std::fs::write(f, b);
    Ok(Strip { every, w, h, frames, done: true })
}

/// Quadros-chave a mais de 1 s um do outro (no primeiro minuto): parar num ponto qualquer fica lento, então o
/// vídeo ganha a cópia leve (quadro-chave a cada meio segundo).
fn long_gop(path: &Path) -> bool {
    let Ok(ff) = ffmpeg() else { return false };
    let Ok(out) = tools::background_command(&ff)
        .args(["-hide_banner", "-nostdin", "-t", "60", "-skip_frame", "nokey", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-fps_mode", "passthrough", "-vf", "showinfo", "-f", "null", "-"])
        .output()
    else {
        return false;
    };
    let n = String::from_utf8_lossy(&out.stderr).matches("pts_time:").count();
    n > 0 && 60.0 / n as f64 > 1.0
}

fn make_proxy(m: &Media, f: &Path) -> Result<(), String> {
    let ff = ffmpeg()?;
    let tmp = f.with_extension("parcial.mp4");
    let scale = if m.w >= m.h { "scale=-2:720" } else { "scale=720:-2" };
    let mut child = tools::background_command(&ff)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(&m.path)
        .args(["-map", "0:v:0", "-an", "-sn", "-vf", scale, "-c:v", "libx264", "-preset", "ultrafast", "-tune", "fastdecode", "-crf", "27", "-g", "15", "-pix_fmt", "yuv420p", "-threads", "2", "-progress", "pipe:1", "-nostats"])
        .arg(&tmp)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let out = child.stdout.take().unwrap();
    adopt(child);
    let c = cache();
    for line in std::io::BufRead::lines(std::io::BufReader::new(out)).map_while(Result::ok) {
        if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
            let p = (us / 1e6 / m.dur.max(0.1)).clamp(0.0, 1.0) as f32;
            c.entries.lock().unwrap().entry(m.path.clone()).or_default().proxy_progress = Some(p);
        }
    }
    let ok = release();
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        return Err("cópia leve falhou".into());
    }
    std::fs::rename(&tmp, f).map_err(|e| e.to_string())
}

/// Imagem de uma mídia de imagem (um projeto do editor de fotos vira a imagem pronta), para a prévia e a exportação.
pub fn image_rgba(path: &Path) -> Result<image::RgbaImage, String> {
    if tools::ext_lower(path) == "conver" {
        let mut assets = Default::default();
        let d = crate::photo::load_project(path, &mut assets)?;
        return Ok(crate::photo::flatten(&d, &assets));
    }
    image::open(path).map(|i| i.to_rgba8()).map_err(|e| e.to_string())
}
