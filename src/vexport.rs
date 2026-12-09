//! Editor de vídeo: exportação com o ffmpeg, e o áudio da prévia (o mesmo grafo de áudio da exportação, a partir do
//! ponto onde a prévia começa a tocar).
//!
//! A exportação vai em partes, para nunca abrir dezenas de decodificadores de um vídeo de horas ao mesmo tempo:
//! 1. cada clipe da faixa principal (e cada transição, com os dois clipes) vira um pedaço já no tamanho do projeto,
//!    com zoom, cor e velocidade; o ffmpeg busca direto o trecho no arquivo (`-ss` antes do `-i`);
//! 2. os pedaços são emendados sem recodificar (concat) e recebem as camadas de cima e o áudio numa passada final;
//!    sem camadas, o vídeo é só copiado e só o áudio é feito.
//! Um projeto só de cortes de um vídeo H.264, sem efeito nenhum, vai pelo corte Inteligente (copia o miolo).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::tools;
use crate::vfx::{Effect, FxKind};
use crate::vplay::Frame;
use crate::vedit::{Clip, Ease, Item, Key, Look, MediaKind, Project, Visual};

fn ffmpeg() -> Result<PathBuf, String> {
    tools::find_tool("ffmpeg").ok_or_else(|| "ffmpeg não encontrado (deveria estar na pasta bin).".to_string())
}

// ------------------------------------------------------------------ codificadores

/// Codificadores de H.264 da placa de vídeo que funcionam neste PC (testados uma vez).
pub fn gpu_encoder() -> Option<&'static str> {
    static E: OnceLock<Option<&'static str>> = OnceLock::new();
    *E.get_or_init(|| {
        let ff = ffmpeg().ok()?;
        ["h264_nvenc", "h264_amf", "h264_qsv"].into_iter().find(|enc| {
            tools::command(&ff)
                .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=256x144:d=0.2", "-c:v", enc, "-f", "null", "-"])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Quality {
    #[default]
    Alta,
    Media,
    Leve,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum OutKind {
    #[default]
    Video,
    Audio,
    Gif,
}

#[derive(Clone, Debug)]
pub struct Opts {
    pub out: PathBuf,
    pub quality: Quality,
    pub kind: OutKind,
    /// Só um trecho da linha do tempo.
    pub range: Option<(f64, f64)>,
    pub gpu: bool,
    /// Altura final (a largura acompanha a proporção do projeto); `None` = a do projeto.
    pub height: Option<u32>,
}

fn os(v: &[&str]) -> Vec<OsString> {
    v.iter().map(OsString::from).collect()
}

/// Argumentos do codificador. `inter` = pedaço intermediário (vai ser recodificado depois): qualidade bem alta.
fn video_codec(gpu: bool, q: Quality, inter: bool) -> Vec<OsString> {
    let qp = if inter { 14 } else { [19, 23, 27][q as usize] };
    let enc = if gpu { gpu_encoder() } else { None };
    let mut v: Vec<String> = match enc {
        Some("h264_nvenc") => vec!["-c:v".into(), "h264_nvenc".into(), "-preset".into(), "p5".into(), "-rc".into(), "constqp".into(), "-qp".into(), qp.to_string()],
        Some("h264_amf") => vec!["-c:v".into(), "h264_amf".into(), "-quality".into(), "quality".into(), "-rc".into(), "cqp".into(), "-qp_i".into(), qp.to_string(), "-qp_p".into(), qp.to_string(), "-qp_b".into(), (qp + 2).to_string()],
        Some("h264_qsv") => vec!["-c:v".into(), "h264_qsv".into(), "-global_quality".into(), qp.to_string()],
        _ => vec!["-c:v".into(), "libx264".into(), "-preset".into(), if inter { "ultrafast" } else { "veryfast" }.into(), "-crf".into(), (qp - 1).to_string()],
    };
    // Mesma faixa em todos os pedaços: a emenda não reconfigura os filtros no meio (travava com foto JPG).
    v.extend(["-pix_fmt".into(), "yuv420p".into(), "-color_range".into(), "tv".into()]);
    v.into_iter().map(OsString::from).collect()
}

// ------------------------------------------------------------------ expressões

fn f(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" { "0".into() } else { s.to_string() }
}

/// Uma propriedade dos quadros-chave como expressão do ffmpeg em `tv` (tempo do clipe).
fn key_expr(keys: &[Key], tv: &str, get: fn(&Key) -> f32) -> String {
    let Some(first) = keys.first() else { return "1".into() };
    let mut e = f(get(keys.last().unwrap()) as f64);
    for w in keys.windows(2).rev() {
        let (a, b) = (w[0], w[1]);
        let (va, vb) = (get(&a) as f64, get(&b) as f64);
        let u = format!("clip(({tv}-{})/{},0,1)", f(a.t), f((b.t - a.t).max(1e-4)));
        let seg = match a.ease {
            Ease::Linear => format!("{}+{}*{u}", f(va), f(vb - va)),
            Ease::Suave => format!("{}+{}*({u})*({u})*(3-2*{u})", f(va), f(vb - va)),
            Ease::Salto => f(va),
        };
        e = format!("if(lt({tv},{}),{seg},{e})", f(b.t));
    }
    format!("if(lt({tv},{}),{},{e})", f(first.t), f(get(first) as f64))
}

/// Filtros de cor de um clipe (os mesmos passos de `vedit::Color::apply`).
pub fn color_filter(c: &crate::vedit::Color) -> Vec<String> {
    let mut v = Vec::new();
    if c.is_identity() {
        return v;
    }
    if c.brightness != 0.0 || c.contrast != 0.0 {
        v.push(format!("eq=brightness={}:contrast={}", f(c.brightness as f64 * 0.3), f(1.0 + c.contrast as f64)));
    }
    match c.look {
        Look::Quente => v.push("lutrgb=r='clip(val+15,0,255)':b='clip(val-15,0,255)'".into()),
        Look::Frio => v.push("lutrgb=r='clip(val-15,0,255)':b='clip(val+15,0,255)'".into()),
        Look::Desbotado => v.push("lutrgb=r='val*0.84+20':g='val*0.84+20':b='val*0.84+20'".into()),
        Look::Sepia => v.push("colorchannelmixer=.393:.769:.189:0:.349:.686:.168:0:.272:.534:.131".into()),
        _ => {}
    }
    let mut sat = 1.0 + c.saturation as f64;
    match c.look {
        Look::PretoBranco => sat = 0.0,
        Look::Vivo => sat *= 1.4,
        Look::Desbotado => sat *= 0.8,
        _ => {}
    }
    if sat != 1.0 {
        v.push(format!("eq=saturation={}", f(sat)));
    }
    v
}

/// O grafo de um projeto em construção: entradas (argumentos de cada `-i`) e filtros.
#[derive(Default)]
pub struct Graph {
    pub inputs: Vec<Vec<OsString>>,
    pub filters: Vec<String>,
    temp: Vec<PathBuf>,
    n: usize,
}

impl Graph {
    fn input(&mut self, args: Vec<OsString>) -> usize {
        self.inputs.push(args);
        self.inputs.len() - 1
    }
    fn label(&mut self, p: &str) -> String {
        self.n += 1;
        format!("{p}{}", self.n)
    }
    fn args(&self) -> Vec<OsString> {
        let mut v = Vec::new();
        for i in &self.inputs {
            v.extend(i.iter().cloned());
        }
        if !self.filters.is_empty() {
            v.push("-filter_complex".into());
            v.push(self.filters.join(";").into());
        }
        v
    }
}

impl Drop for Graph {
    fn drop(&mut self) {
        for t in &self.temp {
            let _ = std::fs::remove_file(t);
        }
    }
}

fn temp_dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("conver_video_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Uma imagem como entrada (um projeto do editor de fotos vira PNG antes).
fn image_input(g: &mut Graph, path: &Path, fps: f32, len: f64) -> Result<usize, String> {
    let file = if tools::ext_lower(path) == "conver" {
        let img = crate::vmedia::image_rgba(path)?;
        let t = temp_dir().join(format!("img_{}.png", rand_tag()));
        img.save(&t).map_err(|e| e.to_string())?;
        g.temp.push(t.clone());
        t
    } else {
        path.to_path_buf()
    };
    let mut a = os(&["-loop", "1", "-framerate", &f(fps as f64), "-t", &f(len + 0.1)]);
    // um "%" no nome faria o ffmpeg procurar uma sequência numerada
    if file.to_string_lossy().contains('%') && tools::ext_lower(&file) != "gif" {
        a.extend(os(&["-f", "image2", "-pattern_type", "none"]));
    }
    a.push("-i".into());
    a.push(file.into_os_string());
    Ok(g.input(a))
}

fn rand_tag() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

/// Vídeo do clipe entre `l0` e `l1` (tempo do clipe), no tamanho do projeto. Devolve o rótulo da saída.
fn clip_video(g: &mut Graph, p: &Project, c: &Clip, l0: f64, l1: f64) -> Result<String, String> {
    let m = p.media(c.media).ok_or("mídia do clipe não encontrada.")?;
    let (w, h, fps) = (p.width as f64, p.height as f64, p.fps);
    let len = (l1 - l0).max(1.0 / fps as f64);
    let k = if m.kind == MediaKind::Image {
        image_input(g, &m.path, fps, len)?
    } else {
        let mut a = os(&["-ss", &f(c.src_at(l0)), "-t", &f(len * c.speed + 0.05), "-i"]);
        a.push(m.path.clone().into_os_string());
        g.input(a)
    };
    let (fw, fh) = c.frame_size(m.w, m.h);
    let (sw, sh) = (fw as f64, fh as f64);
    let s0 = if c.fill { (w / sw).max(h / sh) } else { (w / sw).min(h / sh) };
    let bg = format!("0x{:02x}{:02x}{:02x}", p.background[0], p.background[1], p.background[2]);
    let mut chain = Vec::new();
    // recorte, giro e espelho (antes de tudo: daqui em diante o quadro já é o recortado)
    let [cl, ct, cr, cb] = c.crop;
    if c.crop != [0.0; 4] {
        chain.push(format!("crop=w='trunc(iw*{}/2)*2':h='trunc(ih*{}/2)*2':x='iw*{}':y='ih*{}'", f((1.0 - cl - cr).max(0.02) as f64), f((1.0 - ct - cb).max(0.02) as f64), f(cl as f64), f(ct as f64)));
    }
    match c.rotate % 360 {
        90 => chain.push("transpose=1".into()),
        180 => chain.push("hflip,vflip".into()),
        270 => chain.push("transpose=2".into()),
        _ => {}
    }
    if c.flip_h {
        chain.push("hflip".into());
    }
    if c.flip_v {
        chain.push("vflip".into());
    }
    chain.push(format!("setpts=(PTS-STARTPTS)/{}", f(c.speed)));
    chain.push(format!("fps={}", f(fps as f64)));
    let animated = c.keys.len() > 1 && c.keys.windows(2).any(|w| w[0].zoom != w[1].zoom || w[0].x != w[1].x || w[0].y != w[1].y);
    let still = crate::vedit::view_at(&c.keys, l0);
    let blur = c.blur_bg && !c.fill && !animated && still.zoom == 1.0;
    let centered = !animated && still.zoom == 1.0 && still.x == 0.5 && still.y == 0.5;
    if c.free && !centered {
        // posto à mão na prévia: o quadro por cima do fundo (a cor do projeto ou o próprio vídeo desfocado), em qualquer
        // lugar e tamanho (a mesma conta de `Clip::place`)
        let tv = format!("(t+{})", f(l0));
        let (z, x, y) = if animated {
            (key_expr(&c.keys, &tv, |k| k.zoom), key_expr(&c.keys, &tv, |k| k.x), key_expr(&c.keys, &tv, |k| k.y))
        } else {
            (f(still.zoom as f64), f(still.x as f64), f(still.y as f64))
        };
        let s = format!("({}*({z}))", f(s0));
        let eval = if animated { ":eval=frame" } else { "" };
        let (bgl, fg) = (g.label("u"), g.label("u"));
        let scale = format!("scale=w='max(2,2*trunc({sw}*{s}/2))':h='max(2,2*trunc({sh}*{s}/2))'{eval}:flags=bicubic");
        // a cor do clipe vale só para o quadro, não para a cor de fundo do projeto
        chain.extend(color_filter(&c.color));
        let pre = chain.join(",");
        if c.blur_bg {
            let (a, b) = (g.label("u"), g.label("u"));
            g.filters.push(format!("[{k}:v]{pre},split[{a}][{b}]"));
            g.filters.push(format!("[{a}]scale={w}:{h}:force_original_aspect_ratio=increase:flags=fast_bilinear,crop={w}:{h},gblur=sigma=40,eq=brightness=-0.08[{bgl}]"));
            g.filters.push(format!("[{b}]{scale}[{fg}]"));
        } else {
            g.filters.push(format!("color=c={bg}:s={w}x{h}:r={}:d={}[{bgl}]", f(fps as f64), f(len + 0.1)));
            g.filters.push(format!("[{k}:v]{pre},{scale}[{fg}]"));
        }
        let mut rest = vec![format!("overlay=x='{w}/2-({x})*{sw}*{s}':y='{h}/2-({y})*{sh}*{s}':format=yuv444")];
        if c.fade_in > 0.0 && l0 < c.fade_in {
            rest.push(format!("fade=t=in:st=0:d={}:color={bg}", f(c.fade_in - l0)));
        }
        if c.fade_out > 0.0 && l1 > c.len() - c.fade_out {
            let st = (c.len() - c.fade_out - l0).max(0.0);
            rest.push(format!("fade=t=out:st={}:d={}:color={bg}", f(st), f(c.fade_out.min(l1 - l0))));
        }
        rest.push(format!("trim=duration={}", f(len)));
        rest.push("setsar=1,scale=out_range=tv,format=yuv420p".into());
        let out = g.label("v");
        g.filters.push(format!("[{bgl}][{fg}]{}[{out}]", rest.join(",")));
        return Ok(out);
    }
    if blur {
        // o próprio vídeo, ampliado e desfocado, atrás do quadro inteiro
        let (a, b, bgl, fg) = (g.label("u"), g.label("u"), g.label("u"), g.label("u"));
        let pre = chain.join(",");
        g.filters.push(format!("[{k}:v]{pre},split[{a}][{b}]"));
        g.filters.push(format!("[{a}]scale={w}:{h}:force_original_aspect_ratio=increase:flags=fast_bilinear,crop={w}:{h},gblur=sigma=40,eq=brightness=-0.08[{bgl}]"));
        g.filters.push(format!("[{b}]scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bicubic[{fg}]"));
        let mut rest = vec![format!("overlay=(W-w)/2:(H-h)/2")];
        rest.extend(color_filter(&c.color));
        if c.fade_in > 0.0 && l0 < c.fade_in {
            rest.push(format!("fade=t=in:st=0:d={}:color={bg}", f(c.fade_in - l0)));
        }
        if c.fade_out > 0.0 && l1 > c.len() - c.fade_out {
            let st = (c.len() - c.fade_out - l0).max(0.0);
            rest.push(format!("fade=t=out:st={}:d={}:color={bg}", f(st), f(c.fade_out.min(l1 - l0))));
        }
        rest.push(format!("trim=duration={}", f(len)));
        rest.push("setsar=1,scale=out_range=tv,format=yuv420p".into());
        let out = g.label("v");
        g.filters.push(format!("[{bgl}][{fg}]{}[{out}]", rest.join(",")));
        return Ok(out);
    }
    if centered {
        if c.fill {
            chain.push(format!("scale={w}:{h}:force_original_aspect_ratio=increase:flags=bicubic,crop={w}:{h}"));
        } else {
            chain.push(format!("scale={w}:{h}:force_original_aspect_ratio=decrease:flags=bicubic,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color={bg}"));
        }
    } else {
        let tv = format!("(t+{})", f(l0));
        let (z, x, y) = if animated {
            (key_expr(&c.keys, &tv, |k| k.zoom), key_expr(&c.keys, &tv, |k| k.x), key_expr(&c.keys, &tv, |k| k.y))
        } else {
            (f(still.zoom as f64), f(still.x as f64), f(still.y as f64))
        };
        let s = format!("({}*({z}))", f(s0));
        let eval = if animated { ":eval=frame" } else { "" };
        chain.push(format!("scale=w='2*trunc({sw}*{s}/2)':h='2*trunc({sh}*{s}/2)'{eval}:flags=bicubic"));
        chain.push(format!("pad=w='max(iw,{w})':h='max(ih,{h})':x='(ow-iw)/2':y='(oh-ih)/2':color={bg}{eval}"));
        let cx = format!("max(0,({w}-{sw}*{s})/2)+({x})*{sw}*{s}-{w}/2");
        let cy = format!("max(0,({h}-{sh}*{s})/2)+({y})*{sh}*{s}-{h}/2");
        chain.push(format!("crop={w}:{h}:x='clip({cx},0,iw-{w})':y='clip({cy},0,ih-{h})'"));
    }
    chain.extend(color_filter(&c.color));
    // fade de entrada e saída do clipe (só na imagem; a transição tem filtro próprio)
    if c.fade_in > 0.0 && l0 < c.fade_in {
        chain.push(format!("fade=t=in:st={}:d={}:color={bg}", f(0.0), f(c.fade_in - l0)));
    }
    if c.fade_out > 0.0 && l1 > c.len() - c.fade_out {
        let st = (c.len() - c.fade_out - l0).max(0.0);
        chain.push(format!("fade=t=out:st={}:d={}:color={bg}", f(st), f(c.fade_out.min(l1 - l0))));
    }
    chain.push(format!("trim=duration={}", f(len)));
    chain.push("setsar=1,scale=out_range=tv,format=yuv420p".into());
    let out = g.label("v");
    g.filters.push(format!("[{k}:v]{}[{out}]", chain.join(",")));
    Ok(out)
}

// ------------------------------------------------------------------ áudio

fn atempo(speed: f64) -> Vec<String> {
    let mut v = Vec::new();
    let mut s = speed;
    while s > 2.0 {
        v.push("atempo=2".into());
        s /= 2.0;
    }
    while s < 0.5 {
        v.push("atempo=0.5".into());
        s /= 0.5;
    }
    if (s - 1.0).abs() > 1e-3 {
        v.push(format!("atempo={}", f(s)));
    }
    v
}

/// Quantas entradas um ffmpeg abre de uma vez. Cada uma custa uns 50 ms para abrir, e centenas delas não cabem na linha de
/// comando do Windows (32 mil letras): com mais do que isto o trabalho é dividido no tempo (`windows`).
const MAX_INPUTS: usize = 24;

/// Divide de `t0` a `end` em janelas com até `max` trechos (começo, fim) em cada uma, sempre no começo de um trecho.
fn windows(spans: &[(f64, f64)], t0: f64, end: f64, max: usize) -> Vec<(f64, f64)> {
    let mut list: Vec<(f64, f64)> = spans.iter().copied().filter(|(a, b)| *b > t0 && *a < end && b > a).collect();
    list.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut out, mut cur, mut inside) = (Vec::new(), t0, Vec::new());
    for (a, b) in list {
        if inside.len() >= max && a > cur + 0.05 {
            out.push((cur, a));
            cur = a;
            inside.retain(|e| *e > a);
        }
        inside.push(b);
    }
    out.push((cur, end));
    out
}

/// Uma entrada de áudio na linha do tempo: arquivo, trecho, onde começa, velocidade, volume e fades.
#[derive(Clone, Copy)]
struct ASrc<'a> {
    path: &'a Path,
    src: f64,
    len: f64,
    at: f64,
    speed: f64,
    volume: f32,
    fade_in: f64,
    fade_out: f64,
}

/// Fade de entrada (ou saída) de `d` segundos que começa em `st`, quando o som só começa a ser lido em 0: se parte dele já
/// passou (`st` negativo), continua do volume em que estava.
fn fade(out: bool, st: f64, d: f64) -> Option<String> {
    let done = (-st / d.max(1e-6)).clamp(0.0, 1.0);
    let (st, left) = (st.max(0.0), d * (1.0 - done));
    if d <= 1e-4 {
        return None;
    }
    if out {
        return Some(if left < 1e-3 { "volume=0".into() } else { format!("afade=t=out:st={}:d={}:unity={}:curve=tri", f(st), f(left), f(1.0 - done)) });
    }
    (left > 1e-3).then(|| format!("afade=t=in:st={}:d={}:silence={}:curve=tri", f(st), f(left), f(done)))
}

/// O trecho de `a` a `b` (tempo da linha) de uma entrada. Nas emendas com os trechos vizinhos, `soft` segundos a mais de
/// cada lado que se cruzam, para não estalar.
fn audio_part(g: &mut Graph, s: &ASrc, t0: f64, a: f64, b: f64, soft: (f64, f64), post: impl FnOnce(&mut Graph, String, f64) -> String) -> Option<String> {
    let (a0, b0) = ((a - soft.0).max(t0).max(s.at), (b + soft.1).min(s.at + s.len));
    if b0 - a0 <= 1e-3 {
        return None;
    }
    let mut v = os(&["-ss", &format!("{:.6}", s.src + (a0 - s.at) * s.speed), "-t", &f((b0 - a0) * s.speed + 0.05), "-i"]);
    v.push(s.path.as_os_str().to_owned());
    let k = g.input(v);
    let mut chain = vec!["aresample=48000".to_string(), "aformat=sample_fmts=fltp:channel_layouts=stereo".into(), "asetpts=PTS-STARTPTS".into()];
    chain.extend(atempo(s.speed));
    if s.volume != 1.0 {
        chain.push(format!("volume={}", f(s.volume as f64)));
    }
    chain.extend(fade(false, s.at - a0, s.fade_in));
    chain.extend(fade(true, s.at + s.len - s.fade_out - a0, s.fade_out));
    if soft.0 > 0.0 {
        chain.extend(fade(false, a - soft.0 - a0, soft.0 * 2.0));
    }
    // sem isto sobraria um pedacinho do som depois do corte (a leitura pega um pouco a mais)
    chain.push(format!("atrim=0:{}", f(b0 - a0)));
    if soft.1 > 0.0 {
        chain.extend(fade(true, b - soft.1 - a0, soft.1 * 2.0));
    }
    let l = g.label("a");
    g.filters.push(format!("[{k}:a]{}[{l}]", chain.join(",")));
    let l = post(g, l, a0);
    // em amostras: arredondado em milésimos, as emendas ficariam com falhas ou sobras
    let delay = (a0 * 48000.0).round() as i64 - (t0 * 48000.0).round() as i64;
    if delay <= 0 {
        return Some(l);
    }
    let out = g.label("a");
    g.filters.push(format!("[{l}]adelay={delay}S:all=1[{out}]"));
    Some(out)
}

/// Uma entrada com os efeitos de som que passam por ela. Só os trechos dos blocos (e a sobra do eco) são processados.
fn audio_piece(g: &mut Graph, s: &ASrc, t0: f64, t1: f64, fx: &[&Effect]) -> Vec<String> {
    let end = s.at + s.len;
    if end <= t0 + 1e-3 || s.at >= t1 || s.len <= 0.0 || s.volume <= 0.0 {
        return Vec::new();
    }
    // blocos que se sobrepõem andam juntos, na ordem em que começam
    let mut groups: Vec<(f64, f64, Vec<&Effect>)> = Vec::new();
    let mut list: Vec<&Effect> = fx.iter().copied().filter(|e| e.start < end - 1e-3 && e.end() > s.at.max(t0) + 1e-3).collect();
    list.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.lane.cmp(&b.lane)));
    for e in list {
        match groups.last_mut() {
            Some(q) if e.start < q.1 + 0.02 => {
                q.1 = q.1.max(e.end());
                q.2.push(e);
            }
            _ => groups.push((e.start, e.end(), vec![e])),
        }
    }
    const SOFT: f64 = 0.004;
    let mut v = Vec::new();
    let mut pos = s.at;
    for (a, b, list) in groups {
        let (a, b) = (a.max(s.at), b.min(end));
        let left = if a > s.at + 1e-3 { SOFT } else { 0.0 };
        let right = if b < end - 1e-3 { SOFT } else { 0.0 };
        if a > pos + 1e-3 {
            v.extend(audio_part(g, s, t0, pos, a, (if pos > s.at { SOFT } else { 0.0 }, left), |_, l, _| l));
        }
        v.extend(audio_part(g, s, t0, a, b, (left, right), |g, l, at| {
            let tail: f64 = list.iter().map(|e| e.tail()).sum();
            let mut cur = g.label("f");
            g.filters.push(format!("[{l}]apad=pad_dur={}[{cur}]", f(tail)));
            for e in list {
                cur = sound_fx(g, cur, e, at);
            }
            cur
        }));
        pos = b;
    }
    if pos < end - 1e-3 {
        v.extend(audio_part(g, s, t0, pos, end, (if pos > s.at { SOFT } else { 0.0 }, 0.0), |_, l, _| l));
    }
    v
}

/// Resposta de um ambiente (ruído que vai sumindo, mais abafado no fim), para a reverberação: duração, distância até a
/// primeira parede (segundos) e quanto o agudo some (0 a 1). Fica em disco: com os mesmos ajustes é sempre igual.
fn room(secs: f64, pre: f64, damp: f64) -> Result<PathBuf, String> {
    let file = temp_dir().join(format!("sala_{:.0}_{:.0}_{:.0}.wav", secs * 100.0, pre * 1000.0, damp * 100.0));
    if file.is_file() {
        return Ok(file);
    }
    let len = secs + pre;
    let n = (len * 48000.0) as usize + 1;
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    };
    let mut ch = [vec![0f64; n], vec![0f64; n]];
    for c in &mut ch {
        let mut low = 0.0;
        for (i, v) in c.iter_mut().enumerate() {
            let t = i as f64 / 48000.0 - pre;
            if t < 0.0 {
                continue;
            }
            let x = rnd();
            // o agudo some antes do grave
            let k = damp * (0.35 + 0.65 * (t / secs)).min(1.0);
            low = x * (1.0 - k) + low * k;
            *v = low * (-6.9 * t / secs).exp() * (t / 0.004).min(1.0);
        }
        // algumas reflexões do começo
        for _ in 0..7 {
            let at = pre + (rnd() * 0.5 + 0.5) * (secs * 0.035).min(0.15);
            if let Some(v) = c.get_mut((at * 48000.0) as usize) {
                *v += rnd() * 1.2;
            }
        }
        // sem o grave que embola, e com a mesma força em qualquer ambiente
        let (mut lp, a) = (0.0, 1.0 - (-std::f64::consts::TAU * 180.0 / 48000.0).exp());
        for v in c.iter_mut() {
            lp += (*v - lp) * a;
            *v -= lp;
        }
        let e = c.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-9);
        c.iter_mut().for_each(|v| *v /= e);
    }
    let mut out = Vec::with_capacity(44 + n * 8);
    let data = (n * 8) as u32;
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    for v in [3u16, 2] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&48000u32.to_le_bytes());
    out.extend_from_slice(&(48000u32 * 8).to_le_bytes());
    for v in [8u16, 32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for i in 0..n {
        for c in &ch {
            out.extend_from_slice(&(c[i] as f32).to_le_bytes());
        }
    }
    // outro processo pode estar lendo: aparece inteiro de uma vez
    let tmp = temp_dir().join(format!("sala_{}.tmp", rand_tag()));
    std::fs::write(&tmp, out).map_err(|e| e.to_string())?;
    if std::fs::rename(&tmp, &file).is_err() && !file.is_file() {
        return Err("não foi possível criar a reverberação.".into());
    }
    Ok(file)
}

/// Um efeito de som em `l`, que começa em `at` na linha do tempo. O trecho do bloco (com a entrada e a saída suaves) vai
/// para o efeito; nos que trocam o som, ele sai do original, e nos de ambiente o eco só se soma.
fn sound_fx(g: &mut Graph, l: String, e: &Effect, at: f64) -> String {
    let half = e.dur / 2.0;
    let (fi, fo) = (e.ease_in.min(half).max(0.008), e.ease_out.min(half).max(0.008));
    let (dry, send, gated) = (g.label("f"), g.label("f"), g.label("f"));
    g.filters.push(format!("[{l}]asplit=2[{dry}][{send}]"));
    let env: Vec<String> = fade(false, e.start - at, fi).into_iter().chain(fade(true, e.end() - fo - at, fo)).collect();
    let env = if env.is_empty() { "anull".to_string() } else { env.join(",") };
    g.filters.push(format!("[{send}]{env}[{gated}]"));
    let k = e.strength as f64;
    let v = |id: &str| e.v(id) as f64;
    let pc = |id: &str| e.v(id) as f64 / 100.0;
    let mixed = |g: &mut Graph, parts: &[(&str, f64)]| {
        let out = g.label("f");
        let w: Vec<String> = parts.iter().map(|p| f(p.1.abs())).collect();
        // o amix não aceita peso negativo: para tirar um som do outro, ele entra invertido
        let mut l = String::new();
        for (name, k) in parts {
            if *k < 0.0 {
                let inv = g.label("f");
                g.filters.push(format!("[{name}]pan=stereo|c0=-1*c0|c1=-1*c1[{inv}]"));
                l += &format!("[{inv}]");
            } else {
                l += &format!("[{name}]");
            }
        }
        g.filters.push(format!("{l}amix=inputs={}:normalize=0:dropout_transition=0:duration=first:weights='{}'[{out}]", parts.len(), w.join(" ")));
        out
    };
    // graves, agudos e volume do que sai do efeito
    let mut finish = String::new();
    if v("low").abs() > 0.05 {
        finish += &format!(",bass=f=160:g={}", f(v("low")));
    }
    if v("high").abs() > 0.05 {
        finish += &format!(",treble=f=3800:g={}", f(v("high")));
    }
    if v("gain").abs() > 0.05 {
        finish += &format!(",volume={}dB", f(v("gain")));
    }
    // quanto do original sai e quanto do efeito entra (no robô, a força é a mistura)
    let (out, level) = match e.kind {
        FxKind::Eco | FxKind::Salao | FxKind::Caverna => (1.0 - pc("dry"), 1.0),
        FxKind::Robo => (k, k),
        _ => (pc("mix"), pc("mix")),
    };
    // a saída que não é usada não pode sobrar no grafo: um `anullsink` ali faz o ffmpeg parar
    let (src, orig) = if out > 1e-3 {
        let (a, b) = (g.label("f"), g.label("f"));
        g.filters.push(format!("[{gated}]asplit=2[{a}][{b}]"));
        (a, Some(b))
    } else {
        (gated, None)
    };
    let wet = g.label("f");
    match e.kind {
        FxKind::Eco => {
            let d = 0.28 + 0.42 * k;
            let taps = |pick: &dyn Fn(i32) -> bool| {
                let (mut ms, mut dec) = (Vec::new(), Vec::new());
                for n in (1..=v("repeats").round().max(1.0) as i32).filter(|n| pick(*n)) {
                    ms.push(f(n as f64 * v("time")));
                    dec.push(f(d.powi(n).max(0.001)));
                }
                // sem nenhuma repetição deste lado
                if ms.is_empty() { "volume=0".into() } else { format!("aecho=in_gain=0:out_gain=1:delays={}:decays={}", ms.join("|"), dec.join("|")) }
            };
            let tone = format!("highpass=f=180,lowpass=f={}{finish}", f(v("cut")));
            if v("side") > 0.5 {
                // uma repetição de cada lado
                let (x, y, a, b) = (g.label("f"), g.label("f"), g.label("f"), g.label("f"));
                g.filters.push(format!("[{src}]pan=stereo|c0=0.7*c0+0.7*c1|c1=0.7*c0+0.7*c1,asplit=2[{x}][{y}]"));
                g.filters.push(format!("[{x}]{},pan=stereo|c0=c0|c1=0.15*c0[{a}]", taps(&|n| n % 2 == 1)));
                g.filters.push(format!("[{y}]{},pan=stereo|c0=0.15*c0|c1=c0[{b}]", taps(&|n| n % 2 == 0)));
                let m = mixed(g, &[(&a, 1.0), (&b, 1.0)]);
                g.filters.push(format!("[{m}]{tone}[{wet}]"));
            } else {
                g.filters.push(format!("[{src}]{},{tone}[{wet}]", taps(&|_| true)));
            }
        }
        FxKind::Salao | FxKind::Caverna => {
            match room(v("size"), v("pre") / 1000.0, pc("damp")) {
                Ok(file) => {
                    let mut a = os(&["-i"]);
                    a.push(file.into_os_string());
                    let ir = g.input(a);
                    g.filters.push(format!("[{src}][{ir}:a]afir=dry=1:wet=1:irnorm=-1:irgain=1,volume={}{finish}[{wet}]", f(0.15 + 1.1 * k)));
                }
                Err(_) => g.filters.push(format!("[{src}]volume=0[{wet}]")),
            }
        }
        _ => {
            let drive = |base: f64| if e.has("drive") { f((base * pc("drive")).max(0.15)) } else { f(base) };
            let formant = if e.has("timbre") && v("timbre") > 0.5 { ":formant=preserved" } else { "" };
            let mut chain = match e.kind {
                FxKind::VozGrave => format!("rubberband=pitch={}{formant}", f((-10.0 * k / 12.0).exp2())),
                FxKind::VozFina => format!("rubberband=pitch={}{formant}", f((11.0 * k / 12.0).exp2())),
                FxKind::Abafado => {
                    let hz = f(2600.0 * (0.13f64).powf(k));
                    let next = if pc("room") > 0.0 { let r = pc("room"); format!(",aecho=in_gain=1:out_gain=1:delays=23|41|67|97|139|191:decays={}|{}|{}|{}|{}|{}", f(r * 0.5), f(r * 0.42), f(r * 0.36), f(r * 0.28), f(r * 0.2), f(r * 0.14)) } else { String::new() };
                    format!("lowpass=f={hz},lowpass=f={hz},volume={}{next}", f(1.0 + 0.5 * k))
                }
                FxKind::DebaixoDagua => {
                    let hz = f(1500.0 * (0.25f64).powf(k));
                    let w = pc("echo");
                    let depth = ((0.1 + 0.25 * k) * pc("depth")).clamp(0.0, 1.0);
                    let wave = if depth > 0.001 { format!(",vibrato=f={}:d={}", f(v("speed")), f(depth)) } else { String::new() };
                    format!("lowpass=f={hz},lowpass=f={hz}{wave},aecho=in_gain=0.8:out_gain=1:delays=37|61:decays={}|{},volume={}", f((0.35 * w).clamp(0.001, 1.0)), f((0.25 * w).clamp(0.001, 1.0)), f(1.2 + 0.5 * k))
                }
                FxKind::Telefone => format!("highpass=f={0},highpass=f={0},lowpass=f={1},lowpass=f={1},volume={2},asoftclip=type=tanh:threshold=0.6,volume=0.9", f(180.0 + 320.0 * k), f(4800.0 - 2300.0 * k), drive(2.2)),
                FxKind::RadioAntigo => {
                    let d = (0.18 * pc("fade")).clamp(0.0, 1.0);
                    let sway = if d > 0.001 { format!(",tremolo=f=0.7:d={}", f(d)) } else { String::new() };
                    format!("highpass=f={0},highpass=f={0},lowpass=f={1},lowpass=f={1},equalizer=f=1300:t=q:w=1.2:g=6,volume={2},asoftclip=type=atan:threshold=0.45{sway},volume=1.1", f(220.0 + 280.0 * k), f(4200.0 - 1900.0 * k), drive(3.0))
                }
                FxKind::Megafone => {
                    let w = pc("echo");
                    format!("highpass=f=520,highpass=f=520,lowpass=f=3900,equalizer=f=1900:t=q:w=1:g=8,volume={},asoftclip=type=hard:threshold=0.4,aecho=in_gain=1:out_gain=0.9:delays=90|170:decays={}|{},volume=0.6", drive(2.0 + 5.0 * k), f((0.28 * w).clamp(0.001, 1.0)), f((0.14 * w).clamp(0.001, 1.0)))
                }
                // a voz sem a melodia: a fase zerada em cada janela vira um zumbido constante (a janela dá o tom dele)
                _ => {
                    let win = [256, 512, 1024][(v("tone") as usize).min(2)];
                    let m = pc("metal");
                    let metal = if m > 0.0 { format!(",aecho=in_gain=1:out_gain={}:delays=7|14|21|28:decays={}|{}|{}|{}", f(1.0 - 0.45 * m), f(0.75 * m), f(0.55 * m), f(0.4 * m), f(0.28 * m)) } else { String::new() };
                    format!("afftfilt=real='hypot(re,im)*cos(0)':imag='hypot(re,im)*sin(0)':win_size={win}:overlap=0.75,highpass=f=90,volume=2.8{metal}")
                }
            };
            let drop = if e.has("drop") { pc("drop") } else { 0.0 };
            if drop > 0.0 {
                // falhas de sinal: alguns instantes quase somem (sempre os mesmos, para a prévia e o arquivo baterem)
                chain += &format!(",asetnsamples=n=240,volume='if(lt(mod(abs(sin(floor((t+{})*9)*78.233)*43758.5),1),{}),0.06,1)':eval=frame", f(at), f(drop * 0.6));
            }
            let noise = if e.has("noise") { pc("noise") } else { 0.0 };
            let base = if e.kind == FxKind::RadioAntigo { 0.012 + 0.05 * k } else { 0.04 };
            if noise > 0.0 {
                // o chiado só durante o bloco
                let (n, x) = (g.label("f"), g.label("f"));
                g.filters.push(format!("[{src}]{chain}[{x}]"));
                g.filters.push(format!("anoisesrc=r=48000:a={}:c=pink:d={}:seed=7,highpass=f=500,lowpass=f=3800,aformat=sample_fmts=fltp:channel_layouts=stereo,{env}[{n}]", f((base * noise).min(1.0)), f((e.end() - at).max(0.05))));
                let m = mixed(g, &[(&x, 1.0), (&n, 1.0)]);
                g.filters.push(format!("[{m}]anull{finish}[{wet}]"));
            } else {
                g.filters.push(format!("[{src}]{chain}{finish}[{wet}]"));
            }
        }
    }
    match orig {
        Some(o) => mixed(g, &[(&dry, 1.0), (&o, -out), (&wet, level)]),
        None => mixed(g, &[(&dry, 1.0), (&wet, level)]),
    }
}

fn mix(g: &mut Graph, labels: Vec<String>) -> Option<String> {
    match labels.len() {
        0 => None,
        1 => labels.into_iter().next(),
        n => {
            let out = g.label("m");
            g.filters.push(format!("{}amix=inputs={n}:normalize=0:dropout_transition=0:duration=longest[{out}]", labels.iter().map(|l| format!("[{l}]")).collect::<String>()));
            Some(out)
        }
    }
}

/// As entradas de som do vídeo (faixa principal e camadas). Os clipes que só foram divididos viram uma entrada só.
fn voice_sources(p: &Project) -> Vec<ASrc<'_>> {
    let mut v: Vec<ASrc> = Vec::new();
    let mut last = None;
    for (i, (s, c)) in p.starts().iter().zip(&p.main).enumerate() {
        let Some(m) = p.media(c.media) else { continue };
        if c.mute || !m.audio || m.kind == MediaKind::Image {
            continue;
        }
        // nas transições o som de um clipe some enquanto o do outro entra
        let tin = p.trans_len(i);
        let tout = if i + 1 < p.main.len() { p.trans_len(i + 1) } else { 0.0 };
        let src = ASrc { path: &m.path, src: c.src_in, len: c.len(), at: *s, speed: c.speed, volume: c.volume, fade_in: c.fade_in.max(tin), fade_out: c.fade_out.max(tout) };
        match v.last_mut() {
            Some(l) if last == Some(i.wrapping_sub(1)) && p.follows(i) && l.volume == src.volume && l.fade_out == 0.0 && src.fade_in == 0.0 => {
                l.len = src.at + src.len - l.at;
                l.fade_out = src.fade_out;
            }
            _ => v.push(src),
        }
        last = Some(i);
    }
    for it in &p.items {
        if let Visual::Video { media, src_in, volume } = &it.visual {
            if let Some(m) = p.media(*media).filter(|m| m.audio && *volume > 0.0) {
                v.push(ASrc { path: &m.path, src: *src_in, len: it.dur, at: it.start, speed: 1.0, volume: *volume, fade_in: 0.0, fade_out: 0.0 });
            }
        }
    }
    v
}

/// O áudio do projeto a partir de `t0`, com `len` segundos. Devolve o rótulo da saída.
pub fn audio_graph(g: &mut Graph, p: &Project, t0: f64, len: f64) -> String {
    // os efeitos de som: os do vídeo mexem na voz; os de todo o som, também nas faixas de áudio
    let voice: Vec<&Effect> = p.effects.iter().filter(|e| e.kind.is_sound()).collect();
    let every: Vec<&Effect> = voice.iter().copied().filter(|e| e.alt).collect();
    let t1 = t0 + len;
    let mut speech = Vec::new();
    for s in voice_sources(p) {
        speech.extend(audio_piece(g, &s, t0, t1, &voice));
    }
    let (mut ducked, mut other) = (Vec::new(), Vec::new());
    for a in &p.audio {
        let Some(m) = p.media(a.media) else { continue };
        let src = ASrc { path: &m.path, src: a.src_in, len: a.len(), at: a.start, speed: 1.0, volume: a.volume, fade_in: a.fade_in, fade_out: a.fade_out };
        if a.duck { &mut ducked } else { &mut other }.extend(audio_piece(g, &src, t0, t1, &every));
    }
    let speech = mix(g, speech);
    let ducked = mix(g, ducked);
    let mut all = Vec::new();
    match (speech, ducked) {
        (Some(sp), Some(mu)) => {
            // ducking: a fala comanda um compressor na música
            let (a, b, out) = (g.label("s"), g.label("s"), g.label("d"));
            let ratio = f((-p.duck_db as f64 / 2.0).clamp(2.0, 20.0));
            g.filters.push(format!("[{sp}]asplit=2[{a}][{b}]"));
            g.filters.push(format!("[{mu}][{b}]sidechaincompress=threshold=0.015:ratio={ratio}:attack=40:release=600[{out}]"));
            all.push(a);
            all.push(out);
        }
        (Some(sp), None) => all.push(sp),
        (None, Some(mu)) => all.push(mu),
        (None, None) => {}
    }
    all.extend(other);
    let out = g.label("A");
    match mix(g, all) {
        // o silêncio no fim precisa ter fim: sem `whole_dur`, 1 em cada 20 exportações ficava girando para sempre
        Some(l) => g.filters.push(format!("[{l}]alimiter=limit=0.97:level=false,apad=whole_dur={0},atrim=0:{0}[{out}]", f(len))),
        None => g.filters.push(format!("anullsrc=r=48000:cl=stereo:d={}[{out}]", f(len))),
    }
    out
}

/// As janelas do som de `t0` ao fim.
fn audio_windows(p: &Project, t0: f64) -> Vec<(f64, f64)> {
    let mut spans: Vec<(f64, f64)> = voice_sources(p).iter().map(|s| (s.at, s.at + s.len)).collect();
    spans.extend(p.audio.iter().map(|a| (a.start, a.end())));
    // cada bloco de efeito divide as entradas por onde passa
    spans.extend(p.effects.iter().filter(|e| e.kind.is_sound()).flat_map(|e| [(e.start, e.end()); 2]));
    windows(&spans, t0, p.duration().max(t0 + 0.1), MAX_INPUTS)
}

/// O som do projeto (PCM 16 bits, 48 kHz, estéreo) saindo do ffmpeg. Com muitas entradas, um ffmpeg por janela, com o
/// próximo já aberto quando o da vez começa. Encerra os processos ao sair.
pub struct Pcm {
    p: Project,
    next: std::collections::VecDeque<(f64, f64)>,
    cur: Option<PcmPart>,
    ready: Option<PcmPart>,
}

struct PcmPart {
    child: std::process::Child,
    /// Bytes do começo que só servem para o eco e o compressor chegarem como estariam.
    skip: usize,
    left: usize,
}

impl Drop for PcmPart {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Pcm {
    pub fn open(p: &Project, t0: f64) -> Result<Pcm, String> {
        let mut s = Pcm { p: p.clone(), next: audio_windows(p, t0).into(), cur: None, ready: None };
        let (a, b) = s.next.pop_front().ok_or("a linha do tempo está vazia.")?;
        s.cur = Some(s.part(a, b, 0.0)?);
        Ok(s)
    }

    /// Tudo num ffmpeg só, para os testes compararem.
    #[cfg(test)]
    pub fn single(p: &Project) -> Pcm {
        let mut s = Pcm { p: p.clone(), next: Default::default(), cur: None, ready: None };
        s.cur = Some(s.part(0.0, p.duration(), 0.0).unwrap());
        s
    }

    fn part(&self, a: f64, b: f64, lead: f64) -> Result<PcmPart, String> {
        let lead = lead.min(a);
        let mut g = Graph::default();
        let out = audio_graph(&mut g, &self.p, a - lead, b - a + lead);
        let child = tools::command(&ffmpeg()?)
            .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            .args(g.args())
            .args(["-map", &format!("[{out}]"), "-f", "s16le", "-ar", "48000", "-ac", "2", "-"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let n = |t: f64| (t * 48000.0).round() as usize * 4;
        Ok(PcmPart { child, skip: n(lead), left: n(b) - n(a) })
    }

    fn prepare(&mut self) -> std::io::Result<()> {
        if self.ready.is_none() {
            if let Some((a, b)) = self.next.pop_front() {
                let tail = self.p.effects.iter().filter(|e| e.kind.is_sound() && e.start < a).map(|e| e.tail()).fold(0.0, f64::max);
                self.ready = Some(self.part(a, b, 1.0 + tail.min(4.0)).map_err(std::io::Error::other)?);
            }
        }
        Ok(())
    }
}

impl std::io::Read for Pcm {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            self.prepare()?;
            let Some(c) = &mut self.cur else { return Ok(0) };
            if c.left == 0 {
                self.cur = self.ready.take();
                continue;
            }
            let out = c.child.stdout.as_mut().unwrap();
            if c.skip > 0 {
                let mut trash = [0u8; 16384];
                let k = c.skip.min(trash.len());
                match out.read(&mut trash[..k])? {
                    0 => c.skip = 0,
                    n => c.skip -= n,
                }
                continue;
            }
            let k = c.left.min(buf.len());
            if k == 0 {
                return Ok(0);
            }
            let n = match out.read(&mut buf[..k])? {
                // acabou antes da hora: silêncio até a próxima janela, para ela entrar no tempo certo
                0 => {
                    buf[..k].fill(0);
                    k
                }
                n => n,
            };
            c.left -= n;
            return Ok(n);
        }
    }
}

/// O som inteiro como entrada da exportação: direto no grafo ou, com muitas entradas, feito antes num arquivo temporário.
fn export_audio(g: &mut Graph, p: &Project, total: f64, cancelled: &dyn Fn() -> bool) -> Result<String, String> {
    if audio_windows(p, 0.0).len() < 2 {
        return Ok(audio_graph(g, p, 0.0, total));
    }
    let file = temp_dir().join(format!("som_{}.pcm", rand_tag()));
    g.temp.push(file.clone());
    let mut out = std::io::BufWriter::new(std::fs::File::create(&file).map_err(|e| e.to_string())?);
    let mut pcm = Pcm::open(p, 0.0)?;
    let mut buf = vec![0u8; 1 << 16];
    loop {
        if cancelled() {
            return Err("Cancelado.".into());
        }
        let n = std::io::Read::read(&mut pcm, &mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        std::io::Write::write_all(&mut out, &buf[..n]).map_err(|e| e.to_string())?;
    }
    std::io::Write::flush(&mut out).map_err(|e| e.to_string())?;
    let mut a = os(&["-f", "s16le", "-ar", "48000", "-ac", "2", "-i"]);
    a.push(file.into_os_string());
    let k = g.input(a);
    let l = g.label("A");
    g.filters.push(format!("[{k}:a]anull[{l}]"));
    Ok(l)
}

// ------------------------------------------------------------------ camadas de cima

/// A camada de texto pronta, como PNG do tamanho dela, e onde fica (x, y do canto).
pub fn render_text(p: &Project, it: &Item) -> Option<(image::RgbaImage, f32, f32)> {
    let l = it.text_layer()?;
    let mut doc = crate::photo::Doc::new(p.width, p.height, None);
    let mut l = l;
    l.id = 1;
    doc.layers.push(l);
    let (pm, x, y) = crate::photo::render_subset(&doc, &Default::default(), &[1], false)?;
    Some((crate::photo::rgba_from_pixmap(&pm), x, y))
}

/// Põe uma camada sobre `base`, cujos tempos são os da linha. `from` = onde a janela começa: o que passou da camada nem é lido.
fn overlay_item(g: &mut Graph, p: &Project, it: &Item, base: String, from: f64) -> Result<String, String> {
    let fps = p.fps;
    // um quadro antes da janela: com o arredondamento dos tempos, a camada faltaria no primeiro quadro dela
    let gone = (from - it.start - 1.0 / fps as f64).max(0.0);
    let (cx, cy, w, h);
    let k = match &it.visual {
        Visual::Text(_) => {
            let Some((img, x, y)) = render_text(p, it) else { return Ok(base) };
            let t = temp_dir().join(format!("texto_{}_{}.png", it.id, rand_tag()));
            img.save(&t).map_err(|e| e.to_string())?;
            g.temp.push(t.clone());
            (w, h) = (img.width() as f64, img.height() as f64);
            (cx, cy) = (x as f64 + w / 2.0, y as f64 + h / 2.0);
            image_input(g, &t, fps, it.dur - gone)?
        }
        Visual::Image { media } => {
            let m = p.media(*media).ok_or("imagem da camada não encontrada.")?;
            (cx, cy, w, h) = (it.cx as f64, it.cy as f64, it.w as f64, it.h as f64);
            image_input(g, &m.path, fps, it.dur - gone)?
        }
        Visual::Video { media, src_in, .. } => {
            let m = p.media(*media).ok_or("vídeo da camada não encontrado.")?;
            (cx, cy, w, h) = (it.cx as f64, it.cy as f64, it.w as f64, it.h as f64);
            let mut a = os(&["-ss", &f(*src_in + gone), "-t", &f(it.dur - gone + 0.1), "-i"]);
            a.push(m.path.clone().into_os_string());
            g.input(a)
        }
    };
    let a = Item::ANIM.min(it.dur / 2.0);
    let mut chain = vec!["format=rgba".to_string(), format!("fps={}", f(fps as f64))];
    // daqui em diante, os tempos da camada (o primeiro quadro é o de `gone`)
    chain.push(format!("setpts=PTS-STARTPTS+{}/TB", f(gone)));
    if !matches!(it.visual, Visual::Text(_)) {
        chain.push(format!("scale={}:{}:flags=bicubic", (w.round() as i64).max(2), (h.round() as i64).max(2)));
    }
    if it.opacity < 1.0 {
        chain.push(format!("colorchannelmixer=aa={}", f(it.opacity as f64)));
    }
    if it.anim_in != crate::vedit::Anim::Nenhuma {
        chain.push(format!("fade=t=in:st=0:d={}:alpha=1", f(a)));
    }
    if it.anim_out != crate::vedit::Anim::Nenhuma {
        chain.push(format!("fade=t=out:st={}:d={}:alpha=1", f(it.dur - a), f(a)));
    }
    // dois quadros de sobra: quem apaga a camada na hora é o `enable`; se ela acabasse antes, faltaria no último quadro
    chain.push(format!("trim=end={}", f(it.dur + 2.0 / fps as f64)));
    chain.push(format!("setpts=PTS+{}/TB", f(it.start)));
    // crescer: a escala anda com o tempo (centro fixo)
    let grow = |an: crate::vedit::Anim| an == crate::vedit::Anim::Crescer;
    if grow(it.anim_in) || grow(it.anim_out) {
        let (s, e) = (f(it.start), f(it.end()));
        let sin = if grow(it.anim_in) { format!("if(lt(t-{s},{a}),0.6+0.4*(1-pow(1-max(0,(t-{s})/{a}),3)),1)", a = f(a)) } else { "1".into() };
        let sout = if grow(it.anim_out) { format!("if(gt(t,{e}-{a}),0.6+0.4*(1-pow(1-max(0,({e}-t)/{a}),3)),1)", a = f(a)) } else { "1".into() };
        chain.push(format!("scale=w='2*trunc(iw*{sin}*{sout}/2)':h='2*trunc(ih*{sin}*{sout}/2)':eval=frame"));
    }
    let lab = g.label("o");
    g.filters.push(format!("[{k}:v]{}[{lab}]", chain.join(",")));
    // deslocamentos de subir/deslizar
    let ph = p.height as f64;
    let (s, e, af) = (f(it.start), f(it.end()), f(a));
    let mut dx = String::from("0");
    let mut dy = String::from("0");
    let off = |an: crate::vedit::Anim, entering: bool| -> (String, String) {
        let u = if entering { format!("(t-{s})/{af}") } else { format!("({e}-t)/{af}") };
        let cond = if entering { format!("lt(t-{s},{af})") } else { format!("gt(t,{e}-{af})") };
        let k = format!("pow(1-clip({u},0,1),3)");
        match an {
            crate::vedit::Anim::Subir => ("0".into(), format!("if({cond},{}*{k},0)", f(ph * 0.06))),
            crate::vedit::Anim::Deslizar => (format!("if({cond},{}*{k},0)", f(-ph * 0.08 * if entering { 1.0 } else { -1.0 })), "0".into()),
            _ => ("0".into(), "0".into()),
        }
    };
    for (an, entering) in [(it.anim_in, true), (it.anim_out, false)] {
        let (x, y) = off(an, entering);
        if x != "0" {
            dx = format!("{dx}+{x}");
        }
        if y != "0" {
            dy = format!("{dy}+{y}");
        }
    }
    let out = g.label("b");
    g.filters.push(format!(
        "[{base}][{lab}]overlay=x='{}-w/2+{dx}':y='{}-h/2+{dy}':enable='between(t,{},{})':eof_action=pass:format=auto[{out}]",
        f(cx),
        f(cy),
        f(it.start),
        f(it.end())
    ));
    Ok(out)
}

// ------------------------------------------------------------------ exportar

fn run_ffmpeg(args: Vec<OsString>, total: f64, on_progress: &dyn Fn(f32), cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    let ff = ffmpeg()?;
    let mut child = tools::command(&ff)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-progress", "pipe:1", "-nostats"])
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let err = child.stderr.take().unwrap();
    let err_text = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut std::io::BufReader::new(err), &mut s);
        s
    });
    let out = child.stdout.take().unwrap();
    for line in std::io::BufRead::lines(std::io::BufReader::new(out)).map_while(Result::ok) {
        if cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cancelado.".into());
        }
        if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
            on_progress((us / 1e6 / total.max(0.01)).clamp(0.0, 1.0) as f32);
        }
    }
    let ok = child.wait().map(|s| s.success()).unwrap_or(false);
    if cancelled() {
        return Err("Cancelado.".into());
    }
    if !ok {
        let e = err_text.join().unwrap_or_default();
        let last = e.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("o ffmpeg falhou.").to_string();
        return Err(last);
    }
    Ok(())
}

/// Vários trabalhos do ffmpeg (argumentos e segundos de cada um). Os curtos vão quatro de cada vez: neles, quase todo o tempo
/// é de abrir o ffmpeg. `on_progress` recebe os segundos prontos.
fn run_many(jobs: Vec<(Vec<OsString>, f64)>, on_progress: &dyn Fn(f64), cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
    let total: f64 = jobs.iter().map(|j| j.1).sum();
    let n = if total / (jobs.len().max(1) as f64) < 20.0 { jobs.len().min(4) } else { 1 };
    let ready: Vec<AtomicU64> = jobs.iter().map(|_| AtomicU64::new(0)).collect();
    let (next, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    std::thread::scope(|sc| {
        let work = || -> Result<(), String> {
            loop {
                let k = next.fetch_add(1, Relaxed);
                let Some((args, len)) = jobs.get(k) else { return Ok(()) };
                if stop.load(Relaxed) {
                    return Err("Cancelado.".into());
                }
                let ms = |x: f32| ready[k].store((len * x as f64 * 1000.0) as u64, Relaxed);
                if let Err(e) = run_ffmpeg(args.clone(), *len, &ms, &|| stop.load(Relaxed)) {
                    // o erro de verdade é o do primeiro que falhou; os outros só foram interrompidos
                    return Err(if stop.swap(true, Relaxed) { "Cancelado.".into() } else { e });
                }
                ms(1.0);
            }
        };
        let threads: Vec<_> = (0..n).map(|_| sc.spawn(work)).collect();
        while threads.iter().any(|t| !t.is_finished()) {
            if cancelled() {
                stop.store(true, Relaxed);
            }
            on_progress(ready.iter().map(|r| r.load(Relaxed)).sum::<u64>() as f64 / 1000.0);
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        let errors: Vec<String> = threads.into_iter().filter_map(|t| t.join().unwrap_or_else(|_| Err("o ffmpeg falhou.".into())).err()).collect();
        match errors.iter().find(|e| *e != "Cancelado.").or(errors.first()) {
            Some(e) => Err(e.clone()),
            None => Ok(()),
        }
    })
}

/// Os pedaços da faixa principal: (clipe, l0, l1, com efeito) ou transição (clipe que entra, duração).
#[derive(Debug, PartialEq)]
enum Piece {
    Body(usize, f64, f64, bool),
    Trans(usize, f64),
}

fn pieces(p: &Project) -> Vec<Piece> {
    let mut v = Vec::new();
    let fps = p.fps as f64;
    // quadros já feitos: cada clipe vai até o quadro em que ele acaba na linha, para o arredondamento não se acumular (com
    // centenas de cortes a imagem se afastaria do som)
    let mut done = 0i64;
    for (i, (s, c)) in p.starts().iter().zip(&p.main).enumerate() {
        let tin = p.trans_len(i);
        if tin > 0.0 {
            v.push(Piece::Trans(i, tin));
            done += (tin * fps).round().max(1.0) as i64;
        }
        let tout = if i + 1 < p.main.len() { p.trans_len(i + 1) } else { 0.0 };
        let total = ((s + c.len() - tout) * fps).round() as i64 - done;
        if total > 0 {
            body(p, i, *s, tin, total, &mut v);
            done += total;
        }
    }
    v
}

/// Divide o meio de um clipe (`total` quadros a partir de `l0`) nos trechos com e sem efeito: só os com efeito passam pelo
/// Conver, quadro a quadro.
fn body(p: &Project, i: usize, start: f64, l0: f64, total: i64, v: &mut Vec<Piece>) {
    let fps = p.fps as f64;
    let mut runs: Vec<(i64, i64)> = p
        .effects
        .iter()
        .filter(|e| !e.kind.is_sound())
        .map(|e| ((((e.start - start - l0) * fps).floor() as i64).clamp(0, total), (((e.end() - start - l0) * fps).ceil() as i64).clamp(0, total)))
        .filter(|(a, b)| b > a)
        .collect();
    runs.sort();
    // um pedaço sem efeito com menos de 1 s não compensa outro ffmpeg
    let gap = fps.ceil() as i64;
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for (a, b) in runs {
        match merged.last_mut() {
            Some(m) if a - m.1 < gap => m.1 = m.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    if let Some(m) = merged.first_mut().filter(|m| m.0 < gap) {
        m.0 = 0;
    }
    if let Some(m) = merged.last_mut().filter(|m| total - m.1 < gap) {
        m.1 = total;
    }
    let at = |n: i64| l0 + n as f64 / fps;
    let mut pos = 0;
    for (a, b) in merged {
        if a > pos {
            v.push(Piece::Body(i, at(pos), at(a), false));
        }
        v.push(Piece::Body(i, at(a), at(b), true));
        pos = b;
    }
    if pos < total {
        v.push(Piece::Body(i, at(pos), at(total), false));
    }
}

/// Os quadros de um clipe saindo do ffmpeg em RGBA, no tamanho do projeto.
struct RawIn {
    rx: std::sync::mpsc::Receiver<Frame>,
    child: std::process::Child,
    err: std::thread::JoinHandle<String>,
    _g: Graph,
}

impl Drop for RawIn {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_all(r: impl std::io::Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut s = String::new();
        let _ = std::io::Read::read_to_string(&mut std::io::BufReader::new(r), &mut s);
        s
    })
}

fn last_line(s: String) -> String {
    s.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("o ffmpeg falhou.").to_string()
}

/// Ida e volta do ffmpeg para RGB com a mesma matriz de cor: o que o efeito não muda sai igual ao resto do vídeo.
struct Matrix {
    name: &'static str,
    tagged: bool,
}

impl Matrix {
    /// A marcada no arquivo; sem marca, a que os tocadores supõem pelo tamanho.
    fn of(m: &crate::vedit::Media) -> Matrix {
        if m.kind == MediaKind::Image {
            return Matrix { name: "bt601", tagged: false };
        }
        let text = ffmpeg().ok().and_then(|f| tools::command(&f).args(["-hide_banner", "-i"]).arg(&m.path).output().ok()).map(|o| String::from_utf8_lossy(&o.stderr).to_string()).unwrap_or_default();
        let line = text.lines().find(|l| l.contains("Video:") && !l.contains("attached pic")).unwrap_or("");
        let tag = [("bt709", "bt709"), ("bt2020", "bt2020"), ("smpte170m", "bt601"), ("bt470bg", "bt601")].into_iter().find(|(t, _)| line.contains(t));
        match tag {
            Some((_, name)) => Matrix { name, tagged: true },
            None => Matrix { name: if m.w.min(m.h) >= 720 { "bt709" } else { "bt601" }, tagged: false },
        }
    }
    fn to_rgb(&self) -> String {
        format!("scale=in_color_matrix={}:in_range=tv:flags=bicubic+accurate_rnd+full_chroma_int,format=rgba", self.name)
    }
    fn to_yuv(&self) -> String {
        let untag = if self.tagged { "" } else { ",setparams=colorspace=unknown" };
        format!("scale=out_color_matrix={}:out_range=tv:flags=bicubic+accurate_rnd+full_chroma_int,format=yuv420p{untag}", self.name)
    }
}

impl RawIn {
    fn open(p: &Project, c: &Clip, l0: f64, l1: f64, mx: &Matrix) -> Result<RawIn, String> {
        let mut g = Graph::default();
        let v = clip_video(&mut g, p, c, l0, l1)?;
        let out = g.label("rgb");
        g.filters.push(format!("[{v}]{}[{out}]", mx.to_rgb()));
        let mut child = tools::command(&ffmpeg()?)
            .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
            .args(g.args())
            .args(["-map", &format!("[{out}]"), "-an", "-f", "rawvideo", "-"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let err = read_all(child.stderr.take().unwrap());
        let mut pipe = child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(3);
        let (w, h) = (p.width, p.height);
        std::thread::spawn(move || {
            loop {
                let mut rgba = vec![0u8; (w * h * 4) as usize];
                if std::io::Read::read_exact(&mut pipe, &mut rgba).is_err() || tx.send(Frame { w, h, rgba }).is_err() {
                    break;
                }
            }
        });
        Ok(RawIn { rx, child, err, _g: g })
    }

    fn fail(mut self) -> String {
        let _ = self.child.kill();
        let err = std::mem::replace(&mut self.err, std::thread::spawn(String::new));
        last_line(err.join().unwrap_or_default())
    }
}

/// Um pedaço com efeito ou transição: os quadros vêm do ffmpeg, passam pelo `vfx` (o mesmo da prévia) e voltam para o
/// codificador. `t0` = tempo da linha do primeiro quadro.
fn fx_piece(p: &Project, pc: &Piece, t0: f64, codec: Vec<OsString>, file: &Path, on_progress: &dyn Fn(f32), cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    // numa transição, a do clipe que entra vale para os dois
    let (Piece::Body(i, ..) | Piece::Trans(i, _)) = *pc;
    let mx = Matrix::of(p.media(p.main[i].media).ok_or("mídia do clipe não encontrada.")?);
    let (len, mut a, mut b, kind) = match *pc {
        Piece::Body(i, l0, l1, _) => (l1 - l0, RawIn::open(p, &p.main[i], l0, l1, &mx)?, None, None),
        Piece::Trans(i, d) => {
            let prev = &p.main[i - 1];
            let a = RawIn::open(p, prev, prev.len() - d, prev.len(), &mx)?;
            (d, a, Some(RawIn::open(p, &p.main[i], 0.0, d, &mx)?), Some(p.main[i].transition.map(|t| t.kind).unwrap_or_default()))
        }
    };
    let fps = p.fps as f64;
    let frames = (len * fps).round().max(1.0) as u64;
    let mut enc = tools::command(&ffmpeg()?)
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{}x{}", p.width, p.height), "-r", &f(fps), "-i", "-", "-vf", &mx.to_yuv(), "-an", "-r", &f(fps)])
        .args(codec)
        .args(["-video_track_timescale", "90000"])
        .arg(file)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let enc_err = read_all(enc.stderr.take().unwrap());
    let mut pipe = enc.stdin.take().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel::<Frame>(3);
    let writer = std::thread::spawn(move || rx.iter().all(|f| std::io::Write::write_all(&mut pipe, &f.rgba).is_ok()));
    let mut stop = None;
    let (mut la, mut lb): (Option<Frame>, Option<Frame>) = (None, None);
    for n in 0..frames {
        if cancelled() {
            stop = Some("Cancelado.".to_string());
            break;
        }
        let t = t0 + n as f64 / fps;
        // faltou um quadro no fim do arquivo: o último continua
        if let Ok(v) = a.rx.recv() {
            la = Some(v);
        }
        if let Some(b) = &mut b {
            if let Ok(v) = b.rx.recv() {
                lb = Some(v);
            }
        }
        let img = match (&la, &lb, kind) {
            (Some(x), Some(y), Some(k)) => crate::vfx::transition(k, x, y, (n as f64 / (len * fps)) as f32),
            (Some(x), _, None) => x.clone(),
            _ => break,
        };
        let img = crate::vfx::apply(img, &crate::vfx::active(&p.effects, t + 1e-6), t);
        if tx.send(img).is_err() {
            break;
        }
        on_progress(n as f32 / frames as f32);
    }
    drop(tx);
    let wrote = writer.join().unwrap_or(false);
    if let Some(e) = stop {
        let _ = enc.kill();
        let _ = enc.wait();
        return Err(e);
    }
    if la.is_none() || (kind.is_some() && lb.is_none()) {
        let _ = enc.kill();
        let _ = enc.wait();
        a.child.wait().ok();
        return Err(if la.is_none() { a.fail() } else { b.map(|b| b.fail()).unwrap_or_default() });
    }
    let ok = enc.wait().map(|s| s.success()).unwrap_or(false);
    if !ok || !wrote {
        return Err(last_line(enc_err.join().unwrap_or_default()));
    }
    Ok(())
}

/// Só cortes de um vídeo, sem efeito: dá para copiar em vez de recodificar.
fn copy_plan(p: &Project) -> Option<(PathBuf, Vec<(f64, f64)>)> {
    let first = p.main.first()?;
    let m = p.media(first.media)?;
    let same_size = m.w == p.width && m.h == p.height && (m.fps - p.fps).abs() < 0.05;
    if m.kind != MediaKind::Video || !same_size || !p.items.is_empty() || !p.effects.is_empty() || !p.audio.is_empty() || p.main.iter().any(|c| c.media != first.media || !c.plain()) {
        return None;
    }
    // muitos pedaços curtos: quase não há miolo para copiar, e conferir cada emenda demora mais que recodificar
    if p.main.len() > 8 && p.main_end() / (p.main.len() as f64) < 5.0 {
        return None;
    }
    Some((m.path.clone(), p.main.iter().map(|c| (c.src_in, c.src_out)).collect()))
}

/// Exporta o projeto. Devolve o resumo e o arquivo.
pub fn export(project: &Project, o: &Opts, on_progress: &dyn Fn(f32), cancelled: &dyn Fn() -> bool) -> Result<(String, PathBuf), String> {
    let same = |a: &Path, b: &Path| a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y);
    if project.media.iter().any(|m| same(&m.path, &o.out)) {
        return Err("o arquivo de destino é um dos arquivos usados no projeto: escolha outro nome.".into());
    }
    let ext = tools::ext_lower(&o.out);
    let ok = match o.kind {
        OutKind::Audio => matches!(ext.as_str(), "mp3" | "m4a" | "wav"),
        OutKind::Gif => ext == "gif",
        OutKind::Video => matches!(ext.as_str(), "mp4" | "mov" | "mkv" | "m4v"),
    };
    if !ok {
        return Err(format!("formato de saída não suportado: .{ext} (vídeo: .mp4, .mov ou .mkv; som: .mp3, .m4a ou .wav)."));
    }
    // grava num arquivo à parte e só no fim troca: se falhar ou for cancelado, o que já existia continua lá
    let stem = o.out.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let part = o.out.with_file_name(format!("{stem}.conver-parcial.{ext}"));
    let r = export_into(project, o, &part, on_progress, cancelled);
    match r {
        Ok((msg, _)) => {
            let _ = std::fs::remove_file(&o.out);
            std::fs::rename(&part, &o.out).map_err(|e| {
                let _ = std::fs::remove_file(&part);
                format!("não foi possível gravar {}: {e}", o.out.display())
            })?;
            Ok((msg, o.out.clone()))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

fn export_into(project: &Project, o: &Opts, dst: &Path, on_progress: &dyn Fn(f32), cancelled: &dyn Fn() -> bool) -> Result<(String, PathBuf), String> {
    let mut p = match o.range {
        Some((a, b)) => project.slice(a, b).joined(),
        None => project.joined(),
    };
    // outra resolução: mesma proporção, tudo (camadas, textos) na escala nova
    if let Some(hh) = o.height.filter(|hh| *hh != p.height && *hh >= 64) {
        let k = hh as f32 / p.height as f32;
        p.width = ((p.width as f32 * k / 2.0).round() as u32 * 2).max(2);
        p.height = hh & !1;
        for it in &mut p.items {
            it.cx *= k;
            it.cy *= k;
            it.w *= k;
            it.h *= k;
            if let Visual::Text(l) = &mut it.visual {
                if let crate::photo::Content::Text { size, .. } = &mut l.content {
                    *size *= k;
                }
                if let Some(o) = &mut l.outline {
                    o.width *= k;
                }
                if let Some(s) = &mut l.shadow {
                    s.dx *= k;
                    s.dy *= k;
                    s.blur *= k;
                }
                if let Some(gl) = &mut l.glow {
                    gl.size *= k;
                }
            }
        }
    }
    let total = p.duration();
    if total <= 0.05 {
        return Err("a linha do tempo está vazia.".into());
    }
    let t_start = std::time::Instant::now();
    let dst = dst.to_path_buf();
    if let Some(d) = dst.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    // só áudio
    if o.kind == OutKind::Audio {
        let mut g = Graph::default();
        let a = export_audio(&mut g, &p, total, cancelled)?;
        let mut args = g.args();
        args.extend(os(&["-map", &format!("[{a}]")]));
        let codec: &[&str] = match tools::ext_lower(&dst).as_str() {
            "mp3" => &["-c:a", "libmp3lame", "-q:a", "2"],
            "wav" => &["-c:a", "pcm_s16le"],
            _ => &["-c:a", "aac", "-b:a", "192k"],
        };
        args.extend(os(codec));
        args.push(dst.clone().into_os_string());
        run_ffmpeg(args, total, on_progress, cancelled)?;
        return Ok((summary(&dst, total, t_start, "áudio"), dst));
    }
    // cópia direta (corte Inteligente)
    if o.kind == OutKind::Video {
        if let Some((src, parts)) = copy_plan(&p) {
            if let Ok(params) = crate::smartcut::check(&src) {
                let info = crate::video::probe(&src);
                match crate::smartcut::write(&src, &info, &params, &parts, &dst, on_progress, cancelled) {
                    Ok(()) => return Ok((summary(&dst, total, t_start, "copiado sem recodificar"), dst)),
                    Err(e) if e == "Cancelado." || cancelled() => return Err("Cancelado.".into()),
                    Err(_) => {}
                }
            }
        }
    }
    let work = temp_dir().join(format!("exportar_{}", rand_tag()));
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let result = (|| {
        let layers = windows(&p.items.iter().map(|i| (i.start, i.end())).collect::<Vec<_>>(), 0.0, total, MAX_INPUTS);
        let layered = layers.len() > 1;
        let overlays = !p.items.is_empty() || o.kind == OutKind::Gif;
        let list = pieces(&p);
        let starts = p.starts();
        let main_len = p.main_end();
        // 1. pedaços da faixa principal
        let weight = if layered { 0.5 } else { 0.75 };
        let mut files: Vec<PathBuf> = (0..list.len()).map(|n| work.join(format!("{n:05}.mp4"))).collect();
        let mut done = 0.0;
        let mut plain = Vec::new();
        for (pc, file) in list.iter().zip(&files) {
            let (i, l0, len) = match *pc {
                Piece::Body(i, l0, l1, _) => (i, l0, l1 - l0),
                Piece::Trans(i, d) => (i, 0.0, d),
            };
            if let Piece::Body(_, l0, l1, false) = *pc {
                let mut g = Graph::default();
                let label = clip_video(&mut g, &p, &p.main[i], l0, l1)?;
                let mut args = g.args();
                args.extend(os(&["-map", &format!("[{label}]"), "-an", "-r", &f(p.fps as f64)]));
                args.extend(video_codec(o.gpu, o.quality, overlays));
                args.extend(os(&["-video_track_timescale", "90000"]));
                args.push(file.clone().into_os_string());
                plain.push((args, len, g));
                continue;
            }
            if cancelled() {
                return Err("Cancelado.".into());
            }
            let progress = |x: f32| on_progress(((done + len * x as f64) / main_len.max(0.01) * weight) as f32);
            fx_piece(&p, pc, starts[i] + l0, video_codec(o.gpu, o.quality, overlays), file, &progress, cancelled)?;
            done += len;
        }
        let jobs: Vec<(Vec<OsString>, f64)> = plain.iter_mut().map(|(a, l, _)| (std::mem::take(a), *l)).collect();
        run_many(jobs, &|secs| on_progress(((done + secs) / main_len.max(0.01) * weight) as f32), cancelled)?;
        drop(plain);
        // a linha do tempo pode ser mais longa que a faixa principal (só camadas/áudio no fim): fundo da cor do projeto
        if total > main_len + 0.05 || files.is_empty() {
            let len = total - main_len;
            let file = work.join("99999_fundo.mp4");
            let bg = format!("color=c=0x{:02x}{:02x}{:02x}:s={}x{}:r={}:d={}", p.background[0], p.background[1], p.background[2], p.width, p.height, f(p.fps as f64), f(len.max(0.1)));
            let mut args = os(&["-f", "lavfi", "-i", &bg, "-an"]);
            args.extend(video_codec(o.gpu, o.quality, overlays));
            args.extend(os(&["-video_track_timescale", "90000"]));
            args.push(file.clone().into_os_string());
            run_ffmpeg(args, len, &|_| {}, cancelled)?;
            files.push(file);
        }
        let concat = work.join("lista.txt");
        let write_list = |files: &[PathBuf]| {
            let text: String = files.iter().map(|f| format!("file '{}'\n", f.display().to_string().replace('\'', "'\\''"))).collect();
            std::fs::write(&concat, text).map_err(|e| e.to_string())
        };
        write_list(&files)?;
        // muitas camadas (as legendas de um vídeo inteiro): uma janela de cada vez, com só as camadas dela
        if layered {
            let whole = work.join("inteiro.mp4");
            let mut a = os(&["-reinit_filter", "0", "-f", "concat", "-safe", "0", "-i"]);
            a.push(concat.clone().into_os_string());
            a.extend(os(&["-c", "copy"]));
            a.push(whole.clone().into_os_string());
            run_ffmpeg(a, total, &|_| {}, cancelled)?;
            files.clear();
            let fps = p.fps as f64;
            let mut items: Vec<&Item> = p.items.iter().collect();
            items.sort_by(|a, b| a.lane.cmp(&b.lane).then(a.start.total_cmp(&b.start)));
            for (n, (a, b)) in layers.iter().enumerate() {
                let (fa, fb) = ((a * fps).floor(), if n + 1 == layers.len() { (b * fps).round() } else { (b * fps).floor() });
                if fb <= fa {
                    continue;
                }
                let (a, b) = (fa / fps, fb / fps);
                let mut g = Graph::default();
                let mut v = os(&["-ss", &f(((fa - 0.25) / fps).max(0.0)), "-i"]);
                v.push(whole.clone().into_os_string());
                g.input(v);
                let mut base = g.label("b");
                g.filters.push(format!("[0:v]setpts=PTS-STARTPTS+{a:.6}/TB[{base}]"));
                for it in items.iter().filter(|i| i.start < b && i.end() > a) {
                    base = overlay_item(&mut g, &p, it, base, a)?;
                }
                let out = g.label("v");
                g.filters.push(format!("[{base}]setpts=PTS-{a:.6}/TB[{out}]"));
                let file = work.join(format!("camadas_{n:05}.mp4"));
                let mut args = g.args();
                args.extend(os(&["-map", &format!("[{out}]"), "-an", "-r", &f(fps), "-frames:v", &format!("{}", fb - fa)]));
                args.extend(video_codec(o.gpu, o.quality, o.kind == OutKind::Gif));
                args.extend(os(&["-video_track_timescale", "90000"]));
                args.push(file.clone().into_os_string());
                run_ffmpeg(args, b - a, &|x| on_progress((weight + 0.4 * (a + (b - a) * x as f64) / total) as f32), cancelled)?;
                files.push(file);
            }
            write_list(&files)?;
        }
        let weight = if layered { 0.9 } else { weight };
        // 2. camadas e áudio
        let mut g = Graph::default();
        let mut a = os(&["-reinit_filter", "0", "-f", "concat", "-safe", "0", "-i"]);
        a.push(concat.clone().into_os_string());
        g.input(a);
        let mut vlabel = None;
        if !p.items.is_empty() && !layered {
            let mut base = "0:v".to_string();
            let mut items: Vec<&Item> = p.items.iter().collect();
            // faixas de baixo primeiro
            items.sort_by(|a, b| a.lane.cmp(&b.lane).then(a.start.total_cmp(&b.start)));
            for it in items {
                base = overlay_item(&mut g, &p, it, base, 0.0)?;
            }
            vlabel = Some(base);
        }
        let gif = o.kind == OutKind::Gif;
        if gif {
            let src = vlabel.clone().unwrap_or_else(|| "0:v".into());
            let (s1, s2, pal, out) = (g.label("g"), g.label("g"), g.label("g"), g.label("g"));
            let w = p.width.min(640);
            g.filters.push(format!("[{src}]fps=15,scale={w}:-2:flags=lanczos,split[{s1}][{s2}]"));
            g.filters.push(format!("[{s1}]palettegen=stats_mode=diff[{pal}]"));
            g.filters.push(format!("[{s2}][{pal}]paletteuse=dither=sierra2_4a[{out}]"));
            vlabel = Some(out);
        }
        let alabel = if gif { None } else { Some(export_audio(&mut g, &p, total, cancelled)?) };
        let mut args = g.args();
        match &vlabel {
            Some(l) => args.extend(os(&["-map", &format!("[{l}]")])),
            None => args.extend(os(&["-map", "0:v"])),
        }
        if let Some(a) = &alabel {
            args.extend(os(&["-map", &format!("[{a}]")]));
        }
        if gif {
            args.extend(os(&["-loop", "0"]));
        } else if vlabel.is_some() {
            args.extend(video_codec(o.gpu, o.quality, false));
            args.extend(os(&["-r", &f(p.fps as f64)]));
        } else {
            args.extend(os(&["-c:v", "copy"]));
        }
        if alabel.is_some() {
            args.extend(os(&["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]));
        }
        args.extend(os(&["-t", &f(total)]));
        args.push(dst.clone().into_os_string());
        run_ffmpeg(args, total, &|x| on_progress(weight as f32 + (1.0 - weight as f32) * x), cancelled)?;
        let how = if (vlabel.is_some() || layered) && !gif { "camadas aplicadas" } else { "emendado sem recodificar" };
        Ok((summary(&dst, total, t_start, how), dst.clone()))
    })();
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn summary(dst: &Path, total: f64, t: std::time::Instant, how: &str) -> String {
    format!("{} • {} • {} em {:.0} s", crate::video::fmt_time(total), tools::human_size(tools::file_size(dst)), how, t.elapsed().as_secs_f64())
}
