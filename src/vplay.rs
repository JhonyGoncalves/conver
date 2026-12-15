//! Editor de vídeo: a prévia. Cada clipe que aparece na tela tem um decodificador (um ffmpeg mandando quadros RGBA
//! já no tamanho da prévia, pela cópia leve quando há) numa thread, com uma fila curta: a interface só pega o quadro
//! da hora. Parado, um trabalhador separado tira só o quadro pedido (o último pedido vale). O som é o grafo de
//! áudio da exportação tocando pelo waveOut do Windows, e a posição dele é o relógio da prévia.

use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use crate::tools;
use crate::vedit::Color;

/// Um quadro decodificado.
#[derive(Clone)]
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// O que se pede a um decodificador: arquivo, trecho, velocidade, tamanho e cor. Se mudar, ele recomeça.
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    pub path: PathBuf,
    /// Tempo do arquivo no começo do clipe e a velocidade: o quadro `local` sai de `src0 + local * speed`.
    pub src0: f64,
    pub speed: f64,
    pub fps: f32,
    pub w: u32,
    pub h: u32,
    pub color: Color,
    /// Decodificar pela placa de vídeo: só compensa em vídeo grande sem cópia leve (ela leva o dobro do tempo para abrir).
    pub hw: bool,
}

fn ffmpeg() -> Option<PathBuf> {
    tools::find_tool("ffmpeg")
}

// ------------------------------------------------------------------ decodificador (tocando)

/// O processo de um decodificador: abrindo, rodando ou para encerrar.
enum Running {
    Opening,
    On(std::process::Child),
    Stop,
}

struct Decoder {
    want: Want,
    /// Tempo do clipe do primeiro quadro.
    from: f64,
    rx: Receiver<Arc<Frame>>,
    child: Arc<Mutex<Running>>,
    /// Quadros já tirados da fila.
    taken: u64,
    latest: Option<Arc<Frame>>,
    last_use: std::time::Instant,
}

impl Decoder {
    fn start(want: Want, from: f64) -> Option<Decoder> {
        let ff = ffmpeg()?;
        let src = (want.src0 + from * want.speed).max(0.0);
        let vf = format!("setpts=(PTS-STARTPTS)/{:.5},fps={:.3},scale={}:{}:flags=bilinear", want.speed, want.fps, want.w, want.h);
        let how: &[&str] = if want.hw { &["-hwaccel", "auto", "-threads", "2"] } else { &["-threads", "4"] };
        let mut cmd = tools::command(&ff);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            .args(how)
            .args(["-ss", &format!("{src:.3}"), "-i"])
            .arg(&want.path)
            .args(["-an", "-sn", "-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let (tx, rx): (SyncSender<Arc<Frame>>, _) = sync_channel(6);
        let child = Arc::new(Mutex::new(Running::Opening));
        let (w, h, color) = (want.w, want.h, want.color);
        let size = (w * h * 4) as usize;
        let slot = child.clone();
        // abrir e encerrar processos leva dezenas de ms: nada disso na thread da tela
        std::thread::spawn(move || {
            let Ok(mut c) = cmd.spawn() else { return };
            let mut out = c.stdout.take().unwrap();
            {
                let mut s = slot.lock().unwrap();
                if matches!(*s, Running::Stop) {
                    let _ = c.kill();
                }
                *s = Running::On(c);
            }
            loop {
                let mut buf = vec![0u8; size];
                if out.read_exact(&mut buf).is_err() {
                    break;
                }
                color.apply(&mut buf);
                if tx.send(Arc::new(Frame { w, h, rgba: buf })).is_err() {
                    break;
                }
            }
            let c = std::mem::replace(&mut *slot.lock().unwrap(), Running::Stop);
            if let Running::On(mut c) = c {
                let _ = c.kill();
                let _ = c.wait();
            }
        });
        Some(Decoder { want, from, rx, child, taken: 0, latest: None, last_use: std::time::Instant::now() })
    }

    /// Tempo do clipe do próximo quadro que vai sair.
    fn next_time(&self) -> f64 {
        self.from + self.taken as f64 / self.want.fps as f64
    }

    /// Avança até `local` e devolve o quadro da hora (sem esperar). Atrasado, descarta o que já passou; o quadro mais
    /// novo que chegou continua na tela até o certo chegar.
    fn advance(&mut self, local: f64) -> Option<Arc<Frame>> {
        self.last_use = std::time::Instant::now();
        let step = 1.0 / self.want.fps as f64;
        while self.next_time() <= local + step * 0.5 {
            match self.rx.try_recv() {
                Ok(f) => {
                    self.latest = Some(f);
                    self.taken += 1;
                }
                Err(_) => break,
            }
        }
        self.latest.clone()
    }

    /// Quanto o decodificador está atrás de `local` (segundos).
    fn behind(&self, local: f64) -> f64 {
        local - self.next_time()
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // quem espera o processo sair é a thread dele
        let mut s = self.child.lock().unwrap();
        match &mut *s {
            Running::On(c) => drop(c.kill()),
            _ => *s = Running::Stop,
        }
    }
}

// ------------------------------------------------------------------ quadro parado

#[derive(Clone, PartialEq, Debug)]
struct StillReq {
    path: PathBuf,
    t: f64,
    w: u32,
    h: u32,
    color: Color,
}

#[derive(Default)]
struct StillState {
    pending: HashMap<u64, StillReq>,
    /// O último quadro pronto de cada chave e se ele é o exato (ou o quadro-chave mais perto, que sai na hora).
    done: HashMap<u64, (StillReq, Arc<Frame>, bool)>,
}

struct Stills {
    st: Mutex<StillState>,
    wake: Condvar,
    ctx: Mutex<Option<eframe::egui::Context>>,
}

fn stills() -> &'static Stills {
    static S: OnceLock<Stills> = OnceLock::new();
    S.get_or_init(|| {
        // dois trabalhadores: o clipe principal e uma camada/transição ao mesmo tempo
        for _ in 0..2 {
            std::thread::spawn(still_worker);
        }
        Stills { st: Mutex::new(StillState::default()), wake: Condvar::new(), ctx: Mutex::new(None) }
    })
}

fn still_worker() {
    let s = stills();
    loop {
        let (key, req) = {
            let mut st = s.st.lock().unwrap();
            loop {
                if let Some(k) = st.pending.keys().next().copied() {
                    let r = st.pending.remove(&k).unwrap();
                    break (k, r);
                }
                st = s.wake.wait(st).unwrap();
            }
        };
        let repaint = || {
            if let Some(c) = s.ctx.lock().unwrap().as_ref() {
                c.request_repaint();
            }
        };
        // 1º o quadro-chave mais perto (rápido, nítido, quase no ponto); 2º o exato, se ninguém pediu outro antes
        let near = s.st.lock().unwrap().done.get(&key).is_some_and(|(r, _, _)| r.path == req.path && (r.t - req.t).abs() < 0.5);
        if !near {
            if let Some(frame) = grab(&req, true) {
                s.st.lock().unwrap().done.insert(key, (req.clone(), Arc::new(frame), false));
                repaint();
            }
            if s.st.lock().unwrap().pending.contains_key(&key) {
                continue;
            }
        }
        if let Some(frame) = grab(&req, false) {
            s.st.lock().unwrap().done.insert(key, (req, Arc::new(frame), true));
            repaint();
        }
    }
}

fn grab(r: &StillReq, fast: bool) -> Option<Frame> {
    let ff = ffmpeg()?;
    let mut c = tools::command(&ff);
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-threads", "2"]);
    if fast {
        // pula para o quadro-chave antes do ponto e entrega o primeiro quadro: não decodifica até o ponto exato
        c.args(["-noaccurate_seek", "-skip_frame", "nokey"]);
    }
    let out = c
        .args(["-ss", &format!("{:.3}", r.t.max(0.0)), "-i"])
        .arg(&r.path)
        .args(["-an", "-sn", "-frames:v", "1", "-vf", &format!("scale={}:{}:flags=bilinear", r.w, r.h), "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .output()
        .ok()?;
    let size = (r.w * r.h * 4) as usize;
    if out.stdout.len() < size {
        return None;
    }
    let mut rgba = out.stdout;
    rgba.truncate(size);
    r.color.apply(&mut rgba);
    Some(Frame { w: r.w, h: r.h, rgba })
}

// ------------------------------------------------------------------ som (waveOut no Windows, cpal no Linux)

#[cfg(windows)]
mod wave {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::Media::{MMTIME, TIME_SAMPLES};

    pub struct Out {
        h: HWAVEOUT,
        bufs: Vec<(Box<WAVEHDR>, Vec<u8>)>,
    }

    unsafe impl Send for Out {}

    pub const RATE: u32 = 48000;
    pub const BLOCK: usize = 4800 * 4; // 100 ms, 16 bits estéreo

    impl Out {
        pub fn open() -> Option<Out> {
            let fmt = WAVEFORMATEX { wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 2, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 4, nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0 };
            let mut h = HWAVEOUT::default();
            let r = unsafe { waveOutOpen(Some(&mut h), WAVE_MAPPER, &fmt, None, None, CALLBACK_NULL) };
            if r != 0 {
                return None;
            }
            let bufs = (0..8)
                .map(|_| {
                    let data = vec![0u8; BLOCK];
                    let mut hdr = Box::new(WAVEHDR::default());
                    hdr.dwFlags = WHDR_DONE;
                    (hdr, data)
                })
                .collect();
            Some(Out { h, bufs })
        }

        /// Um buffer livre para encher (índice), se houver.
        pub fn free(&mut self) -> Option<usize> {
            self.bufs.iter().position(|(h, _)| h.dwFlags & WHDR_DONE != 0)
        }

        pub fn write(&mut self, i: usize, data: &[u8]) {
            let hw = self.h;
            let (hdr, buf) = &mut self.bufs[i];
            unsafe {
                if hdr.dwFlags & WHDR_PREPARED != 0 {
                    waveOutUnprepareHeader(hw, &mut **hdr, std::mem::size_of::<WAVEHDR>() as u32);
                }
            }
            buf[..data.len()].copy_from_slice(data);
            **hdr = WAVEHDR::default();
            hdr.lpData = windows::core::PSTR(buf.as_mut_ptr());
            hdr.dwBufferLength = data.len() as u32;
            unsafe {
                waveOutPrepareHeader(hw, &mut **hdr, std::mem::size_of::<WAVEHDR>() as u32);
                waveOutWrite(hw, &mut **hdr, std::mem::size_of::<WAVEHDR>() as u32);
            }
        }

        /// Amostras já tocadas.
        pub fn position(&self) -> u64 {
            let mut t = MMTIME { wType: TIME_SAMPLES, ..Default::default() };
            unsafe {
                waveOutGetPosition(self.h, &mut t, std::mem::size_of::<MMTIME>() as u32);
                t.u.sample as u64
            }
        }

        pub fn busy(&self) -> bool {
            self.bufs.iter().any(|(h, _)| h.dwFlags & WHDR_DONE == 0)
        }
    }

    impl Drop for Out {
        fn drop(&mut self) {
            unsafe {
                waveOutReset(self.h);
                for (h, _) in &mut self.bufs {
                    if h.dwFlags & WHDR_PREPARED != 0 {
                        waveOutUnprepareHeader(self.h, &mut **h, std::mem::size_of::<WAVEHDR>() as u32);
                    }
                }
                waveOutClose(self.h);
            }
        }
    }
}

/// Linux: a mesma interface sobre o cpal (ALSA, PulseAudio ou PipeWire). A posição é o que a placa já pediu.
#[cfg(not(windows))]
mod wave {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    pub const RATE: u32 = 48000;
    pub const BLOCK: usize = 4800 * 4; // 100 ms, 16 bits estéreo
    /// Até 8 blocos na fila, como os buffers do waveOut.
    const QUEUE: usize = BLOCK / 2 * 8;

    pub struct Out {
        queue: Arc<Mutex<VecDeque<i16>>>,
        played: Arc<AtomicU64>,
        _stream: cpal::Stream,
    }

    impl Out {
        pub fn open() -> Option<Out> {
            let device = cpal::default_host().default_output_device()?;
            let config = cpal::StreamConfig { channels: 2, sample_rate: cpal::SampleRate(RATE), buffer_size: cpal::BufferSize::Default };
            let queue: Arc<Mutex<VecDeque<i16>>> = Arc::new(Mutex::new(VecDeque::with_capacity(QUEUE)));
            let played = Arc::new(AtomicU64::new(0));
            let (q, pl) = (queue.clone(), played.clone());
            let stream = device
                .build_output_stream(
                    &config,
                    move |data: &mut [i16], _| {
                        let mut q = q.lock().unwrap_or_else(|e| e.into_inner());
                        let n = data.len().min(q.len());
                        for (d, s) in data.iter_mut().zip(q.drain(..n)) {
                            *d = s;
                        }
                        data[n..].fill(0);
                        pl.fetch_add((n / 2) as u64, Ordering::Relaxed);
                    },
                    |_| {},
                    None,
                )
                .ok()?;
            stream.play().ok()?;
            Some(Out { queue, played, _stream: stream })
        }

        /// Há lugar para mais um bloco?
        pub fn free(&mut self) -> Option<usize> {
            (self.queue.lock().ok()?.len() + BLOCK / 2 <= QUEUE).then_some(0)
        }

        pub fn write(&mut self, _i: usize, data: &[u8]) {
            if let Ok(mut q) = self.queue.lock() {
                q.extend(data.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
            }
        }

        /// Amostras já tocadas.
        pub fn position(&self) -> u64 {
            self.played.load(Ordering::Relaxed)
        }

        pub fn busy(&self) -> bool {
            self.queue.lock().is_ok_and(|q| !q.is_empty())
        }
    }
}

/// O som tocando a partir de `t0`.
struct Audio {
    stop: Arc<AtomicBool>,
    /// Amostras tocadas (posição do waveOut).
    played: Arc<AtomicU64>,
    started: Arc<AtomicBool>,
}

impl Audio {
    fn start(p: &crate::vedit::Project, t0: f64) -> Audio {
        let stop = Arc::new(AtomicBool::new(false));
        let played = Arc::new(AtomicU64::new(0));
        let started = Arc::new(AtomicBool::new(false));
        let (s, pl, st) = (stop.clone(), played.clone(), started.clone());
        let pcm = crate::vexport::Pcm::open(p, t0).ok();
        std::thread::spawn(move || {
            let Some(mut src) = pcm else {
                st.store(true, Ordering::Relaxed);
                return;
            };
            let Some(mut out) = wave::Out::open() else {
                st.store(true, Ordering::Relaxed);
                return;
            };
            let mut block = vec![0u8; wave::BLOCK];
            let mut ended = false;
            while !s.load(Ordering::Relaxed) {
                if !ended {
                    if let Some(i) = out.free() {
                        // lê um bloco inteiro (o ffmpeg manda em pedaços)
                        let mut n = 0;
                        while n < block.len() {
                            match src.read(&mut block[n..]) {
                                Ok(0) | Err(_) => break,
                                Ok(k) => n += k,
                            }
                        }
                        if n == 0 {
                            ended = true;
                        } else {
                            out.write(i, &block[..n - n % 4]);
                            st.store(true, Ordering::Relaxed);
                            continue;
                        }
                    }
                } else if !out.busy() {
                    break;
                }
                pl.store(out.position(), Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        Audio { stop, played, started }
    }

    fn seconds(&self) -> f64 {
        self.played.load(Ordering::Relaxed) as f64 / wave::RATE as f64
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

// ------------------------------------------------------------------ o player

/// A prévia: relógio, decodificadores e quadros parados.
#[derive(Default)]
pub struct Player {
    pub playing: bool,
    /// Posição da agulha (segundos da linha do tempo).
    pub t: f64,
    t0: f64,
    clock: Option<std::time::Instant>,
    audio: Option<Audio>,
    decoders: HashMap<u64, Decoder>,
    /// Para tocar até aqui e parar (exportar trecho, tocar seleção).
    pub stop_at: Option<f64>,
    restart: bool,
}

impl Player {
    pub fn play(&mut self, p: &crate::vedit::Project) {
        if self.t >= p.duration() - 0.05 {
            self.t = 0.0;
        }
        self.t0 = self.t;
        self.clock = None;
        self.audio = Some(Audio::start(p, self.t));
        self.playing = true;
    }

    /// Refaz o som a partir de agora (o volume ou o áudio do projeto mudou enquanto tocava); a imagem continua.
    pub fn restart_audio(&mut self, p: &crate::vedit::Project) {
        if !self.playing {
            return;
        }
        self.t0 = self.t;
        self.clock = None;
        self.audio = Some(Audio::start(p, self.t));
    }

    pub fn pause(&mut self) {
        self.playing = false;
        self.audio = None;
        self.clock = None;
        self.decoders.clear();
        self.stop_at = None;
    }

    /// Muda a agulha. Tocando, para e volta a tocar dali (veja `take_restart`).
    pub fn seek(&mut self, t: f64) {
        self.t = t.max(0.0);
        if self.playing {
            self.playing = false;
            self.audio = None;
            self.decoders.clear();
            self.restart = true;
        }
    }

    /// A agulha mudou enquanto tocava: quem tem o projeto chama `play` de novo.
    pub fn take_restart(&mut self) -> bool {
        std::mem::take(&mut self.restart)
    }

    /// Avança o relógio (chame uma vez por quadro da interface). Devolve `true` se chegou ao fim.
    pub fn tick(&mut self, dur: f64) -> bool {
        if !self.playing {
            return false;
        }
        let a = self.audio.as_ref();
        if a.is_some_and(|a| !a.started.load(Ordering::Relaxed)) {
            // esperando o som começar: o vídeo espera junto
            return false;
        }
        let clock = *self.clock.get_or_insert_with(std::time::Instant::now);
        let by_audio = a.map(|a| a.seconds()).filter(|s| *s > 0.0);
        let elapsed = by_audio.map(|s| s.max(clock.elapsed().as_secs_f64() - 0.25).min(clock.elapsed().as_secs_f64() + 0.25)).unwrap_or_else(|| clock.elapsed().as_secs_f64());
        self.t = self.t0 + elapsed;
        let end = self.stop_at.unwrap_or(dur);
        if self.t >= end {
            self.t = end;
            self.pause();
            return true;
        }
        false
    }

    /// O quadro de um clipe/camada (`key`) no tempo `local` do clipe, enquanto toca.
    pub fn playing_frame(&mut self, key: u64, want: &Want, local: f64) -> Option<Arc<Frame>> {
        // só recomeça se mudou o pedido, voltou no tempo ou ficou muito para trás (ir em frente descartando é mais
        // rápido que buscar de novo, ainda mais em vídeo com quadros-chave espaçados)
        let restart = match self.decoders.get(&key) {
            None => true,
            Some(d) => d.want != *want || local < d.from - 0.02 || d.behind(local) > 4.0,
        };
        if restart {
            self.decoders.remove(&key);
            if let Some(d) = Decoder::start(want.clone(), local.max(0.0)) {
                self.decoders.insert(key, d);
            }
        }
        let d = self.decoders.get_mut(&key)?;
        d.advance(local)
    }

    /// Começa a decodificar um clipe que vai entrar logo (sem pegar quadro).
    pub fn preload(&mut self, key: u64, want: &Want, local: f64) {
        match self.decoders.get_mut(&key) {
            Some(d) if d.want == *want => d.last_use = std::time::Instant::now(),
            _ => {
                if let Some(d) = Decoder::start(want.clone(), local.max(0.0)) {
                    self.decoders.insert(key, d);
                }
            }
        }
    }

    /// Fecha decodificadores sem uso há mais de 1 s.
    pub fn gc(&mut self) {
        self.decoders.retain(|_, d| d.last_use.elapsed().as_secs_f64() < 1.5);
    }

    /// O quadro parado de `path` no tempo `t` do arquivo (o último pronto enquanto o pedido novo não sai), e o tempo
    /// do arquivo em que ele está.
    pub fn still(&self, ctx: &eframe::egui::Context, key: u64, want: &Want, src_t: f64) -> Option<Arc<Frame>> {
        self.still_at(ctx, key, want, src_t).map(|(f, _)| f)
    }

    pub fn still_at(&self, ctx: &eframe::egui::Context, key: u64, want: &Want, src_t: f64) -> Option<(Arc<Frame>, f64)> {
        let s = stills();
        {
            let mut c = s.ctx.lock().unwrap();
            if c.is_none() {
                *c = Some(ctx.clone());
            }
        }
        let fps = want.fps.max(1.0) as f64;
        let t = (src_t * fps).floor() / fps + 0.25 / fps;
        let req = StillReq { path: want.path.clone(), t, w: want.w, h: want.h, color: want.color };
        let mut st = s.st.lock().unwrap();
        if st.done.len() > 24 {
            st.done.retain(|k, _| *k == key);
        }
        let done = st.done.get(&key).cloned();
        let fresh = done.as_ref().is_some_and(|(r, _, exact)| *r == req && *exact);
        if !fresh && st.pending.get(&key) != Some(&req) {
            st.pending.insert(key, req);
            s.wake.notify_one();
        }
        done.map(|(r, f, _)| (f, r.t))
    }
}
