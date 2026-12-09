//! Todas as ferramentas do Conver como operações com argumentos JSON e um esquema (JSON Schema).
//! É o núcleo usado pela linha de comando (conver-cli), pelo servidor MCP (agentes de IA) e pelas
//! predefinições. Os nomes e as descrições ficam em inglês, que é o que os agentes entendem melhor.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::imaging::{self, Aspect, Background, Filter, Fmt, ImageOp, Level, PageSize, ResizeMode};
use crate::media::{self, ACodec, AFmt};
use crate::media_extra::{self, SubSize, VAspect};
use crate::video::{self, Codec, CompressMode, CompressOpts, Res, VFmt, VLevel, VQuality};
use crate::{download, history, info, ocr, pdf, pdf_extra, qr, screenrec, separate, tools, transcribe};

/// Retornos de progresso, cancelamento e mensagens para quem chamou.
pub struct Ctx<'a> {
    pub progress: &'a (dyn Fn(f32) + Sync),
    pub cancelled: &'a (dyn Fn() -> bool + Sync),
    pub log: &'a (dyn Fn(&str) + Sync),
}

pub struct Tool {
    pub name: &'static str,
    /// Nome em português (tela de predefinições e ajuda da linha de comando).
    pub title: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
    pub run: fn(&Args, &Ctx) -> Result<Value, String>,
}

// ================================================================ argumentos

pub struct Args<'a>(pub &'a Map<String, Value>);

impl Args<'_> {
    fn get(&self, k: &str) -> Option<&Value> {
        self.0.get(k).filter(|v| !v.is_null())
    }

    pub fn str(&self, k: &str) -> Option<String> {
        self.get(k).map(|v| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
    }

    fn str_or(&self, k: &str, d: &str) -> String {
        self.str(k).unwrap_or_else(|| d.to_string())
    }

    fn num(&self, k: &str) -> Result<Option<f64>, String> {
        match self.get(k) {
            None => Ok(None),
            Some(Value::Number(n)) => Ok(n.as_f64()),
            Some(Value::String(s)) => {
                let s = s.trim().replace(',', ".");
                s.parse::<f64>().map(Some).map_err(|_| format!("\"{k}\" deve ser um número (recebido: {s})."))
            }
            Some(v) => Err(format!("\"{k}\" deve ser um número (recebido: {v}).")),
        }
    }

    fn num_or(&self, k: &str, d: f64) -> Result<f64, String> {
        Ok(self.num(k)?.unwrap_or(d))
    }

    fn bool_or(&self, k: &str, d: bool) -> Result<bool, String> {
        match self.get(k) {
            None => Ok(d),
            Some(Value::Bool(b)) => Ok(*b),
            Some(Value::String(s)) => match s.trim().to_lowercase().as_str() {
                "true" | "1" | "yes" | "sim" | "on" => Ok(true),
                "false" | "0" | "no" | "nao" | "não" | "off" => Ok(false),
                _ => Err(format!("\"{k}\" deve ser true ou false.")),
            },
            Some(Value::Number(n)) => Ok(n.as_f64().unwrap_or(0.0) != 0.0),
            Some(v) => Err(format!("\"{k}\" deve ser true ou false (recebido: {v}).")),
        }
    }

    /// Valor de uma lista fechada (sem diferenciar maiúsculas).
    fn choice<T: Copy>(&self, k: &str, options: &[(&str, T)], d: T) -> Result<T, String> {
        let Some(v) = self.str(k) else { return Ok(d) };
        let v = v.trim().to_lowercase();
        options.iter().find(|(n, _)| *n == v).map(|(_, t)| *t).ok_or_else(|| {
            let names: Vec<&str> = options.iter().map(|(n, _)| *n).collect();
            format!("\"{k}\" inválido: \"{v}\". Use um de: {}.", names.join(", "))
        })
    }

    fn strings(&self, k: &str) -> Vec<String> {
        match self.get(k) {
            Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
            Some(Value::String(s)) => vec![s.clone()],
            _ => Vec::new(),
        }
    }

    /// "files" (lista) ou "file" (um só). Pastas viram os arquivos de dentro.
    pub fn files(&self) -> Result<Vec<PathBuf>, String> {
        let mut raw = self.strings("files");
        raw.extend(self.strings("file"));
        if raw.is_empty() {
            return Err("informe os arquivos em \"files\".".into());
        }
        let mut out = Vec::new();
        for f in raw {
            let p = PathBuf::from(f.trim());
            if p.is_dir() {
                let mut inner: Vec<PathBuf> = std::fs::read_dir(&p)
                    .map_err(|e| format!("{}: {e}", p.display()))?
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_file())
                    .collect();
                inner.sort();
                out.extend(inner);
            } else if p.is_file() {
                out.push(p);
            } else {
                return Err(format!("arquivo não encontrado: {}", p.display()));
            }
        }
        Ok(out)
    }

    fn file(&self, k: &str) -> Result<PathBuf, String> {
        let p = PathBuf::from(self.str(k).ok_or_else(|| format!("informe \"{k}\"."))?);
        if p.is_file() { Ok(p) } else { Err(format!("arquivo não encontrado: {}", p.display())) }
    }

    fn out_dir(&self) -> Result<Option<PathBuf>, String> {
        match self.str("out_dir").filter(|s| !s.trim().is_empty()) {
            None => Ok(None),
            Some(d) => {
                let p = PathBuf::from(d);
                std::fs::create_dir_all(&p).map_err(|e| format!("não foi possível criar a pasta {}: {e}", p.display()))?;
                Ok(Some(p))
            }
        }
    }
}

fn filter_ext(files: Vec<PathBuf>, exts: &[&str]) -> Result<Vec<PathBuf>, String> {
    let n = files.len();
    let ok: Vec<PathBuf> = files.into_iter().filter(|f| exts.contains(&tools::ext_lower(f).as_str())).collect();
    if ok.is_empty() {
        return Err(format!("nenhum dos {n} arquivo(s) tem um formato aceito ({}).", exts.join(", ")));
    }
    Ok(ok)
}

fn images(a: &Args) -> Result<Vec<PathBuf>, String> {
    filter_ext(a.files()?, imaging::IMAGE_EXTS)
}

const MEDIA_EXTS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "mpg", "mpeg", "3gp", "ts", "gif", "mp3", "wav", "flac", "ogg",
    "oga", "m4a", "aac", "opus", "wma", "aiff", "aif", "amr",
];

fn media_files(a: &Args) -> Result<Vec<PathBuf>, String> {
    filter_ext(a.files()?, MEDIA_EXTS)
}

fn pdfs(a: &Args) -> Result<Vec<PathBuf>, String> {
    filter_ext(a.files()?, &["pdf"])
}

// ================================================================ resultados

fn result_item(input: &Path, r: &Result<(String, PathBuf), String>) -> Value {
    match r {
        Ok((info, out)) => json!({ "input": input.display().to_string(), "output": out.display().to_string(), "info": info }),
        Err(e) => json!({ "input": input.display().to_string(), "error": e }),
    }
}

/// Aplica `each` a cada arquivo, registrando no histórico, e devolve a lista de resultados.
fn batch(
    tool: &str,
    files: &[PathBuf],
    ctx: &Ctx,
    mut each: impl FnMut(&Path, &dyn Fn(f32)) -> Result<(String, PathBuf), String>,
) -> Result<Value, String> {
    let n = files.len();
    let mut items = Vec::new();
    let (mut ok, mut failed) = (0, 0);
    for (i, f) in files.iter().enumerate() {
        if (ctx.cancelled)() {
            return Err("Cancelado.".into());
        }
        (ctx.log)(&format!("[{}/{n}] {}", i + 1, tools::file_name(f)));
        let progress = |p: f32| (ctx.progress)((i as f32 + p.clamp(0.0, 1.0)) / n as f32);
        let r = each(f, &progress);
        match &r {
            Ok((info, out)) => {
                ok += 1;
                history::record(tool, &tools::file_name(f), out, info);
                (ctx.log)(&format!("✔ {} → {}   {info}", tools::file_name(f), out.display()));
            }
            Err(e) => {
                failed += 1;
                (ctx.log)(&format!("✖ {}: {e}", tools::file_name(f)));
            }
        }
        items.push(result_item(f, &r));
    }
    (ctx.progress)(1.0);
    if ok == 0 && failed > 0 {
        let first = items.first().and_then(|v| v["error"].as_str()).unwrap_or("falhou").to_string();
        return Err(if n == 1 { first } else { format!("todos os {n} arquivos falharam; o primeiro erro: {first}") });
    }
    Ok(json!({ "ok": ok, "failed": failed, "results": items }))
}

fn single(tool: &str, input: &str, r: Result<(String, PathBuf), String>) -> Result<Value, String> {
    let (info, out) = r?;
    history::record(tool, input, &out, &info);
    Ok(json!({ "output": out.display().to_string(), "info": info }))
}

// ================================================================ esquemas

fn schema(props: Value, required: &[&str]) -> Value {
    let mut p = props;
    if let Value::Object(m) = &mut p {
        if !m.contains_key("out_dir") && required.contains(&"files") {
            m.insert("out_dir".into(), json!({ "type": "string", "description": "Output folder (default: same folder as each input)." }));
        }
    }
    json!({ "type": "object", "properties": p, "required": required })
}

fn files_prop(what: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": format!("Absolute paths of the {what} (folders are expanded).") })
}

fn enum_prop(desc: &str, values: &[&str], default: &str) -> Value {
    json!({ "type": "string", "enum": values, "default": default, "description": desc })
}

fn int_prop(desc: &str, min: i64, max: i64, default: i64) -> Value {
    json!({ "type": "integer", "minimum": min, "maximum": max, "default": default, "description": desc })
}

fn num_prop(desc: &str) -> Value {
    json!({ "type": "number", "description": desc })
}

fn bool_prop(desc: &str, default: bool) -> Value {
    json!({ "type": "boolean", "default": default, "description": desc })
}

fn str_prop(desc: &str) -> Value {
    json!({ "type": "string", "description": desc })
}

// ================================================================ listas fechadas

const IMG_FMTS: &[(&str, Fmt)] = &[
    ("png", Fmt::Png), ("jpg", Fmt::Jpg), ("jpeg", Fmt::Jpg), ("webp", Fmt::Webp), ("bmp", Fmt::Bmp), ("gif", Fmt::Gif),
    ("tiff", Fmt::Tiff), ("ico", Fmt::Ico),
];
const LEVELS: &[(&str, Level)] = &[("light", Level::Leve), ("medium", Level::Media), ("strong", Level::Forte)];
const VLEVELS: &[(&str, VLevel)] = &[("light", VLevel::Leve), ("medium", VLevel::Media), ("strong", VLevel::Forte)];
const QUALITIES: &[(&str, VQuality)] = &[("high", VQuality::Alta), ("medium", VQuality::Media), ("low", VQuality::Baixa)];
const VFMTS: &[(&str, VFmt)] = &[
    ("mp4", VFmt::Mp4), ("mkv", VFmt::Mkv), ("avi", VFmt::Avi), ("mov", VFmt::Mov), ("webm", VFmt::Webm), ("flv", VFmt::Flv),
    ("wmv", VFmt::Wmv), ("gif", VFmt::Gif), ("mp3", VFmt::Mp3),
];
const AFMTS: &[(&str, AFmt)] = &[
    ("mp3", AFmt::Mp3), ("wav", AFmt::Wav), ("flac", AFmt::Flac), ("ogg", AFmt::Ogg), ("m4a", AFmt::M4a), ("opus", AFmt::Opus),
];
const ASPECTS: &[(&str, Aspect)] = &[
    ("none", Aspect::Livre), ("1:1", Aspect::Quadrado), ("4:3", Aspect::R4x3), ("3:2", Aspect::R3x2), ("16:9", Aspect::R16x9),
    ("3:4", Aspect::R3x4), ("9:16", Aspect::R9x16),
];
const VASPECTS: &[(&str, VAspect)] = &[
    ("original", VAspect::Original), ("9:16", VAspect::Vertical), ("1:1", VAspect::Quadrado), ("4:5", VAspect::R4x5),
    ("16:9", VAspect::Wide),
];

fn names<T>(list: &[(&'static str, T)]) -> Vec<&'static str> {
    let mut v: Vec<&str> = list.iter().map(|(n, _)| *n).collect();
    v.dedup();
    v.retain(|n| *n != "jpeg");
    v
}

fn parse_color(s: &str) -> Result<(u8, u8, u8), String> {
    let h = s.trim().trim_start_matches('#');
    let named = match h.to_lowercase().as_str() {
        "white" | "branco" => Some("ffffff"),
        "black" | "preto" => Some("000000"),
        _ => None,
    };
    let h = named.unwrap_or(h);
    if h.len() != 6 {
        return Err(format!("cor inválida: \"{s}\" (use #rrggbb)."));
    }
    let c = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).map_err(|_| format!("cor inválida: \"{s}\" (use #rrggbb)."));
    Ok((c(0)?, c(2)?, c(4)?))
}

fn time_arg(a: &Args, k: &str) -> Result<Option<f64>, String> {
    match a.str(k).filter(|s| !s.trim().is_empty()) {
        None => Ok(None),
        Some(s) => video::parse_timecode(&s).map(Some).ok_or_else(|| format!("\"{k}\" inválido: \"{s}\" (use segundos ou 1:30).")),
    }
}

// ================================================================ ferramentas

fn image_op(tool: &str, a: &Args, ctx: &Ctx, op: ImageOp) -> Result<Value, String> {
    let files = images(a)?;
    let out = a.out_dir()?;
    batch(tool, &files, ctx, |f, _| imaging::process_and_save(f, &op, out.as_deref()))
}

fn t_image_convert(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let fmt = a.choice("format", IMG_FMTS, Fmt::Png)?;
    image_op("Converter imagem", a, ctx, ImageOp::Convert(fmt))
}

fn t_image_resize(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let mode = match a.num("percent")? {
        Some(p) => ResizeMode::Percent(p.clamp(1.0, 1000.0) as u32),
        None => ResizeMode::Pixels {
            w: a.num_or("width", 0.0)?.max(0.0) as u32,
            h: a.num_or("height", 0.0)?.max(0.0) as u32,
            keep: a.bool_or("keep_aspect", true)?,
        },
    };
    image_op("Redimensionar", a, ctx, ImageOp::Resize(mode))
}

fn t_image_compress(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let l = a.choice("level", LEVELS, Level::Media)?;
    image_op("Comprimir imagem", a, ctx, ImageOp::Compress(l))
}

fn t_image_quality(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let q = a.num_or("quality", 75.0)?.clamp(1.0, 100.0) as u8;
    image_op("Diminuir qualidade", a, ctx, ImageOp::Quality(q))
}

fn t_image_transform(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let rotate = a.num_or("rotate", 0.0)? as i64;
    let rotate = rotate.rem_euclid(360) as u16;
    if rotate % 90 != 0 {
        return Err("\"rotate\" deve ser 0, 90, 180 ou 270.".into());
    }
    let op = ImageOp::Transform {
        rotate,
        flip_h: a.bool_or("flip_horizontal", false)?,
        flip_v: a.bool_or("flip_vertical", false)?,
        aspect: a.choice("crop_aspect", ASPECTS, Aspect::Livre)?,
    };
    image_op("Girar e recortar", a, ctx, op)
}

fn t_image_adjust(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let v = |k: &str| -> Result<i16, String> { Ok(a.num_or(k, 0.0)?.clamp(-100.0, 100.0) as i16) };
    let filter = a.choice(
        "filter",
        &[("none", Filter::Nenhum), ("grayscale", Filter::PretoBranco), ("sepia", Filter::Sepia), ("invert", Filter::Inverter)],
        Filter::Nenhum,
    )?;
    let op = ImageOp::Adjust { brightness: v("brightness")?, contrast: v("contrast")?, saturation: v("saturation")?, filter };
    image_op("Ajustar cores", a, ctx, op)
}

fn t_image_strip(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    image_op("Remover metadados", a, ctx, ImageOp::StripMeta)
}

fn t_image_remove_bg(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let bg = match a.str("background").map(|s| s.trim().to_lowercase()) {
        None => Background::Transparente,
        Some(s) if s.is_empty() || s == "transparent" || s == "transparente" => Background::Transparente,
        Some(s) => {
            let (r, g, b) = parse_color(&s)?;
            Background::Cor(r, g, b)
        }
    };
    use crate::bgremove::{Detect, Interior};
    let refine = crate::bgremove::Refine {
        detect: a.choice("detect", &[("auto", Detect::Auto), ("ai", Detect::Ia), ("color", Detect::Cor)], Detect::Auto)?,
        interior: a.choice("interior", &[("auto", Interior::Auto), ("keep", Interior::Manter), ("remove", Interior::Tirar)], Interior::Auto)?,
        hard: a.choice("edge", &[("hard", true), ("soft", false)], true)?,
        precision: a.num_or("precision", 50.0)?.clamp(0.0, 100.0) as f32,
        grow: a.num_or("grow", 0.0)?.clamp(-30.0, 30.0) as i32,
        feather: a.num_or("feather", 0.0)?.clamp(0.0, 30.0) as f32,
        antialias: a.bool_or("antialias", true)?,
        detailed: a.choice("quality", &[("fast", false), ("detailed", true)], false)?,
    };
    image_op("Remover fundo", a, ctx, ImageOp::RemoveBg { bg, refine })
}

fn t_image_upscale(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let scale = a.num_or("scale", 2.0)? as u32;
    if scale != 2 && scale != 4 {
        return Err("\"scale\" deve ser 2 ou 4.".into());
    }
    let files = images(a)?;
    let out = a.out_dir()?;
    batch("Ampliar com IA", &files, ctx, |f, progress| {
        crate::upscale::with_progress(progress, ctx.cancelled, || imaging::process_and_save(f, &ImageOp::Upscale { scale }, out.as_deref()))
    })
}

fn t_images_to_pdf(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = images(a)?;
    let page = a.choice(
        "page_size",
        &[("image", PageSize::Imagem), ("a4_portrait", PageSize::A4Retrato), ("a4_landscape", PageSize::A4Paisagem)],
        PageSize::Imagem,
    )?;
    let dst = output_file(a, &files[0], "imagens", "pdf")?;
    let n = imaging::images_to_pdf(&files, &dst, page, ctx.progress, ctx.cancelled)?;
    single("Imagens para PDF", &format!("{} imagens", files.len()), Ok((format!("{n} páginas • {}", tools::human_size(tools::file_size(&dst))), dst)))
}

/// Arquivo de saída único: "output" (caminho completo) ou "name" na pasta de saída (ou na do primeiro arquivo).
fn output_file(a: &Args, first: &Path, default_name: &str, ext: &str) -> Result<PathBuf, String> {
    if let Some(o) = a.str("output").filter(|s| !s.trim().is_empty()) {
        let p = PathBuf::from(o);
        let p = if tools::ext_lower(&p) == ext { p } else { p.with_extension(ext) };
        if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        return Ok(tools::unique_path(p));
    }
    let folder = a.out_dir()?.or_else(|| first.parent().map(Path::to_path_buf)).unwrap_or_default();
    let name: String = a.str_or("name", default_name).chars().filter(|c| !"\\/:*?\"<>|".contains(*c)).collect();
    let name = if name.trim().is_empty() { default_name.to_string() } else { name };
    Ok(tools::unique_path(folder.join(format!("{name}.{ext}"))))
}

fn t_image_ocr(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = images(a)?;
    let lang = a.str_or("language", "");
    let mut out = Vec::new();
    for (i, f) in files.iter().enumerate() {
        if (ctx.cancelled)() {
            return Err("Cancelado.".into());
        }
        let r = ocr::recognize(f, &lang);
        out.push(match r {
            Ok(text) => json!({ "input": f.display().to_string(), "text": text }),
            Err(e) => json!({ "input": f.display().to_string(), "error": e }),
        });
        (ctx.progress)((i + 1) as f32 / files.len() as f32);
    }
    Ok(json!({ "results": out }))
}

fn t_qr(a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let text = a.str("text").filter(|t| !t.is_empty()).ok_or("informe \"text\".")?;
    let size = a.num_or("size", 800.0)?.clamp(64.0, 4000.0) as u32;
    let (r, g, b) = parse_color(&a.str_or("color", "#000000"))?;
    let correction = a.choice("error_correction", &[("low", qr::Correction::Baixa), ("medium", qr::Correction::Media), ("high", qr::Correction::Alta)], qr::Correction::Media)?;
    let img = qr::render(&text, size, [r, g, b], correction)?;
    let dst = match a.str("output").filter(|s| !s.trim().is_empty()) {
        Some(o) => tools::unique_path(PathBuf::from(o).with_extension("png")),
        None => {
            let dir = a.out_dir()?.unwrap_or_else(|| dirs_downloads().unwrap_or_else(std::env::temp_dir));
            tools::unique_path(dir.join("qrcode.png"))
        }
    };
    img.save(&dst).map_err(|e| format!("não foi possível salvar: {e}"))?;
    single("QR Code", &text, Ok((format!("{size}×{size} px", size = img.width()), dst)))
}

/// Gravador de áudio por tempo (o mesmo da tela "Gravador de áudio").
fn t_audio_record(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let seconds = a.num("seconds")?.ok_or("informe \"seconds\" (duração da gravação).")?;
    if !(1.0..=4.0 * 3600.0).contains(&seconds) {
        return Err("\"seconds\" deve ficar entre 1 e 14400.".into());
    }
    let devices = crate::recorder::devices();
    let device = match a.str("microphone").filter(|s| !s.trim().is_empty()) {
        Some(d) => devices.iter().find(|x| x.eq_ignore_ascii_case(d.trim()) || x.to_lowercase().contains(&d.trim().to_lowercase())).cloned()
            .ok_or_else(|| format!("microfone não encontrado: {d} (veja list_devices)."))?,
        None => devices.first().cloned().ok_or("nenhum microfone encontrado.")?,
    };
    let fmt = a.choice("format", &[("mp3", media::AFmt::Mp3), ("wav", media::AFmt::Wav), ("m4a", media::AFmt::M4a)], media::AFmt::Mp3)?;
    let ext = match fmt {
        media::AFmt::Wav => "wav",
        media::AFmt::M4a => "m4a",
        _ => "mp3",
    };
    let dst = match a.str("output").filter(|s| !s.trim().is_empty()) {
        Some(p) => tools::unique_path(PathBuf::from(p).with_extension(ext)),
        None => {
            let dir = a.out_dir()?.or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Music"))).unwrap_or_else(std::env::temp_dir);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            tools::unique_path(dir.join(format!("gravacao_{}.{ext}", tools::now_string().replace([':', ' ', '/'], "-"))))
        }
    };
    let mut rec = crate::recorder::Recording::start(&device, fmt, &dst, || {})?;
    let t = std::time::Instant::now();
    while t.elapsed().as_secs_f64() < seconds {
        if (ctx.cancelled)() {
            break;
        }
        if !rec.check()? {
            break;
        }
        (ctx.progress)((t.elapsed().as_secs_f64() / seconds) as f32);
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let silent = rec.silent();
    let out = rec.stop()?;
    let info = format!("{} • {}", crate::video::fmt_time(t.elapsed().as_secs_f64()), device);
    let info = if silent { format!("{info} • nenhum som chegou do microfone") } else { info };
    single("Gravador de áudio", &device, Ok((info, out)))
}

/// Renomear em lote com as regras da tela. Com pasta de saída, copia com o nome novo (o original fica); sem ela,
/// renomeia no lugar.
fn t_files_rename(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = a.files()?;
    let r = crate::rename::Rules {
        base: a.str_or("base", ""),
        find: a.str_or("find", ""),
        replace: a.str_or("replace", ""),
        prefix: a.str_or("prefix", ""),
        suffix: a.str_or("suffix", ""),
        numbering: a.bool_or("numbering", false)?,
        start: a.num_or("start", 1.0)?.max(0.0) as u32,
        digits: a.num_or("digits", 3.0)?.clamp(1.0, 9.0) as usize,
        sep: a.str_or("separator", "_"),
        case: a.choice("case", &[("keep", crate::rename::Case::Manter), ("lower", crate::rename::Case::Minusculas), ("upper", crate::rename::Case::Maiusculas)], crate::rename::Case::Manter)?,
    };
    let names: Vec<String> = files.iter().enumerate().map(|(i, f)| crate::rename::new_name(f, i, &r)).collect();
    match a.out_dir()? {
        Some(dir) => {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let mut i = 0;
            batch("Renomear em lote", &files, ctx, |f, _| {
                let dst = tools::unique_path(dir.join(&names[i]));
                i += 1;
                std::fs::copy(f, &dst).map_err(|e| format!("não foi possível copiar: {e}"))?;
                Ok((tools::file_name(&dst), dst))
            })
        }
        None => {
            if let Some((k, why)) = crate::rename::problems(&files, &names).iter().enumerate().find_map(|(k, p)| p.map(|w| (k, w))) {
                return Err(format!("{}: {why}", names[k]));
            }
            let done = crate::rename::apply(&files, &names)?;
            Ok(json!({ "ok": done.len(), "failed": 0, "results": done.iter().map(|(from, to)| json!({ "input": from.display().to_string(), "output": to.display().to_string() })).collect::<Vec<_>>() }))
        }
    }
}

fn t_document_scan(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    use crate::docscan::{Mode, Opts, Out};
    let files = a.files()?;
    let o = Opts {
        mode: a.choice("mode", &[("document", Mode::Documento), ("gray", Mode::Cinza), ("color", Mode::Cor)], Mode::Documento)?,
        crop: a.bool_or("crop", true)?,
    };
    let out = a.choice("format", &[("jpg", Out::Jpg), ("png", Out::Png), ("pdf", Out::Pdf)], Out::Jpg)?;
    if out == Out::Pdf {
        // todas as fotos num PDF só, na ordem
        let dir = a.out_dir()?.or_else(|| files[0].parent().map(Path::to_path_buf)).unwrap_or_default();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let name = a.str("name").filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "documento_escaneado".into());
        let dst = tools::unique_path(dir.join(format!("{}.pdf", name.trim())));
        let n = crate::docscan::to_pdf(&files, &dst, &o, ctx.progress, ctx.cancelled)?;
        return single("Escanear documento", &tools::file_name(&files[0]), Ok((format!("{n} página(s)"), dst)));
    }
    let out_dir = a.out_dir()?;
    batch("Escanear documento", &files, ctx, |f, _| crate::docscan::process(f, out_dir.as_deref(), &o, out))
}

fn dirs_downloads() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Downloads")).filter(|p| p.is_dir())
}

fn t_video_convert(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let fmt = a.choice("format", VFMTS, VFmt::Mp4)?;
    let q = a.choice("quality", QUALITIES, VQuality::Media)?;
    let out = a.out_dir()?;
    batch("Converter vídeo", &files, ctx, |f, p| video::convert(f, out.as_deref(), fmt, q, p, ctx.cancelled))
}

fn t_video_compress(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let mode = match a.num("target_mb")? {
        Some(mb) if mb > 0.0 => CompressMode::TargetMb(mb),
        _ => CompressMode::Level(a.choice("level", VLEVELS, VLevel::Media)?),
    };
    let opts = CompressOpts {
        mode,
        res: a.choice("resolution", &[("original", Res::Original), ("1080p", Res::P1080), ("720p", Res::P720), ("480p", Res::P480)], Res::Original)?,
        codec: a.choice("codec", &[("h264", Codec::H264), ("h265", Codec::H265)], Codec::H264)?,
        audio_kbps: a.num_or("audio_kbps", 128.0)?.clamp(32.0, 320.0) as u32,
    };
    let out = a.out_dir()?;
    batch("Comprimir vídeo", &files, ctx, |f, p| video::compress(f, out.as_deref(), opts, p, ctx.cancelled))
}

fn t_cut_silence(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let db = a.num_or("threshold_db", -35.0)?.clamp(-70.0, -10.0);
    let min = a.num_or("min_pause", 0.6)?.clamp(0.1, 10.0);
    let pad = a.num_or("padding", 0.15)?.clamp(0.0, 1.0);
    let out = a.out_dir()?;
    batch("Cortar silêncios", &files, ctx, |f, p| media::cut_silence(f, out.as_deref(), db, min, pad, p, ctx.cancelled))
}

fn t_image_icons(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = images(a)?;
    let o = crate::icons::Opts { web: a.choice("kind", &[("ico", false), ("web", true)], false)?, crop: a.choice("shape", &[("fit", false), ("crop", true)], false)? };
    let out = a.out_dir()?;
    batch("Ícones e favicon", &files, ctx, |f, p| {
        p(0.3);
        crate::icons::make(f, out.as_deref(), o)
    })
}

fn t_auto_vertical(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    use crate::reframe::{Aspect, Opts};
    let files = media_files(a)?;
    let o = Opts {
        aspect: a.choice("aspect", &[("9:16", Aspect::Vertical), ("4:5", Aspect::Portrait), ("1:1", Aspect::Square)], Aspect::Vertical)?,
        follow: a.choice("follow", &[("smooth", 0.12), ("normal", 0.25), ("fast", 0.45)], 0.25)?,
    };
    let out = a.out_dir()?;
    batch("Vertical automático", &files, ctx, |f, p| crate::reframe::reframe(f, out.as_deref(), o, p, ctx.cancelled))
}

fn t_highlights(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    use crate::highlights::{Brain, Opts};
    use crate::transcribe::WModel;
    let files = media_files(a)?;
    let o = Opts {
        count: a.num_or("count", 5.0)?.clamp(1.0, 30.0) as usize,
        min_len: a.num_or("min_seconds", 20.0)?.clamp(5.0, 600.0),
        max_len: a.num_or("max_seconds", 60.0)?.clamp(5.0, 900.0),
        brain: a.choice("ai", &[("local", Brain::Local), ("api", Brain::Api)], Brain::Local)?,
        cut: a.bool_or("cut", false)?,
        model: a.choice("model", &[("fast", WModel::Rapido), ("balanced", WModel::Equilibrado), ("precise", WModel::Preciso)], WModel::Equilibrado)?,
    };
    if o.min_len > o.max_len {
        return Err("\"min_seconds\" precisa ser menor que \"max_seconds\".".into());
    }
    let out = a.out_dir()?;
    batch("Melhores momentos", &files, ctx, |f, p| crate::highlights::find(f, out.as_deref(), o, p, ctx.cancelled))
}

fn t_restore(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = images(a)?;
    let o = crate::restore::RestoreOpts {
        strength: a.choice("strength", &[("light", 0.6), ("normal", 0.85), ("strong", 1.0)], 0.85)?,
        upscale: a.bool_or("upscale", true)?,
    };
    let out = a.out_dir()?;
    batch("Restaurar foto", &files, ctx, |f, p| crate::restore::restore_file(f, out.as_deref(), o, p, ctx.cancelled))
}

fn t_colorize(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = images(a)?;
    let out = a.out_dir()?;
    batch("Colorir foto", &files, ctx, |f, p| crate::restore::colorize_file(f, out.as_deref(), p, ctx.cancelled))
}

fn t_trim(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let start = time_arg(a, "start")?.unwrap_or(0.0);
    let end = time_arg(a, "end")?;
    let mut cuts = media::parse_cuts(a.str("keep").as_deref().unwrap_or(""), true)?;
    if cuts.is_empty() {
        cuts.push(media::Cut { keep: true, start, end });
    }
    cuts.extend(media::parse_cuts(a.str("remove").as_deref().unwrap_or(""), false)?);
    let together = a.choice("output", &[("together", true), ("separate", false)], true)?;
    use media::CutMode;
    let default = if a.bool_or("precise", true)? { CutMode::Preciso } else { CutMode::Rapido };
    let mode = a.choice("cut_mode", &[("fast", CutMode::Rapido), ("precise", CutMode::Preciso), ("smart", CutMode::Inteligente)], default)?;
    let out = a.out_dir()?;
    // arquivo de cortes: um para todos, ou "auto" para o <nome do vídeo>.cortes.json de cada um; quem não tem usa os
    // demais argumentos
    let preset = a.str("cuts_file").map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let shared = preset.as_deref().filter(|s| *s != "auto").map(|s| crate::cut_preset::read(Path::new(s))).transpose()?;
    let auto = preset.as_deref() == Some("auto");
    batch("Cortar", &files, ctx, |f, p| {
        let own = if auto { crate::cut_preset::beside(f).map(|c| crate::cut_preset::read(&c)).transpose()? } else { shared.clone() };
        match own {
            Some(c) => media::cut(f, out.as_deref(), &c.cuts, c.together, c.mode.unwrap_or(mode), p, ctx.cancelled),
            None => media::cut(f, out.as_deref(), &cuts, together, mode, p, ctx.cancelled),
        }
    })
}

fn t_video_adjust(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let v = |k: &str| -> Result<i16, String> { Ok(a.num_or(k, 0.0)?.clamp(-100.0, 100.0) as i16) };
    let adjust = media_extra::VideoAdjust {
        brightness: v("brightness")?,
        contrast: v("contrast")?,
        saturation: v("saturation")?,
        filter: a.choice("filter", &[("none", Filter::Nenhum), ("grayscale", Filter::PretoBranco), ("sepia", Filter::Sepia), ("invert", Filter::Inverter)], Filter::Nenhum)?,
        blur: a.num_or("blur", 0.0)?.clamp(0.0, 100.0) as u8,
    };
    let out = a.out_dir()?;
    batch("Cor e desfoque", &files, ctx, |f, p| media_extra::adjust_video(f, out.as_deref(), adjust, p, ctx.cancelled))
}

fn t_video_merge(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    if files.len() < 2 {
        return Err("informe pelo menos 2 vídeos, na ordem.".into());
    }
    let precise = a.bool_or("precise", true)?;
    let out = a.out_dir()?;
    single("Juntar vídeos", &format!("{} vídeos", files.len()), media::merge(&files, out.as_deref(), precise, ctx.progress, ctx.cancelled))
}

fn t_audio_merge(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    if files.len() < 2 {
        return Err("informe pelo menos 2 áudios, na ordem.".into());
    }
    let fmt = a.choice("format", AFMTS, AFmt::Mp3)?;
    let out = a.out_dir()?;
    single("Juntar áudios", &format!("{} áudios", files.len()), media_extra::merge_audio(&files, out.as_deref(), fmt, ctx.progress, ctx.cancelled))
}

fn t_speed(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let factor = a.num_or("factor", 2.0)?;
    if !(0.25..=4.0).contains(&factor) {
        return Err("\"factor\" deve ficar entre 0.25 e 4.".into());
    }
    let keep = a.bool_or("keep_audio", true)?;
    let out = a.out_dir()?;
    batch("Velocidade", &files, ctx, |f, p| media::speed(f, out.as_deref(), factor, keep, p, ctx.cancelled))
}

fn t_remove_audio(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let out = a.out_dir()?;
    batch("Remover áudio", &files, ctx, |f, p| media::remove_audio(f, out.as_deref(), p, ctx.cancelled))
}

fn t_frames(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let every = a.num_or("every_seconds", 1.0)?.max(0.04);
    let png = a.choice("format", &[("png", true), ("jpg", false)], false)?;
    let out = a.out_dir()?;
    batch("Extrair frames", &files, ctx, |f, p| media::extract_frames(f, out.as_deref(), every, png, p, ctx.cancelled))
}

fn t_gif(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let start = time_arg(a, "start")?.unwrap_or(0.0);
    let length = a.num_or("duration", 5.0)?.clamp(0.5, 60.0);
    let width = a.num_or("width", 480.0)?.clamp(64.0, 1920.0) as u32;
    let fps = a.num_or("fps", 12.0)?.clamp(1.0, 50.0) as u32;
    let out = a.out_dir()?;
    batch("Vídeo para GIF", &files, ctx, |f, p| media_extra::video_gif(f, out.as_deref(), start, length, width, fps, p, ctx.cancelled))
}

fn t_video_transform(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let rotate = (a.num_or("rotate", 0.0)? as i64).rem_euclid(360) as u16;
    if rotate % 90 != 0 {
        return Err("\"rotate\" deve ser 0, 90, 180 ou 270.".into());
    }
    let flip = a.bool_or("flip_horizontal", false)?;
    let aspect = a.choice("aspect", VASPECTS, VAspect::Original)?;
    let out = a.out_dir()?;
    batch("Girar e recortar vídeo", &files, ctx, |f, p| media_extra::video_transform(f, out.as_deref(), rotate, flip, aspect, p, ctx.cancelled))
}

fn t_burn_subs(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let given = a.str("subtitle").map(PathBuf::from);
    let size = a.choice("size", &[("small", SubSize::Pequena), ("medium", SubSize::Media), ("large", SubSize::Grande)], SubSize::Media)?;
    let top = a.choice("position", &[("bottom", false), ("top", true)], false)?;
    let out = a.out_dir()?;
    batch("Legendas no vídeo", &files, ctx, |f, p| {
        let sub = given.clone().or_else(|| media_extra::find_subtitle(f)).ok_or("nenhuma legenda informada nem encontrada ao lado do vídeo.")?;
        media_extra::burn_subtitles(f, out.as_deref(), &sub, size, top, p, ctx.cancelled)
    })
}

fn t_add_music(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let music = a.file("music")?;
    let replace = a.bool_or("replace_audio", false)?;
    let volume = a.num_or("volume", 30.0)?.clamp(0.0, 200.0) as u32;
    let looped = a.bool_or("loop", true)?;
    let out = a.out_dir()?;
    batch("Música de fundo", &files, ctx, |f, p| media_extra::add_music(f, out.as_deref(), &music, replace, volume, looped, p, ctx.cancelled))
}

fn t_audio_convert(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let fmt = a.choice("format", AFMTS, AFmt::Mp3)?;
    let q = a.choice("quality", QUALITIES, VQuality::Alta)?;
    let out = a.out_dir()?;
    batch("Converter áudio", &files, ctx, |f, p| media::audio_convert(f, out.as_deref(), fmt, q, p, ctx.cancelled))
}

fn t_normalize(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let lufs = a.num_or("lufs", -14.0)?.clamp(-30.0, -5.0) as i32;
    let out = a.out_dir()?;
    batch("Normalizar volume", &files, ctx, |f, p| media::normalize(f, out.as_deref(), lufs, p, ctx.cancelled))
}

fn t_denoise(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let level = a.choice("strength", &[("light", media::Denoise::Leve), ("medium", media::Denoise::Media), ("strong", media::Denoise::Forte)], media::Denoise::Media)?;
    let out = a.out_dir()?;
    batch("Remover ruído", &files, ctx, |f, p| media::denoise(f, out.as_deref(), level, p, ctx.cancelled))
}

fn t_watermark(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    use crate::watermark::{Mark, Opts, Pos};
    let files: Vec<PathBuf> = a.files()?.into_iter().filter(|f| crate::watermark::accepts(f)).collect();
    if files.is_empty() {
        return Err("nenhuma imagem, vídeo ou PDF entre os arquivos.".into());
    }
    let mark = match (a.str("logo").filter(|l| !l.trim().is_empty()), a.str("text").filter(|t| !t.trim().is_empty())) {
        (Some(l), _) => Mark::Logo { path: PathBuf::from(l) },
        (None, Some(t)) => Mark::Text { text: t, color: color_arg(a, "color")?.unwrap_or([255, 255, 255]) },
        (None, None) => return Err("informe \"text\" ou \"logo\".".into()),
    };
    let is_logo = matches!(mark, Mark::Logo { .. });
    let pos = a.choice(
        "position",
        &[("top_left", Pos::TopLeft), ("top", Pos::Top), ("top_right", Pos::TopRight), ("left", Pos::Left), ("center", Pos::Center), ("right", Pos::Right),
            ("bottom_left", Pos::BottomLeft), ("bottom", Pos::Bottom), ("bottom_right", Pos::BottomRight), ("diagonal", Pos::Diagonal)],
        Pos::BottomRight,
    )?;
    let o = Opts {
        mark,
        pos,
        opacity: a.num_or("opacity", 70.0)?.clamp(0.0, 100.0) as u8,
        size: a.num_or("size", if is_logo { 18.0 } else { 5.0 })?.clamp(0.5, 90.0) as f32,
        margin: a.num_or("margin", 3.0)?.clamp(0.0, 30.0) as f32,
    };
    let out = a.out_dir()?;
    batch("Marca d'água", &files, ctx, |f, p| crate::watermark::apply(f, out.as_deref(), &o, p, ctx.cancelled))
}

fn t_subtitle_translate(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = a.files()?;
    if files.is_empty() {
        return Err("informe os arquivos (.srt, .vtt, vídeos ou áudios).".into());
    }
    let to = a.str("to").map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty() && t != "none");
    if let Some(t) = &to {
        crate::translate::lang(t).ok_or_else(|| format!("\"to\": idioma desconhecido ({t}); use {}.", crate::translate::LANGS.iter().map(|l| l.0).collect::<Vec<_>>().join(", ")))?;
    }
    let voice = if a.bool_or("dub", false)? {
        let v = match a.str("voice") {
            Some(id) => crate::tts::any_voice(&id).ok_or_else(|| format!("voz desconhecida: {id}"))?,
            None => {
                let code = to.clone().ok_or("para dublar sem traduzir, informe \"voice\".")?;
                crate::translate::voice_for(&code).ok_or_else(|| format!("não há voz para dublar em {code}; vozes: pt, en, es, fr, de, it, hi."))?
            }
        };
        Some(v)
    } else {
        None
    };
    if to.is_none() && voice.is_none() {
        return Err("informe \"to\" (traduzir) e/ou \"dub\": true (dublar).".into());
    }
    let o = crate::translate::Opts { to, voice, video: a.str("video").map(PathBuf::from), original: (a.num_or("original_volume", 20.0)? / 100.0).clamp(0.0, 1.0) as f32 };
    let out = a.out_dir()?;
    batch("Traduzir legendas e dublar", &files, ctx, |f, p| crate::translate::run(f, out.as_deref(), &o, p, ctx.cancelled))
}

fn t_pdf_tables(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = pdfs(a)?;
    let fmt = a.choice("format", &[("xlsx", crate::pdf_tables::Out::Xlsx), ("csv", crate::pdf_tables::Out::Csv)], crate::pdf_tables::Out::Xlsx)?;
    let only = a.bool_or("only_tables", true)?;
    let lang = a.str_or("language", "");
    let out = a.out_dir()?;
    batch("Tabelas do PDF para Excel", &files, ctx, |f, p| crate::pdf_tables::export(f, out.as_deref(), fmt, only, &lang, p, ctx.cancelled))
}

fn t_hide_faces(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    use crate::faces::Style;
    let exts: Vec<&str> = imaging::IMAGE_EXTS.iter().chain(video::VIDEO_EXTS.iter()).copied().collect();
    let files = filter_ext(a.files()?, &exts)?;
    let style = a.choice("style", &[("blur", Style::Desfoque), ("pixelate", Style::Pixelado), ("black", Style::Tarja)], Style::Desfoque)?;
    let min = (a.num_or("sensitivity", 60.0)? / 100.0).clamp(0.2, 0.95) as f32;
    let out = a.out_dir()?;
    batch("Desfocar rostos", &files, ctx, |f, p| crate::faces::process(f, out.as_deref(), style, min, p, ctx.cancelled))
}

fn t_voice(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let lufs = a.choice("loudness", &[("podcast", -16), ("streaming", -14)], -16)?;
    let clean = a.bool_or("denoise", true)?;
    let out = a.out_dir()?;
    batch("Melhorar voz", &files, ctx, |f, p| media::enhance_voice(f, out.as_deref(), clean, lufs, p, ctx.cancelled))
}

fn t_audio_compress(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = media_files(a)?;
    let codec = a.choice("codec", &[("mp3", ACodec::Mp3), ("aac", ACodec::Aac), ("opus", ACodec::Opus)], ACodec::Mp3)?;
    let kbps = a.num_or("kbps", 96.0)?.clamp(16.0, 320.0) as u32;
    let mono = a.bool_or("mono", false)?;
    let out = a.out_dir()?;
    batch("Comprimir áudio", &files, ctx, |f, p| media::audio_compress(f, out.as_deref(), codec, kbps, mono, p, ctx.cancelled))
}

fn t_separate(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    use separate::Stems;
    let files = media_files(a)?;
    let stems = a.choice("stems", &[("both", Stems::Ambos), ("vocals", Stems::Voz), ("instrumental", Stems::Instrumental)], Stems::Ambos)?;
    let fmt = a.choice("format", &[("wav", "wav"), ("mp3", "mp3"), ("flac", "flac")], "wav")?;
    let out = a.out_dir()?;
    batch("Separar voz", &files, ctx, |f, p| separate::separate(f, out.as_deref(), stems, fmt, p, ctx.cancelled))
}

fn t_transcribe(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    use transcribe::{Outputs, WModel};
    let files = media_files(a)?;
    let model = a.choice("model", &[("fast", WModel::Rapido), ("balanced", WModel::Equilibrado), ("accurate", WModel::Preciso)], WModel::Rapido)?;
    let lang = a.str_or("language", "auto");
    let translate = a.bool_or("translate_to_english", false)?;
    let wanted = a.strings("formats");
    let outputs = if wanted.is_empty() {
        Outputs { txt: true, srt: true, vtt: false }
    } else {
        let has = |f: &str| wanted.iter().any(|w| w.eq_ignore_ascii_case(f));
        Outputs { txt: has("txt"), srt: has("srt"), vtt: has("vtt") }
    };
    let out = a.out_dir()?;
    let mut v = batch("Transcrever", &files, ctx, |f, p| transcribe::transcribe(f, out.as_deref(), model, &lang, translate, outputs, p, ctx.cancelled))?;
    // devolve também o texto, para o agente não precisar abrir o arquivo
    if let Some(items) = v["results"].as_array_mut() {
        for it in items {
            if let Some(o) = it["output"].as_str() {
                let txt = Path::new(o).with_extension("txt");
                let srt = Path::new(o).with_extension("srt");
                let text = std::fs::read_to_string(&txt).ok().or_else(|| std::fs::read_to_string(&srt).ok());
                if let Some(t) = text {
                    let t: String = t.chars().take(20_000).collect();
                    it["text"] = Value::String(t.trim().to_string());
                }
            }
        }
    }
    Ok(v)
}

fn t_pdf_merge(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = pdfs(a)?;
    let dst = output_file(a, &files[0], "documento_juntado", "pdf")?;
    let n = pdf::merge(&files, &dst, ctx.cancelled)?;
    single("Juntar PDFs", &format!("{} PDFs", files.len()), Ok((format!("{n} páginas • {}", tools::human_size(tools::file_size(&dst))), dst)))
}

fn t_pdf_split(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = pdfs(a)?;
    let ranges = a.str("pages").filter(|s| !s.trim().is_empty());
    let out = a.out_dir()?;
    batch("Dividir PDF", &files, ctx, |f, p| pdf::split(f, out.as_deref(), ranges.as_deref(), p, ctx.cancelled))
}

fn music_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Music")).filter(|p| p.is_dir())
}

fn t_tts(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let voice = match a.str("voice").filter(|s| !s.trim().is_empty()) {
        Some(v) => crate::tts::any_voice(v.trim()).ok_or_else(|| {
            let ids: Vec<&str> = crate::tts::all_voices().iter().map(|v| v.id()).collect();
            format!("voz desconhecida: {v}. Use uma de: {}.", ids.join(", "))
        })?,
        None => crate::tts::best_voice(&a.str_or("language", "pt")).unwrap_or(crate::tts::AnyVoice::Piper(crate::tts::default_voice("pt"))),
    };
    let speed = a.num_or("speed", 1.0)? as f32;
    let fmt = a.choice("format", &[("mp3", crate::tts::OutFmt::Mp3), ("wav", crate::tts::OutFmt::Wav)], crate::tts::OutFmt::Mp3)?;
    let ext = if fmt == crate::tts::OutFmt::Mp3 { "mp3" } else { "wav" };
    let out = a.out_dir()?;
    if let Some(text) = a.str("text").filter(|t| !t.trim().is_empty()) {
        let dir = out.or_else(music_dir).unwrap_or_else(std::env::temp_dir);
        let dst = match a.str("output").filter(|s| !s.trim().is_empty()) {
            Some(p) => tools::unique_path(PathBuf::from(p).with_extension(ext)),
            None => tools::unique_path(dir.join(format!("narracao_{}.{ext}", tools::now_string().replace([':', ' ', '/'], "-")))),
        };
        return single("Texto para voz", "texto", crate::tts::speak_any(&text, voice, speed, fmt, &dst, ctx.progress, ctx.cancelled));
    }
    let files = filter_ext(a.files().map_err(|_| "informe \"text\" ou arquivos de texto em \"files\".".to_string())?, &["txt", "md", "srt", "vtt"])?;
    batch("Texto para voz", &files, ctx, |f, p| {
        let text = crate::tts::text_from_file(f)?;
        let dst = tools::out_path(f, out.as_deref(), "_narracao", ext);
        crate::tts::speak_any(&text, voice, speed, fmt, &dst, p, ctx.cancelled)
    })
}

fn t_image_generate(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    use crate::imagegen::{Quality, Request, Shape};
    let mut prompt = a.str("prompt").filter(|s| !s.trim().is_empty()).ok_or("informe \"prompt\" (a descrição da imagem).")?;
    // o modelo entende inglês: com a IA configurada, traduz o pedido
    if a.bool_or("translate", false)? {
        let cfg = crate::ai_api::Settings::load().config()?;
        prompt = crate::ai_api::ask(&cfg, "Translate the user's image description to English for an image generator. Reply with only the translation.", &[crate::ai_api::Part::Text(prompt.clone())], 300)?;
    }
    let req = Request {
        prompt,
        negative: a.str_or("negative", ""),
        shape: a.choice("shape", &[("square", Shape::Quadrada), ("portrait", Shape::Retrato), ("landscape", Shape::Paisagem)], Shape::Quadrada)?,
        quality: a.choice("quality", &[("fast", Quality::Rapida), ("better", Quality::Melhor)], Quality::Rapida)?,
        count: a.num_or("count", 1.0)?.clamp(1.0, 8.0) as u32,
        seed: a.num("seed")?.map(|s| s as i64),
        engine: a.choice("model", &[("auto", crate::imagegen::Engine::best_installed()), ("fast", crate::imagegen::Engine::Rapido), ("sdxl", crate::imagegen::Engine::Xl), ("z_image", crate::imagegen::Engine::ZImage)], crate::imagegen::Engine::best_installed())?,
    };
    let dir = a.out_dir()?.unwrap_or_else(crate::imagegen::default_dir);
    let files = crate::imagegen::generate(&req, &dir, ctx.progress, ctx.cancelled)?;
    for f in &files {
        history::record("Gerar imagem", &req.prompt.chars().take(60).collect::<String>(), f, &{ let (w, h) = req.shape.size_for(req.engine, req.quality); format!("{w}×{h}") });
    }
    Ok(json!({ "prompt": req.prompt, "results": files.iter().map(|f| json!({ "output": f.display().to_string() })).collect::<Vec<_>>() }))
}

fn t_image_edit(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    use crate::imagegen::{EditMode, EditRequest, Engine, Quality};
    let files = images(a)?;
    let mut prompt = a.str("prompt").filter(|s| !s.trim().is_empty()).ok_or("informe \"prompt\" (o que mudar).")?;
    if a.bool_or("translate", false)? {
        let cfg = crate::ai_api::Settings::load().config()?;
        prompt = crate::ai_api::ask(&cfg, "Translate the user's image editing request to English for an image model. Reply with only the translation.", &[crate::ai_api::Part::Text(prompt.clone())], 300)?;
    }
    let mode_name = a.str_or("how", "instruction");
    let mode = match mode_name.as_str() {
        "instruction" => EditMode::Instruction,
        "vary" => EditMode::Vary(a.num_or("strength", 0.7)?.clamp(0.1, 0.95) as f32),
        "paint" => {
            let m = a.str("mask").filter(|s| !s.trim().is_empty()).ok_or("\"how\": \"paint\" precisa de \"mask\" (imagem: branco = área a repintar).")?;
            EditMode::Paint(image::open(&m).map_err(|e| format!("não foi possível abrir a máscara: {e}"))?.to_luma8())
        }
        other => return Err(format!("\"how\" inválido: {other} (instruction, paint ou vary).")),
    };
    let req = EditRequest {
        prompt,
        mode,
        engine: a.choice("model", &[("auto", Engine::best_installed()), ("fast", Engine::Rapido), ("sdxl", Engine::Xl), ("z_image", Engine::ZImage)], Engine::best_installed())?,
        quality: a.choice("quality", &[("fast", Quality::Rapida), ("better", Quality::Melhor)], Quality::Rapida)?,
        count: a.num_or("count", 1.0)?.clamp(1.0, 4.0) as u32,
        seed: a.num("seed")?.map(|s| s as i64),
    };
    let dir = a.out_dir()?;
    batch("Editar imagem", &files, ctx, |f, p| {
        let d = dir.clone().or_else(|| f.parent().map(Path::to_path_buf)).unwrap_or_else(crate::imagegen::default_dir);
        let out = crate::imagegen::edit(f, &req, &d, p, ctx.cancelled)?;
        let first = out.first().cloned().ok_or("nenhuma imagem foi salva.")?;
        Ok((format!("{} versão(ões)", out.len()), first))
    })
}

fn t_image_erase(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = images(a)?;
    let mask_file = a.str("mask").filter(|s| !s.trim().is_empty());
    let rects: Vec<(i64, i64, i64, i64)> = match a.get("regions") {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|r| match r {
                Value::Array(v) if v.len() == 4 => Some((v[0].as_i64()?, v[1].as_i64()?, v[2].as_i64()?, v[3].as_i64()?)),
                Value::Object(m) => Some((m.get("x")?.as_i64()?, m.get("y")?.as_i64()?, m.get("width")?.as_i64()?, m.get("height")?.as_i64()?)),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    if mask_file.is_none() && rects.is_empty() {
        return Err("informe \"regions\" ([[x, y, largura, altura], …]) ou \"mask\" (imagem: branco = apagar).".into());
    }
    let out = a.out_dir()?;
    batch("Apagar objeto", &files, ctx, |f, p| {
        let (w, h) = image::image_dimensions(f).map_err(|e| e.to_string())?;
        let mask = match &mask_file {
            Some(m) => image::open(m).map_err(|e| format!("máscara: {e}"))?.to_luma8(),
            None => crate::inpaint::mask_from_rects(w, h, &rects),
        };
        crate::inpaint::erase_file(f, out.as_deref(), &mask, p, ctx.cancelled)
    })
}

/// Cor "#RRGGBB" ou um nome simples.
fn color_arg(a: &Args, k: &str) -> Result<Option<[u8; 3]>, String> {
    use crate::captions::{BLUE, GREEN, RED, WHITE, YELLOW};
    let Some(v) = a.str(k).map(|v| v.trim().to_lowercase()) else { return Ok(None) };
    let named = [("yellow", YELLOW), ("green", GREEN), ("red", RED), ("blue", BLUE), ("white", WHITE), ("black", [0, 0, 0])];
    if let Some((_, c)) = named.iter().find(|(n, _)| *n == v) {
        return Ok(Some(*c));
    }
    let hex = v.trim_start_matches('#');
    if hex.len() == 6 {
        if let Ok(n) = u32::from_str_radix(hex, 16) {
            return Ok(Some([(n >> 16) as u8, (n >> 8) as u8, n as u8]));
        }
    }
    Err(format!("\"{k}\": use uma cor como \"#FFD700\" ou yellow, green, red, blue, white, black (recebido: {v})."))
}

// i18n: fora
pub const CAPTION_PRESETS: &[&str] = &["reels", "box", "word", "reveal", "classic", "band"];
// i18n: dentro

/// Estilo das legendas a partir dos argumentos: começa da predefinição e aplica cada ajuste dado.
pub fn caption_style(a: &Args) -> Result<crate::captions::Style, String> {
    use crate::captions::Effect;
    let presets = crate::captions::presets();
    // "style" é o nome antigo (highlight/box/word)
    let legacy = a.str("style").map(|s| if s == "highlight" { "reels".to_string() } else { s });
    let name = a.str("preset").or(legacy).unwrap_or_else(|| "reels".into());
    let i = CAPTION_PRESETS
        .iter()
        .position(|p| *p == name)
        .ok_or_else(|| format!("\"preset\": use {} (recebido: {name}).", CAPTION_PRESETS.join(", ")))?;
    let mut st = presets[i].1.clone();
    st.animated = a.bool_or("animated", st.animated)?;
    st.effect = a.choice("effect", &[("color", Effect::Cor), ("box", Effect::Caixa), ("reveal", Effect::Revelar)], st.effect)?;
    st.pop = a.bool_or("pop", st.pop)?;
    if let Some(f) = a.str("font").filter(|f| !f.trim().is_empty()) {
        st.font = f.trim().to_string();
    }
    st.size = a.num_or("font_size", st.size as f64)?.clamp(1.5, 20.0) as f32;
    st.bold = a.bool_or("bold", st.bold)?;
    st.italic = a.bool_or("italic", st.italic)?;
    st.uppercase = a.bool_or("uppercase", st.uppercase)?;
    st.words_per_line = a.num_or("words_per_line", st.words_per_line as f64)?.clamp(1.0, 12.0) as usize;
    if let Some(c) = color_arg(a, "text_color")? {
        st.text = c;
    }
    // "color" é o nome antigo da cor do destaque
    if let Some(c) = color_arg(a, "highlight_color")?.or(color_arg(a, "color")?) {
        st.highlight = c;
    }
    if let Some(c) = color_arg(a, "outline_color")? {
        st.outline_color = c;
    }
    st.outline = a.num_or("outline", st.outline as f64)?.clamp(0.0, 40.0) as f32;
    st.shadow = a.num_or("shadow", st.shadow as f64)?.clamp(0.0, 40.0) as f32;
    match a.str("background_color").map(|v| v.trim().to_lowercase()) {
        Some(v) if v == "none" || v.is_empty() => st.background = false,
        Some(_) => {
            st.background = true;
            st.back_color = color_arg(a, "background_color")?.unwrap_or(st.back_color);
        }
        None => {}
    }
    st.back_opacity = a.num_or("background_opacity", st.back_opacity as f64)?.clamp(0.0, 100.0) as u8;
    st.y = a.choice("position", &[("bottom", 80.0), ("middle", 50.0), ("top", 14.0)], st.y)?;
    st.x = a.num_or("x", st.x as f64)?.clamp(0.0, 100.0) as f32;
    st.y = a.num_or("y", st.y as f64)?.clamp(0.0, 100.0) as f32;
    Ok(st)
}

fn t_captions(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    use crate::captions::Source;
    use transcribe::WModel;
    let all = a.files()?;
    // legendas que vieram junto (.srt/.vtt com o mesmo nome do vídeo) ou em "subtitle_file": usa o texto delas
    let mut subs: Vec<PathBuf> = all.iter().filter(|f| matches!(tools::ext_lower(f).as_str(), "srt" | "vtt")).cloned().collect();
    subs.extend(a.str("subtitle_file").map(PathBuf::from));
    let files = filter_ext(all, video::VIDEO_EXTS)?;
    let model = a.choice("model", &[("fast", WModel::Rapido), ("balanced", WModel::Equilibrado), ("accurate", WModel::Preciso)], WModel::Rapido)?;
    let lang = a.str_or("language", "auto");
    let style = caption_style(a)?;
    let keep = a.bool_or("keep_ass", false)?;
    let out = a.out_dir()?;
    let single = files.len() == 1 && subs.len() == 1;
    let stem = |f: &Path| f.file_stem().map(|s| s.to_string_lossy().to_lowercase());
    batch("Legendas", &files, ctx, |f, p| {
        let source = match subs.iter().find(|s| single || stem(s) == stem(f)) {
            Some(s) => {
                let text = std::fs::read_to_string(s).map_err(|e| format!("não foi possível ler a legenda: {e}"))?;
                Source::Cues(crate::captions::parse_subtitle(&text))
            }
            None => Source::Transcribe { model, lang: lang.clone() },
        };
        crate::captions::burn(f, out.as_deref(), source, &style, keep, p, ctx.cancelled)
    })
}

fn t_classify(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = a.files()?;
    if files.is_empty() {
        return Err("informe os arquivos.".into());
    }
    let options_text = match a.get("options") {
        Some(Value::Array(v)) => v.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"),
        _ => a.str_or("options", ""),
    };
    let options = crate::classify::parse_options(&options_text);
    if options.len() < 2 {
        return Err("informe pelo menos duas opções em \"options\".".into());
    }
    let min = (a.num_or("min_confidence", 50.0)? / 100.0).clamp(0.0, 1.0) as f32;
    let sort = a.bool_or("sort_into_folders", false)?;
    let out = a.out_dir()?;
    use crate::classify::Look;
    let look = a.choice("look_at", &[("auto", Look::Auto), ("image", Look::Image), ("sound", Look::Sound), ("text", Look::Text)], Look::Auto)?;
    let mut classifier = crate::classify::Classifier::new(options.clone(), look);
    let n = files.len();
    let mut results = Vec::new();
    let mut counts: Map<String, Value> = Map::new();
    for (i, f) in files.iter().enumerate() {
        if (ctx.cancelled)() {
            return Err("Cancelado.".into());
        }
        let progress = |p: f32| (ctx.progress)((i as f32 + p * 0.5) / n as f32);
        let r = classifier.classify(Some(f), None, &progress, ctx.cancelled).unwrap_or_else(|| Err("este arquivo não é do tipo escolhido em look_at.".into()));
        if r.as_ref().is_err_and(|e| e == "Cancelado.") {
            return Err("Cancelado.".into());
        }
        let item = match r {
            Ok(c) => {
                let best = crate::classify::decide(&c, min).map(|b| b.label.clone());
                let folder_name = best.clone().unwrap_or_else(|| "incerto".into());
                let mut item = json!({
                    "file": f.display().to_string(),
                    "choice": best,
                    "confidence": (c[0].prob * 1000.0).round() / 10.0,
                    "probabilities": c.iter().map(|x| (x.label.clone(), json!((x.prob * 1000.0).round() / 10.0))).collect::<Map<String, Value>>(),
                });
                (ctx.log)(&format!("{} → {} ({:.0}%)", tools::file_name(f), folder_name, c[0].prob * 100.0));
                let e = counts.entry(folder_name.clone()).or_insert(json!(0));
                *e = json!(e.as_u64().unwrap_or(0) + 1);
                if sort {
                    let root = out.clone().unwrap_or_else(|| f.parent().map(|p| p.join("Classificadas")).unwrap_or_default());
                    // o nome da opção vira nome de pasta: sem os caracteres que o Windows não aceita
                    let safe: String = folder_name.chars().map(|c| if r#"<>:"/\|?*"#.contains(c) || c.is_control() { '_' } else { c }).collect();
                    let safe = safe.trim().trim_end_matches('.').to_string();
                    let dir = root.join(if safe.is_empty() { "_".to_string() } else { safe });
                    std::fs::create_dir_all(&dir).map_err(|e| format!("não foi possível criar a pasta {}: {e}", dir.display()))?;
                    let dst = tools::unique_path(dir.join(f.file_name().unwrap_or_default()));
                    std::fs::copy(f, &dst).map_err(|e| format!("não foi possível copiar {}: {e}", tools::file_name(f)))?;
                    item["copied_to"] = json!(dst.display().to_string());
                }
                item
            }
            Err(e) => json!({ "file": f.display().to_string(), "error": e }),
        };
        results.push(item);
        (ctx.progress)((i + 1) as f32 / n as f32);
    }
    Ok(json!({ "results": results, "counts": counts }))
}

fn t_pdf_organize(a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let files = pdfs(a)?;
    let src = files.first().ok_or("informe o PDF.")?;
    let total = pdf::page_count(src).ok_or("não foi possível ler o PDF.")? as u32;
    let order = match a.str("order").filter(|s| !s.trim().is_empty()) {
        Some(o) => pdf::parse_order(&o.replace(['[', ']'], ""), total)?,
        None => (1..=total).collect(),
    };
    let rotations: std::collections::HashMap<u32, i64> = match a.get("rotate") {
        Some(Value::Object(m)) => m.iter().filter_map(|(k, v)| Some((k.trim().parse().ok()?, v.as_i64().or_else(|| v.as_str()?.parse().ok())?))).collect(),
        _ => Default::default(),
    };
    for r in rotations.values() {
        if r % 90 != 0 {
            return Err("\"rotate\": use 90, 180, 270 (ou -90).".into());
        }
    }
    let plan: Vec<(u32, i64)> = order.iter().map(|n| (*n, *rotations.get(n).unwrap_or(&0))).collect();
    let out = a.out_dir()?;
    single("Organizar páginas", &tools::file_name(src), pdf::organize(src, out.as_deref(), &plan))
}

fn t_pdf_compress(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = pdfs(a)?;
    let l = a.choice("level", LEVELS, Level::Media)?;
    let out = a.out_dir()?;
    batch("Comprimir PDF", &files, ctx, |f, p| pdf_extra::compress(f, out.as_deref(), l, p, ctx.cancelled))
}

fn t_pdf_images(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = pdfs(a)?;
    let fmt = a.choice("format", &[("png", pdf_extra::PageFmt::Png), ("jpg", pdf_extra::PageFmt::Jpg)], pdf_extra::PageFmt::Png)?;
    let dpi = a.num_or("dpi", 150.0)?.clamp(36.0, 600.0) as u32;
    let ranges = a.str("pages").filter(|s| !s.trim().is_empty());
    let pw = a.str_or("password", "");
    let out = a.out_dir()?;
    batch("PDF para imagens", &files, ctx, |f, p| pdf_extra::to_images(f, out.as_deref(), fmt, dpi, ranges.as_deref(), &pw, p, ctx.cancelled))
}

fn t_pdf_protect(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = pdfs(a)?;
    let pw = a.str("password").filter(|s| !s.is_empty()).ok_or("informe \"password\".")?;
    let owner = a.str_or("owner_password", "");
    let print = a.bool_or("allow_print", true)?;
    let copy = a.bool_or("allow_copy", false)?;
    let out = a.out_dir()?;
    batch("Proteger PDF", &files, ctx, |f, _| pdf_extra::protect(f, out.as_deref(), &pw, &owner, print, copy))
}

fn t_pdf_unlock(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = pdfs(a)?;
    let pw = a.str_or("password", "");
    let out = a.out_dir()?;
    batch("Tirar senha do PDF", &files, ctx, |f, _| pdf_extra::unlock(f, out.as_deref(), &pw))
}

fn t_pdf_ocr(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let files = pdfs(a)?;
    let lang = a.str_or("language", "");
    let skip = a.bool_or("skip_pages_with_text", true)?;
    let out = a.out_dir()?;
    batch("PDF pesquisável", &files, ctx, |f, p| pdf_extra::make_searchable(f, out.as_deref(), &lang, skip, p, ctx.cancelled))
}

fn t_download(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let mut urls = a.strings("urls");
    urls.extend(a.strings("url"));
    let urls: Vec<String> = urls.iter().flat_map(|u| download::parse_links(u)).collect();
    if urls.is_empty() {
        return Err("informe os links em \"urls\" (começando com http).".into());
    }
    let kind = a.choice(
        "kind",
        &[("mp4", download::Kind::Mp4), ("mp3", download::Kind::Mp3), ("subtitles", download::Kind::Subtitles), ("thumbnail", download::Kind::Thumbnail)],
        download::Kind::Mp4,
    )?;
    let qualities = if kind == download::Kind::Mp3 { download::MP3_QUALITIES } else { download::MP4_QUALITIES };
    let qname = if kind.only_extra() { "best".to_string() } else { a.str_or("quality", qualities[0]).to_lowercase() };
    let quality = qualities
        .iter()
        .position(|q| q.to_lowercase() == qname || q.to_lowercase().starts_with(&qname) || (qname == "best" && *q == "Melhor"))
        .ok_or_else(|| format!("\"quality\" inválido. Use: best, {}", qualities.iter().skip(usize::from(kind == download::Kind::Mp4)).copied().collect::<Vec<_>>().join(", ")))?;
    let playlist = a.bool_or("playlist", false)?;
    let extras = download::Extras { subtitles: a.bool_or("subtitles", false)?, cover: a.bool_or("cover", false)? };
    let cookies = a.str("browser_cookies").filter(|s| !s.trim().is_empty());
    let dir = a.out_dir()?.or_else(dirs_downloads).ok_or("informe \"out_dir\".")?;
    let sub_lang = a.str_or("subtitle_lang", "original");
    let sub_format = a.choice("subtitle_format", &[("srt", crate::subdl::Format::Srt), ("txt", crate::subdl::Format::Txt), ("vtt", crate::subdl::Format::Vtt)], crate::subdl::Format::Srt)?;

    let job = crate::job::Job::default();
    let mut items = Vec::new();
    for (i, url) in urls.iter().enumerate() {
        if (ctx.cancelled)() {
            return Err("Cancelado.".into());
        }
        (ctx.log)(&format!("[{}/{}] {url}", i + 1, urls.len()));
        // o download roda numa thread; aqui só repassamos o progresso e o cancelamento
        let r = std::thread::scope(|s| {
            let job2 = job.clone();
            let (u, d, c, lang) = (url.clone(), dir.clone(), cookies.clone(), sub_lang.clone());
            let h = s.spawn(move || {
                let ctl = crate::job::Ctl::headless(&job2);
                if kind == download::Kind::Subtitles {
                    crate::subdl::download(&u, &lang, sub_format, playlist, c.as_deref(), &d, &ctl)
                } else {
                    download::download(&u, &d, kind, quality, playlist, c.as_deref(), extras, &ctl)
                }
            });
            while !h.is_finished() {
                if (ctx.cancelled)() {
                    job.cancel();
                }
                let p = job.state().progress;
                (ctx.progress)((i as f32 + p) / urls.len() as f32);
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            h.join().unwrap_or_else(|_| Err("erro inesperado.".into()))
        });
        match r {
            Ok(paths) => {
                for p in &paths {
                    history::record("Download", url, p, &tools::human_size(tools::file_size(p)));
                }
                items.push(json!({ "url": url, "files": paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>() }));
            }
            Err(e) => items.push(json!({ "url": url, "error": e })),
        }
    }
    Ok(json!({ "results": items }))
}

fn t_info(a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let files = a.files()?;
    let out: Vec<Value> = files.iter().map(|f| json!({ "input": f.display().to_string(), "info": info::read(f).as_text() })).collect();
    Ok(json!({ "results": out }))
}

fn t_screen_record(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let seconds = a.num("seconds")?.ok_or("informe \"seconds\" (duração da gravação).")?;
    if !(1.0..=4.0 * 3600.0).contains(&seconds) {
        return Err("\"seconds\" deve ficar entre 1 e 14400.".into());
    }
    let area = if let Some(t) = a.str("window").filter(|s| !s.trim().is_empty()) {
        screenrec::Area::Janela(t)
    } else if let Some(Value::Object(r)) = a.get("region") {
        let g = |k: &str| r.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        screenrec::Area::Regiao { x: g("x") as i32, y: g("y") as i32, w: g("width") as u32, h: g("height") as u32 }
    } else if let Some(n) = a.num("monitor")?.filter(|n| *n >= 1.0) {
        let list = screenrec::monitors();
        let m = list.get(n as usize - 1).ok_or_else(|| format!("\"monitor\" {n}: só há {} monitor(es) (veja list_devices).", list.len()))?;
        m.area()
    } else {
        screenrec::Area::TelaInteira
    };
    let o = screenrec::Options {
        area,
        fps: a.num_or("fps", 30.0)?.clamp(5.0, 60.0) as u32,
        mic: a.str("microphone").filter(|s| !s.trim().is_empty()),
        cursor: a.bool_or("show_cursor", true)?,
        quality: a.choice("quality", &[("high", screenrec::Quality::Alta), ("medium", screenrec::Quality::Media), ("low", screenrec::Quality::Leve)], screenrec::Quality::Media)?,
        max_height: a.choice("resolution", &[("original", None), ("1080p", Some(1080)), ("720p", Some(720))], None)?,
    };
    let dst = match a.str("output").filter(|s| !s.trim().is_empty()) {
        Some(p) => tools::unique_path(PathBuf::from(p).with_extension("mp4")),
        None => {
            let dir = a.out_dir()?.or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Videos"))).unwrap_or_else(std::env::temp_dir);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            tools::unique_path(dir.join(format!("gravacao_tela_{}.mp4", tools::now_string().replace([':', ' ', '/'], "-"))))
        }
    };
    single("Gravar tela", "tela", screenrec::record_for(&o, &dst, seconds, ctx.progress, ctx.cancelled))
}

fn t_subtitles_list(a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let url = a.str("url").filter(|u| u.starts_with("http")).ok_or("informe o link em \"url\".")?;
    let cookies = a.str("browser_cookies").filter(|s| !s.trim().is_empty());
    let videos = crate::subdl::list(&url, false, cookies.as_deref())?;
    let v = videos.first().ok_or("o link não tem vídeo.")?;
    let kind = |s: crate::subdl::Source| match s {
        crate::subdl::Source::Manual => "author",
        crate::subdl::Source::Auto => "automatic",
        crate::subdl::Source::Translated => "automatic_translation",
    };
    let tracks: Vec<Value> = v.tracks.iter().map(|t| json!({ "id": t.id(), "language": t.code, "name": t.name, "source": kind(t.source) })).collect();
    let default = crate::subdl::pick(v, "original").map(|t| t.id());
    Ok(json!({ "title": v.title, "language": v.language, "default": default, "tracks": tracks }))
}

fn t_list_devices(_a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let monitors: Vec<Value> = screenrec::monitors()
        .iter()
        .enumerate()
        .map(|(i, m)| json!({ "monitor": i + 1, "primary": m.primary, "x": m.x, "y": m.y, "width": m.w, "height": m.h }))
        .collect();
    Ok(json!({ "microphones": crate::recorder::devices(), "windows": screenrec::windows(), "monitors": monitors }))
}

fn t_preset_list(_a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let list: Vec<Value> = crate::presets::load()
        .into_iter()
        .map(|p| json!({ "name": p.name, "tool": p.tool, "args": p.args, "description": p.description }))
        .collect();
    Ok(json!({ "presets": list }))
}

fn t_preset_run(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let name = a.str("name").ok_or("informe \"name\" (use preset_list para ver os nomes).")?;
    let p = crate::presets::find(&name).ok_or_else(|| format!("predefinição não encontrada: {name}"))?;
    let mut args = p.args.as_object().cloned().unwrap_or_default();
    for (k, v) in a.0 {
        if k != "name" {
            args.insert(k.clone(), v.clone());
        }
    }
    call(&p.tool, &Value::Object(args), ctx)
}

fn t_preset_save(a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let name = a.str("name").filter(|s| !s.trim().is_empty()).ok_or("informe \"name\".")?;
    let tool = a.str("tool").ok_or("informe \"tool\".")?;
    find(&tool).ok_or_else(|| format!("ferramenta desconhecida: {tool}"))?;
    let mut args = match a.get("args") {
        Some(Value::Object(m)) => m.clone(),
        Some(Value::String(s)) => serde_json::from_str(s).map_err(|e| format!("\"args\" não é um JSON válido: {e}"))?,
        _ => Map::new(),
    };
    args.remove("files");
    args.remove("file");
    crate::presets::save(crate::presets::Preset { name: name.trim().to_string(), tool, args: Value::Object(args), description: a.str_or("description", "") })?;
    Ok(json!({ "saved": name }))
}

// ================================================================ fluxos

fn flow_summary(f: &crate::flow::Flow) -> Value {
    let nodes: Vec<String> = f.nodes.iter().map(|n| if n.title.is_empty() { n.kind.clone() } else { format!("{} ({})", n.title, n.kind) }).collect();
    json!({ "name": f.name, "description": f.description, "nodes": nodes, "links": f.links.len() })
}

fn t_flow_list(_a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    crate::flow::ensure_examples();
    Ok(json!({ "flows": crate::flow::list().iter().map(flow_summary).collect::<Vec<_>>() }))
}

fn t_flow_get(a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let name = a.str("name").ok_or("informe \"name\".")?;
    let f = crate::flow::find(&name).ok_or_else(|| format!("fluxo não encontrado: {name}"))?;
    serde_json::to_value(f).map_err(|e| e.to_string())
}

fn t_flow_node_types(_a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let kinds: Vec<Value> = crate::flow::kinds()
        .into_iter()
        .map(|k| json!({ "kind": k.kind, "title": k.title, "category": k.category, "description": k.description,
            "outputs": k.outputs, "has_input": k.has_input, "args": k.schema }))
        .collect();
    Ok(json!({
        "how_it_works": "A flow is a graph of nodes. Each link sends what a node produced (files and texts) from one of its outputs (\"out\", or \"yes\"/\"no\" for ai_gate and filter) to another node. Tool nodes (kind \"tool:<name>\") run that Conver tool on the files that arrive; their \"args\" are the tool's arguments without files/out_dir. String args may use {text} (incoming text) and {file}. Nodes run in link order; \"input\" nodes receive the files given to flow_run. ai_prompt/ai_gate use the AI API configured by the user in Settings.",
        "example": { "name": "Fotos para o feed", "nodes": [
            { "id": 1, "kind": "input", "pos": [40, 120] },
            { "id": 2, "kind": "tool:image_resize", "args": { "width": 1080, "height": 1350 }, "pos": [300, 120] },
            { "id": 3, "kind": "ai_prompt", "title": "Legenda", "args": { "prompt": "Escreva uma legenda curta para Instagram desta foto.", "save_as": "txt" }, "pos": [560, 120] },
            { "id": 4, "kind": "output", "args": { "folder": "C:\\Users\\voce\\Pictures\\Feed" }, "pos": [820, 120] } ],
            "links": [ { "from": 1, "to": 2 }, { "from": 2, "to": 3 }, { "from": 3, "to": 4 } ] },
        "kinds": kinds }))
}

fn t_flow_save(a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let raw = a.get("flow").ok_or("informe \"flow\" (o fluxo em JSON; veja flow_node_types).")?;
    let mut f: crate::flow::Flow = match raw {
        Value::String(s) => serde_json::from_str(s),
        v => serde_json::from_value(v.clone()),
    }
    .map_err(|e| format!("\"flow\" inválido: {e}"))?;
    // posições automáticas para quem não informar
    for (i, n) in f.nodes.iter_mut().enumerate() {
        if n.pos == [0.0, 0.0] {
            n.pos = [40.0 + i as f32 * 260.0, 120.0];
        }
    }
    let previous = crate::flow::find(&f.name);
    let replaced = previous.is_some();
    if let Some(old) = a.str("rename_from").filter(|s| !s.trim().is_empty() && !s.eq_ignore_ascii_case(&f.name)) {
        let _ = crate::flow::remove(&old);
    }
    crate::flow::save(&f)?;
    // horário agendado: cria, troca ou remove a tarefa do Windows conforme o gatilho
    let had_time = previous.is_some_and(|p| !p.trigger.time.trim().is_empty());
    let schedule = if had_time || !f.trigger.time.trim().is_empty() { Some(crate::triggers::sync_schedule(&f.name, &f.trigger)?) } else { None };
    Ok(json!({ "saved": f.name, "replaced": replaced, "nodes": f.nodes.len(), "links": f.links.len(), "schedule": schedule }))
}

fn t_flow_delete(a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let name = a.str("name").ok_or("informe \"name\".")?;
    let f = crate::flow::find(&name).ok_or_else(|| format!("fluxo não encontrado: {name}"))?;
    crate::flow::remove(&f.name)?;
    Ok(json!({ "deleted": f.name }))
}

fn t_flow_history(a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let name = a.str("name").ok_or("informe \"name\".")?;
    let limit = a.num_or("limit", 10.0)?.clamp(1.0, 15.0) as usize;
    let runs: Vec<Value> = crate::flow::history(&name)
        .into_iter()
        .take(limit)
        .map(|r| {
            let outputs = r["results"].as_array().map(Vec::len).unwrap_or(0);
            json!({ "started": r["started"], "seconds": r["seconds"], "work_dir": r["work_dir"], "inputs": r["inputs"], "outputs": outputs,
                "failed_nodes": r["failed_nodes"], "failed_inputs": r["failed_inputs"] })
        })
        .collect();
    Ok(json!({ "flow": name, "runs": runs }))
}

fn t_flow_run(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    let name = a.str("name").ok_or("informe \"name\".")?;
    let f = crate::flow::find(&name).ok_or_else(|| format!("fluxo não encontrado: {name}"))?;
    let files = if a.bool_or("retry_failed", false)? {
        let f = crate::flow::last_failures(&name);
        if f.is_empty() {
            return Err("a última execução deste fluxo não teve arquivos com erro.".into());
        }
        f
    } else if a.get("files").is_some() || a.get("file").is_some() {
        a.files()?
    } else {
        Vec::new()
    };
    let inputs = crate::flow::Inputs { files, texts: a.strings("texts") };
    let out = a.out_dir()?;
    let state = std::sync::Mutex::new(crate::flow::RunState::default());
    let ai = crate::ai_api::Settings::load().config();
    let r = crate::flow::run(&f, &inputs, out.as_deref(), &state, ctx, &ai);
    // aviso do Windows (usado pelo horário agendado, que roda sem janela)
    if a.bool_or("notify", false)? {
        let (title, text) = match &r {
            Ok(v) => {
                let outs = v["results"].as_array().map(Vec::len).unwrap_or(0);
                let fails = v["failed_inputs"].as_array().map(Vec::len).unwrap_or(0) + v["failed_nodes"].as_u64().unwrap_or(0) as usize;
                if fails > 0 {
                    ("Conver — fluxo com erro", format!("{}: {outs} resultado(s), {fails} erro(s)", f.name))
                } else {
                    ("Conver — fluxo concluído", format!("{}: {outs} resultado(s)", f.name))
                }
            }
            Err(e) => ("Conver — fluxo com erro", format!("{}: {e}", f.name)),
        };
        crate::notify::toast(title, &text);
        // a notificação é mostrada por outra thread: dá tempo de ela sair antes de o processo terminar
        std::thread::sleep(std::time::Duration::from_millis(1500));
    }
    r
}

// ================================================================ editor de imagens (montar por JSON)

use crate::photo::{self, Content, Doc, Fill, Layer, ShapeKind, TextAlign};

fn color4(v: Option<String>, d: [u8; 4]) -> Result<[u8; 4], String> {
    match v {
        None => Ok(d),
        Some(s) => {
            if let Some(c) = crate::photo_page::parse_hex(&s) {
                return Ok(c);
            }
            let (r, g, b) = parse_color(&s)?;
            Ok([r, g, b, 255])
        }
    }
}

/// Imagem de uma camada: arquivo de imagem, ou um quadro de vídeo em `time` (segundos).
fn compose_source(m: &Args) -> Result<image::RgbaImage, String> {
    let f = m.str("file").filter(|s| !s.trim().is_empty()).ok_or("informe \"file\".")?;
    let p = PathBuf::from(f.trim());
    if !p.is_file() {
        return Err(format!("arquivo não encontrado: {}", p.display()));
    }
    let ext = tools::ext_lower(&p);
    let mut img = if video::VIDEO_EXTS.contains(&ext.as_str()) && !imaging::IMAGE_EXTS.contains(&ext.as_str()) {
        video::frame_at(&p, m.num_or("time", 0.0)?, None)?
    } else {
        imaging::load(&p)?.to_rgba8()
    };
    // aparar a sobra transparente
    if m.bool_or("trim", false)? {
        let (mut x0, mut y0, mut x1, mut y1) = (img.width(), img.height(), 0, 0);
        for (x, y, px) in img.enumerate_pixels() {
            if px[3] > 0 {
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
        if x1 > x0 && y1 > y0 {
            img = image::imageops::crop_imm(&img, x0, y0, x1 - x0, y1 - y0).to_image();
        }
    }
    // a base some aos poucos (recorte de pessoa cortado no peito)
    let fade = m.num_or("fade_bottom", 0.0)?.clamp(0.0, 1.0);
    if fade > 0.0 {
        let h = img.height() as f64;
        let band = (h * fade).max(1.0);
        for (_, y, px) in img.enumerate_pixels_mut() {
            let k = ((h - y as f64) / band).clamp(0.0, 1.0);
            px[3] = (px[3] as f64 * k).round() as u8;
        }
    }
    Ok(img)
}

/// Tamanho (largura, altura; um só mantém a proporção) e posição: centro em x/y, ou uma borda (left, right, top,
/// bottom). Sem nada, no centro da tela.
fn compose_place(l: &mut Layer, m: &Args, nat: (f32, f32), doc: (f32, f32)) -> Result<(), String> {
    let (w, h) = match (m.num("width")?, m.num("height")?) {
        (Some(w), Some(h)) => (w as f32, h as f32),
        (Some(w), None) => (w as f32, w as f32 * nat.1 / nat.0.max(1.0)),
        (None, Some(h)) => (h as f32 * nat.0 / nat.1.max(1.0), h as f32),
        (None, None) => nat,
    };
    l.w = w.max(1.0);
    l.h = h.max(1.0);
    let h = l.height();
    l.cx = match (m.num("x")?, m.num("left")?, m.num("right")?) {
        (Some(x), _, _) => x as f32,
        (_, Some(v), _) => v as f32 + l.w / 2.0,
        (_, _, Some(v)) => v as f32 - l.w / 2.0,
        _ => doc.0 / 2.0,
    };
    l.cy = match (m.num("y")?, m.num("top")?, m.num("bottom")?) {
        (Some(y), _, _) => y as f32,
        (_, Some(v), _) => v as f32 + h / 2.0,
        (_, _, Some(v)) => v as f32 - h / 2.0,
        _ => doc.1 / 2.0,
    };
    Ok(())
}

/// Opacidade, giro, espelhar, sombra, contorno, brilho e desfoque de qualquer camada.
fn compose_effects(l: &mut Layer, m: &Args) -> Result<(), String> {
    if let Some(o) = m.num("opacity")? {
        l.opacity = (o as f32 / 100.0).clamp(0.0, 1.0);
    }
    l.angle = m.num_or("rotate", l.angle as f64)? as f32;
    l.flip_h = m.bool_or("flip", l.flip_h)?;
    l.blur = m.num_or("blur", l.blur as f64)?.max(0.0) as f32;
    let alpha = |a: &Args, d: f64| -> Result<u8, String> { Ok((a.num_or("opacity", d)?.clamp(0.0, 100.0) * 2.55).round() as u8) };
    if let Some(Value::Object(s)) = m.get("shadow") {
        let s = Args(s);
        let c = color4(s.str("color"), [0, 0, 0, 255])?;
        l.shadow = Some(photo::Shadow {
            color: [c[0], c[1], c[2], alpha(&s, 60.0)?],
            dx: s.num_or("dx", 4.0)? as f32,
            dy: s.num_or("dy", 6.0)? as f32,
            blur: s.num_or("blur", 10.0)?.max(0.0) as f32,
        });
    }
    if let Some(Value::Object(s)) = m.get("outline") {
        let s = Args(s);
        l.outline = Some(photo::Outline { color: color4(s.str("color"), [0, 0, 0, 255])?, width: s.num_or("width", 4.0)?.max(0.0) as f32 });
    }
    if let Some(Value::Object(s)) = m.get("glow") {
        let s = Args(s);
        let c = color4(s.str("color"), [255, 255, 255, 255])?;
        l.glow = Some(photo::Glow { color: [c[0], c[1], c[2], alpha(&s, 60.0)?], size: s.num_or("size", 20.0)?.max(1.0) as f32 });
    }
    Ok(())
}

/// Trechos coloridos: cada {"text": "...", "color": "#..."} colore todas as vezes que o trecho aparece.
fn compose_highlights(text: &str, m: &Args) -> Result<Vec<photo::Span>, String> {
    let mut spans = Vec::new();
    if let Some(Value::Array(list)) = m.get("highlights") {
        for h in list {
            let Value::Object(h) = h else { continue };
            let h = Args(h);
            let part = h.str("text").unwrap_or_default();
            let color = color4(h.str("color"), [255, 212, 0, 255])?;
            if part.is_empty() {
                continue;
            }
            let mut found = false;
            for (b, _) in text.match_indices(&part) {
                let from = text[..b].chars().count() as u32;
                spans.push(photo::Span { from, to: from + part.chars().count() as u32, color });
                found = true;
            }
            if !found {
                return Err(format!("o trecho \"{part}\" de highlights não aparece no texto."));
            }
        }
    }
    Ok(spans)
}

/// Uma camada nova (imagem, texto, retângulo ou elipse) por cima das que já existem.
fn compose_layer(doc: &mut Doc, assets: &mut photo::Assets, m: &Args) -> Result<(), String> {
    let kind = m.str_or("type", "image").to_lowercase();
    let dims = (doc.width as f32, doc.height as f32);
    let id = doc.new_id();
    let mut l = match kind.as_str() {
        "image" => {
            let img = compose_source(m)?;
            let nat = (img.width() as f32, img.height() as f32);
            let asset = photo::add_asset(assets, photo::pixmap_from_rgba(&img));
            let name = m.str("name").unwrap_or_else(|| m.str("file").map(|f| tools::file_name(Path::new(&f))).unwrap_or_default());
            let mut l = Layer::new(id, name, Content::Image { asset }, 0.0, 0.0, nat.0, nat.1);
            compose_place(&mut l, m, nat, dims)?;
            l
        }
        "text" => {
            let text = m.str("text").ok_or("informe \"text\".")?;
            let font = m.str_or("font", photo::DEFAULT_FONT);
            let bold = m.bool_or("bold", false)?;
            let spacing = m.num_or("line_height", 1.0)?.clamp(0.5, 3.0) as f32;
            let color = color4(m.str("color"), [255, 255, 255, 255])?;
            let align = m.choice("align", &[("left", TextAlign::Left), ("center", TextAlign::Center), ("right", TextAlign::Right)], TextAlign::Center)?;
            // a caixa: [x, y, largura, altura] a partir do canto de cima; ou x/y (centro) e width
            let bx: Option<[f32; 4]> = match m.get("box") {
                Some(Value::Array(v)) if v.len() == 4 => Some([0, 1, 2, 3].map(|i| v[i].as_f64().unwrap_or(0.0) as f32)),
                Some(_) => return Err("\"box\" deve ser [x, y, largura, altura].".into()),
                None => None,
            };
            let width = bx.map(|b| b[2]).or(m.num("width")?.map(|w| w as f32)).unwrap_or(dims.0 * 0.9);
            let mut size = m.num_or("size", 72.0)? as f32;
            if m.bool_or("fit", false)? {
                size = photo::fit_text_size(&text, &font, bold, width, spacing, bx.map(|b| b[3]).filter(|h| *h > 0.0));
            }
            let spans = compose_highlights(&text, m)?;
            let content = Content::Text { text: text.clone(), font, size, bold, fill: Fill::Solid(color), align, spacing, accent: None, spans };
            let mut l = Layer::new(id, m.str("name").unwrap_or_else(|| text.lines().next().unwrap_or("").to_string()), content, 0.0, 0.0, width, 0.0);
            let h = l.height();
            match bx {
                Some(b) => {
                    l.cx = b[0] + b[2] / 2.0;
                    l.cy = b[1] + h / 2.0;
                }
                None => {
                    l.cx = m.num_or("x", dims.0 as f64 / 2.0)? as f32;
                    l.cy = match (m.num("y")?, m.num("top")?, m.num("bottom")?) {
                        (Some(y), _, _) => y as f32,
                        (_, Some(t), _) => t as f32 + h / 2.0,
                        (_, _, Some(b)) => b as f32 - h / 2.0,
                        _ => dims.1 / 2.0,
                    };
                }
            }
            l
        }
        "rect" | "ellipse" => {
            let fill = match m.str("color") {
                Some(_) => Some(Fill::Solid(color4(m.str("color"), [255; 4])?)),
                None => None,
            };
            let stroke = match m.get("stroke") {
                Some(Value::Object(s)) => {
                    let s = Args(s);
                    Some((color4(s.str("color"), [0, 0, 0, 255])?, s.num_or("width", 4.0)? as f32))
                }
                _ => None,
            };
            let shape = if kind == "rect" { ShapeKind::Rect } else { ShapeKind::Ellipse };
            let mut l = Layer::new(id, m.str("name").unwrap_or_else(|| kind.clone()), Content::Shape { kind: shape, fill, stroke, radius: m.num_or("radius", 0.0)? as f32 }, 0.0, 0.0, 100.0, 100.0);
            compose_place(&mut l, m, (dims.0, dims.1), dims)?;
            l
        }
        other => return Err(format!("\"type\" inválido: {other} (use image, text, rect ou ellipse).")),
    };
    compose_effects(&mut l, m)?;
    doc.layers.push(l);
    Ok(())
}

/// Troca o conteúdo de uma camada do modelo: imagem (no mesmo lugar e altura, apoiada na mesma base) ou texto.
fn compose_replace(doc: &mut Doc, assets: &mut photo::Assets, name: &str, v: &Value) -> Result<(), String> {
    let i = doc.layers.iter().position(|l| l.name == name).ok_or_else(|| format!("o modelo não tem a camada \"{name}\" (veja editor_project_info)."))?;
    let obj = match v {
        Value::String(s) => {
            let mut m = Map::new();
            let key = if matches!(doc.layers[i].content, Content::Text { .. }) { "text" } else { "file" };
            m.insert(key.into(), Value::String(s.clone()));
            m
        }
        Value::Object(m) => m.clone(),
        _ => return Err(format!("\"replace\".\"{name}\": use um texto, um arquivo ou um objeto.")),
    };
    let m = Args(&obj);
    let l = &mut doc.layers[i];
    match &mut l.content {
        Content::Text { text, spans, accent, .. } => {
            if let Some(t) = m.str("text") {
                *text = t;
                *accent = None;
                *spans = compose_highlights(text, &m)?;
            }
        }
        Content::Image { .. } => {
            let img = compose_source(&m)?;
            let (w, h) = (img.width() as f32, img.height() as f32);
            let asset = photo::add_asset(assets, photo::pixmap_from_rgba(&img));
            // mesma altura e mesma base: a pessoa nova fica onde estava a do modelo
            let bottom = l.cy + l.h / 2.0;
            let nh = m.num("height")?.map(|v| v as f32).unwrap_or(l.h);
            l.content = Content::Image { asset };
            l.mask = None;
            l.h = nh;
            l.w = nh * w / h.max(1.0);
            l.cy = bottom - nh / 2.0;
        }
        Content::Shape { .. } => return Err(format!("a camada \"{name}\" é uma forma: só imagem e texto podem ser trocados.")),
    }
    compose_effects(l, &m)
}

fn t_image_compose(a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let t0 = std::time::Instant::now();
    let mut assets = photo::Assets::new();
    let mut doc = match a.str("template").filter(|s| !s.trim().is_empty()) {
        Some(t) => {
            let p = crate::photo_page::find_template(&t).ok_or_else(|| format!("modelo não encontrado: {t} (veja editor_project_info)."))?;
            photo::load_project(&p, &mut assets)?
        }
        None => Doc::new(a.num_or("width", 1280.0)?.clamp(1.0, 12000.0) as u32, a.num_or("height", 720.0)?.clamp(1.0, 12000.0) as u32, Some([0, 0, 0, 255])),
    };
    match a.str("background").map(|s| s.trim().to_lowercase()) {
        Some(s) if s == "transparent" => doc.background = None,
        Some(s) => doc.background = Some(color4(Some(s), [0, 0, 0, 255])?),
        None => {}
    }
    if let Some(Value::Object(m)) = a.get("replace") {
        for (name, v) in m {
            compose_replace(&mut doc, &mut assets, name, v)?;
        }
    }
    if let Some(Value::Array(list)) = a.get("layers") {
        for (i, v) in list.iter().enumerate() {
            let Value::Object(m) = v else { return Err(format!("layers[{i}] deve ser um objeto.")) };
            compose_layer(&mut doc, &mut assets, &Args(m)).map_err(|e| format!("layers[{i}]: {e}"))?;
        }
    }
    let out = a.str("out").filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    let project = a.str("project").filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    if out.is_none() && project.is_none() {
        return Err("informe \"out\" (imagem .jpg/.png/.webp) e/ou \"project\" (.conver).".into());
    }
    let mut note = None;
    if let Some(o) = &out {
        if let Some(dir) = o.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let max = a.num("max_mb")?.map(|mb| (mb * 1024.0 * 1024.0) as u64);
        note = photo::export_limited(&doc, &assets, o, max)?;
        history::record("Editor de imagens", "", o, &tools::human_size(tools::file_size(o)));
    }
    if let Some(pj) = &project {
        if let Some(dir) = pj.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        photo::save_project(&doc, &assets, pj)?;
    }
    Ok(json!({
        "output": out.map(|p| p.display().to_string()),
        "project": project.map(|p| p.display().to_string()),
        "note": note,
        "width": doc.width, "height": doc.height,
        "layers": doc.layers.iter().map(|l| l.name.clone()).collect::<Vec<_>>(),
        "seconds": (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0,
    }))
}

fn t_editor_project_info(a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    let templates: Vec<Value> = crate::photo_page::list_templates().into_iter().map(|(n, p)| json!({ "name": n, "file": p.display().to_string() })).collect();
    let Some(f) = a.str("file").filter(|s| !s.trim().is_empty()) else { return Ok(json!({ "templates": templates })) };
    let p = crate::photo_page::find_template(&f).ok_or_else(|| format!("projeto ou modelo não encontrado: {f}"))?;
    let mut assets = photo::Assets::new();
    let doc = photo::load_project(&p, &mut assets)?;
    let layers: Vec<Value> = doc
        .layers
        .iter()
        .rev()
        .map(|l| {
            let mut v = json!({ "name": l.name, "x": l.cx.round(), "y": l.cy.round(), "width": l.w.round(), "height": l.height().round(),
                "rotate": l.angle, "visible": l.visible, "opacity": (l.opacity * 100.0).round() });
            match &l.content {
                Content::Image { .. } => v["type"] = json!("image"),
                Content::Text { text, font, size, .. } => {
                    v["type"] = json!("text");
                    v["text"] = json!(text);
                    v["font"] = json!(font);
                    v["size"] = json!(size.round());
                }
                Content::Shape { kind, .. } => v["type"] = json!(if *kind == ShapeKind::Ellipse { "ellipse" } else { "shape" }),
            }
            v
        })
        .collect();
    Ok(json!({ "file": p.display().to_string(), "width": doc.width, "height": doc.height, "layers_top_first": layers, "templates": templates }))
}

fn t_video_compose(a: &Args, ctx: &Ctx) -> Result<Value, String> {
    crate::vcompose::compose(&Value::Object(a.0.clone()), ctx.progress, ctx.cancelled)
}

fn t_video_project_info(a: &Args, _ctx: &Ctx) -> Result<Value, String> {
    crate::vcompose::info(a.str("file").as_deref())
}

// ================================================================ tabela

macro_rules! tool {
    ($name:literal, $title:literal, $desc:literal, $schema:expr, $run:path) => {
        Tool { name: $name, title: $title, description: $desc, schema: || $schema, run: $run }
    };
}

pub static TOOLS: &[Tool] = &[
    tool!("image_convert", "Converter imagem", "Convert images to another format (PNG, JPG, WEBP, BMP, GIF, TIFF, ICO).",
        schema(json!({ "files": files_prop("images"), "format": enum_prop("Target format.", &names(IMG_FMTS), "png") }), &["files", "format"]), t_image_convert),
    tool!("image_resize", "Redimensionar", "Resize images by percentage or to a width/height in pixels (keeps the aspect ratio by default).",
        schema(json!({ "files": files_prop("images"), "percent": num_prop("Scale in percent (e.g. 50). Overrides width/height."),
            "width": num_prop("Target width in px (0 = automatic)."), "height": num_prop("Target height in px (0 = automatic)."),
            "keep_aspect": bool_prop("Fit inside width×height keeping the proportion.", true) }), &["files"]), t_image_resize),
    tool!("image_compress", "Comprimir imagem", "Make image files smaller with little visible loss (PNG is quantized, JPG/WEBP re-encoded).",
        schema(json!({ "files": files_prop("images"), "level": enum_prop("Compression level.", &["light", "medium", "strong"], "medium") }), &["files"]), t_image_compress),
    tool!("image_quality", "Diminuir qualidade", "Re-encode images with a specific JPEG/WEBP quality (1-100).",
        schema(json!({ "files": files_prop("images"), "quality": int_prop("Quality.", 1, 100, 75) }), &["files"]), t_image_quality),
    tool!("image_transform", "Girar e recortar", "Rotate, flip and/or center-crop images to an aspect ratio.",
        schema(json!({ "files": files_prop("images"), "rotate": int_prop("Clockwise degrees: 0, 90, 180 or 270.", 0, 270, 0),
            "flip_horizontal": bool_prop("Mirror left-right.", false), "flip_vertical": bool_prop("Mirror top-bottom.", false),
            "crop_aspect": enum_prop("Center crop.", &names(ASPECTS), "none") }), &["files"]), t_image_transform),
    tool!("image_adjust", "Ajustar cores", "Adjust brightness, contrast and saturation (-100..100) and apply a filter.",
        schema(json!({ "files": files_prop("images"), "brightness": int_prop("Brightness.", -100, 100, 0), "contrast": int_prop("Contrast.", -100, 100, 0),
            "saturation": int_prop("Saturation.", -100, 100, 0), "filter": enum_prop("Filter.", &["none", "grayscale", "sepia", "invert"], "none") }), &["files"]), t_image_adjust),
    tool!("image_strip_metadata", "Remover metadados", "Remove EXIF/GPS/XMP metadata from images without re-encoding when possible.",
        schema(json!({ "files": files_prop("images") }), &["files"]), t_image_strip),
    tool!("image_remove_background", "Remover fundo", "Remove the background of photos with a local AI model. Transparent output is saved as PNG.",
        schema(json!({ "files": files_prop("images"), "background": str_prop("\"transparent\" (default) or a color like \"#ffffff\"."),
            "detect": enum_prop("How to find the background: auto (solid-color backgrounds by color, the rest by AI), ai (photos) or color (logos, icons, drawings).", &["auto", "ai", "color"], "auto"),
            "interior": enum_prop("Background-colored areas enclosed by the object: auto (kept when detecting by color), keep or remove (e.g. inside the letter O).", &["auto", "keep", "remove"], "auto"),
            "quality": enum_prop("AI model: fast (U2-Net silueta, under a second, bundled) or detailed (BiRefNet lite: much better on hair and motion-blurred hands, but much slower, several seconds per photo, and a 224 MB download on first use).", &["fast", "detailed"], "fast"),
            "edge": enum_prop("Edge style: hard (crisp) or soft (better for hair).", &["hard", "soft"], "hard"),
            "precision": int_prop("Cut precision 0-100: higher cuts more (only what is surely the subject), lower keeps more (shadows, loose hair).", 0, 100, 50),
            "grow": int_prop("Grow (positive) or shrink (negative) the cutout, in pixels.", -30, 30, 0),
            "feather": int_prop("Soften the edge, in pixels.", 0, 30, 0),
            "antialias": bool_prop("Smooth edge without jaggies.", true) }), &["files"]), t_image_remove_bg),
    tool!("image_upscale", "Ampliar com IA", "Upscale images 2x or 4x with a local AI model (Real-ESRGAN), keeping details sharp.",
        schema(json!({ "files": files_prop("images"), "scale": int_prop("Scale factor: 2 or 4.", 2, 4, 2) }), &["files"]), t_image_upscale),
    tool!("images_to_pdf", "Imagens para PDF", "Combine images (in the given order) into one PDF.",
        schema(json!({ "files": files_prop("images"), "page_size": enum_prop("Page size.", &["image", "a4_portrait", "a4_landscape"], "image"),
            "output": str_prop("Full output path of the PDF (optional)."), "name": str_prop("File name without extension (optional).") }), &["files"]), t_images_to_pdf),
    tool!("image_ocr", "Texto de imagem (OCR)", "Read the text of images with Windows OCR (offline). Returns the text.",
        schema(json!({ "files": files_prop("images"), "language": str_prop("BCP-47 tag like \"pt-BR\" or \"en-US\" (default: user languages).") }), &["files"]), t_image_ocr),
    tool!("qr_code", "Gerador de QR Code", "Create a QR code PNG for a text, link, Wi-Fi string etc.",
        json!({ "type": "object", "properties": { "text": str_prop("Content of the QR code."), "size": int_prop("Size in px.", 64, 4000, 800),
            "color": str_prop("Foreground color #rrggbb (default black)."),
            "error_correction": enum_prop("Error correction: high keeps the code readable when dirty or creased, but makes it denser.", &["low", "medium", "high"], "medium"),
            "output": str_prop("Output PNG path (default: Downloads/qrcode.png)."),
            "out_dir": str_prop("Output folder.") }, "required": ["text"] }), t_qr),
    tool!("document_scan", "Escanear documento", "Turn photos of paper documents (taken with a phone) into clean, straight scans: finds the sheet, corrects the perspective and cleans it (document = black and white without shadows, gray or color). Saves JPG/PNG next to each photo, or all pages in one PDF.",
        schema(json!({ "files": files_prop("photos of documents"), "mode": enum_prop("Cleaning.", &["document", "gray", "color"], "document"),
            "crop": bool_prop("Find the sheet and straighten it (false = keep the whole photo, only clean it).", true),
            "format": enum_prop("jpg or png (one file per photo) or pdf (all photos in one PDF).", &["jpg", "png", "pdf"], "jpg"),
            "name": str_prop("PDF file name without extension (format = pdf).") }), &["files"]), t_document_scan),
    tool!("files_rename", "Renomear em lote", "Rename many files at once with the same rules as the Batch rename screen: new base name, find/replace, prefix, suffix, letter case and numbering. With out_dir (as inside flows) the files are copied there with the new names; without it they are renamed in place.",
        schema(json!({ "files": files_prop("files"), "base": str_prop("New base name (empty = keep the current name)."),
            "find": str_prop("Text to find in the name."), "replace": str_prop("Replacement for the found text."),
            "prefix": str_prop("Text added before the name."), "suffix": str_prop("Text added after the name."),
            "case": enum_prop("Letter case.", &["keep", "lower", "upper"], "keep"),
            "numbering": bool_prop("Add a number at the end.", false), "start": int_prop("First number.", 0, 1_000_000, 1),
            "digits": int_prop("Digits of the number (zeros on the left).", 1, 9, 3), "separator": str_prop("Text between the name and the number (default \"_\").") }), &["files"]), t_files_rename),
    tool!("audio_record", "Gravador de áudio", "Record the microphone (or another audio input) for a number of seconds to MP3, WAV or M4A.",
        json!({ "type": "object", "properties": { "seconds": num_prop("Recording length in seconds (1 to 14400)."),
            "microphone": str_prop("Input device name or part of it (default: the first one; see list_devices)."),
            "format": enum_prop("File format.", &["mp3", "wav", "m4a"], "mp3"),
            "output": str_prop("Output file path (optional)."), "out_dir": str_prop("Output folder (default: Music).") }, "required": ["seconds"] }), t_audio_record),
    tool!("video_convert", "Converter vídeo", "Convert videos to MP4, MKV, AVI, MOV, WEBM, FLV, WMV, GIF or extract MP3.",
        schema(json!({ "files": files_prop("videos"), "format": enum_prop("Target format.", &names(VFMTS), "mp4"),
            "quality": enum_prop("Quality.", &["high", "medium", "low"], "medium") }), &["files", "format"]), t_video_convert),
    tool!("video_compress", "Comprimir vídeo", "Compress videos to MP4 by level or to a target size in MB (two-pass).",
        schema(json!({ "files": files_prop("videos"), "level": enum_prop("Compression level (ignored with target_mb).", &["light", "medium", "strong"], "medium"),
            "target_mb": num_prop("Target file size in MB (optional)."), "resolution": enum_prop("Max resolution.", &["original", "1080p", "720p", "480p"], "original"),
            "codec": enum_prop("Video codec.", &["h264", "h265"], "h264"), "audio_kbps": int_prop("Audio bitrate.", 32, 320, 128) }), &["files"]), t_video_compress),
    tool!("media_trim", "Cortar", "Cut videos or audios: one part with start/end, or several with keep/remove (a part to remove can sit inside a part to keep). Output: <name>_trecho for one part, <name>_cortado when joined, <name>_trecho_1, _2... when separate.",
        schema(json!({ "files": files_prop("videos or audios"), "start": str_prop("Start (e.g. 10 or 0:10)."), "end": str_prop("End (optional; default = until the end)."),
            "keep": str_prop("Parts to keep, e.g. \"0:10-1:00; 2:00-3:30\" (the end is optional). Replaces start/end."),
            "remove": str_prop("Parts to take out, e.g. \"0:20-0:30\", even inside a part to keep."),
            "cuts_file": str_prop("Path of a JSON file with all the cuts, which replaces keep/remove/start/end: {\"output\": \"separate\", \"mode\": \"smart\", \"cuts\": [{\"start\": \"0:10\", \"end\": \"1:00\"}, {\"start\": \"0:20\", \"end\": \"0:30\", \"action\": \"remove\"}]}. Use \"auto\" to read <video name>.cortes.json next to each video."),
            "output": enum_prop("Several parts: together (one file) or separate (one file per part to keep; parts may overlap).", &["together", "separate"], "together"),
            "cut_mode": enum_prop("fast (copy, cuts land on keyframes), precise (re-encode everything) or smart (exact, re-encodes only around the cuts and the audio; H.264 in MP4/MOV/MKV, otherwise precise).", &["fast", "precise", "smart"], "precise"),
            "precise": bool_prop("Older form of cut_mode: true = precise, false = fast.", true) }), &["files"]), t_trim),
    tool!("video_adjust", "Cor e desfoque", "Change the colors of whole videos and blur them: brightness, contrast and saturation (-100..100), a filter (grayscale = black and white, sepia, invert) and blur (0..100). The audio stays the same.",
        schema(json!({ "files": files_prop("videos"), "brightness": int_prop("Brightness.", -100, 100, 0), "contrast": int_prop("Contrast.", -100, 100, 0),
            "saturation": int_prop("Saturation.", -100, 100, 0), "filter": enum_prop("Filter.", &["none", "grayscale", "sepia", "invert"], "none"),
            "blur": int_prop("Blur strength; 50 hides most details.", 0, 100, 0) }), &["files"]), t_video_adjust),
    tool!("video_auto_vertical", "Vertical automático", "Turn horizontal videos into vertical ones (9:16, 4:5 or 1:1) following the main face (YuNet, offline) instead of cropping the center: the virtual camera stays still while the face is near the middle, follows smoothly and jumps on scene cuts. Output 1080 px wide MP4 with the original audio, saved as <name>_vertical.mp4.",
        schema(json!({ "files": files_prop("videos"), "aspect": enum_prop("Output shape.", &["9:16", "4:5", "1:1"], "9:16"), "follow": enum_prop("How fast the camera follows the face.", &["smooth", "normal", "fast"], "normal") }), &["files"]), t_auto_vertical),
    tool!("video_highlights", "Melhores momentos", "Find the best moments of long videos or audios (podcasts, lives, classes): transcribes with Whisper and asks an AI (local Qwen, offline, or the API configured in Settings with ai = api) to pick self-contained, strong clips with a title each. Saves <video>.cortes.json next to the video (open the video in Cortar trecho to review, or use it with media_trim cuts_file) and, with cut = true, also cuts one file per moment (smart cut).",
        schema(json!({ "files": files_prop("videos or audios"), "count": int_prop("How many moments.", 1, 30, 5), "min_seconds": num_prop("Shortest moment in seconds (default 20)."), "max_seconds": num_prop("Longest moment in seconds (default 60)."),
            "ai": enum_prop("Which AI chooses: local (offline) or api (the one configured in Settings).", &["local", "api"], "local"), "cut": bool_prop("Also cut the moments now.", false),
            "model": enum_prop("Whisper model for the transcription.", &["fast", "balanced", "precise"], "balanced") }), &["files"]), t_highlights),
    tool!("media_cut_silence", "Cortar silêncios", "Remove the pauses from videos and audios (jump cut): stretches quieter than threshold_db for at least min_pause seconds are cut, keeping padding seconds around the speech. Re-encodes; saves <name>_sem_pausas.",
        schema(json!({ "files": files_prop("videos or audios"), "threshold_db": num_prop("Volume limit in dB below which it counts as silence (default -35; use -30 with background noise)."),
            "min_pause": num_prop("Shortest pause to cut, in seconds (default 0.6)."), "padding": num_prop("Seconds kept before and after the speech (default 0.15).") }), &["files"]), t_cut_silence),
    tool!("image_restore", "Restaurar foto", "Restore old or blurry photos with a local AI: each face is aligned and restored by GFPGAN 1.4 (340 MB, downloaded on first use) and pasted back; with upscale = true the whole photo is first enlarged 2x by Real-ESRGAN. Saves <name>_restaurada.png.",
        schema(json!({ "files": files_prop("images"), "strength": enum_prop("How much of the restored face is used.", &["light", "normal", "strong"], "normal"), "upscale": bool_prop("Enlarge the whole photo 2x first.", true) }), &["files"]), t_restore),
    tool!("image_colorize", "Colorir foto", "Colorize black and white photos with a local AI (DDColor, 206 MB, downloaded on first use): the colors come from the model and the brightness and details stay the original ones at full resolution. Saves <name>_colorida.",
        schema(json!({ "files": files_prop("images") }), &["files"]), t_colorize),
    tool!("image_icons", "Ícones e favicon", "Make icons from an image: an .ico with 16-256 px (kind = ico, saved next to the image) or the full website pack in a folder (kind = web: favicon.ico, PNGs 16-512, apple-touch-icon, site.webmanifest and the <head> lines).",
        schema(json!({ "files": files_prop("images"), "kind": enum_prop("ico or web.", &["ico", "web"], "ico"),
            "shape": enum_prop("Non-square images: fit (transparent borders) or crop (center).", &["fit", "crop"], "fit") }), &["files"]), t_image_icons),
    tool!("video_merge", "Juntar vídeos", "Join videos one after another (in the given order) into one MP4.",
        schema(json!({ "files": files_prop("videos, in order"), "precise": bool_prop("Re-encode so different videos match.", true) }), &["files"]), t_video_merge),
    tool!("video_speed", "Velocidade", "Speed up or slow down videos/audios (0.25x to 4x).",
        schema(json!({ "files": files_prop("videos or audios"), "factor": num_prop("Speed factor, e.g. 2 = twice as fast, 0.5 = half."),
            "keep_audio": bool_prop("Keep (and adjust) the audio.", true) }), &["files", "factor"]), t_speed),
    tool!("video_remove_audio", "Remover áudio", "Remove the audio track of videos (no re-encoding).",
        schema(json!({ "files": files_prop("videos") }), &["files"]), t_remove_audio),
    tool!("video_extract_frames", "Extrair frames", "Save frames of videos as images, one every N seconds.",
        schema(json!({ "files": files_prop("videos"), "every_seconds": num_prop("Interval between frames in seconds (default 1)."),
            "format": enum_prop("Image format.", &["jpg", "png"], "jpg") }), &["files"]), t_frames),
    tool!("video_to_gif", "Vídeo para GIF", "Make an animated GIF from a part of videos.",
        schema(json!({ "files": files_prop("videos"), "start": str_prop("Start (seconds or mm:ss)."), "duration": num_prop("Length in seconds (default 5)."),
            "width": int_prop("Width in px.", 64, 1920, 480), "fps": int_prop("Frames per second.", 1, 50, 12) }), &["files"]), t_gif),
    tool!("video_transform", "Girar e recortar vídeo", "Rotate/mirror videos and crop to 9:16, 1:1, 4:5 or 16:9.",
        schema(json!({ "files": files_prop("videos"), "rotate": int_prop("Clockwise degrees: 0, 90, 180, 270.", 0, 270, 0),
            "flip_horizontal": bool_prop("Mirror.", false), "aspect": enum_prop("Crop.", &names(VASPECTS), "original") }), &["files"]), t_video_transform),
    tool!("video_burn_subtitles", "Legendas no vídeo", "Burn subtitles (.srt/.ass/.vtt) into videos. Without \"subtitle\", uses a subtitle file with the same name as the video.",
        schema(json!({ "files": files_prop("videos"), "subtitle": str_prop("Subtitle file path (optional)."),
            "size": enum_prop("Text size.", &["small", "medium", "large"], "medium"), "position": enum_prop("Position.", &["bottom", "top"], "bottom") }), &["files"]), t_burn_subs),
    tool!("video_add_music", "Música de fundo", "Add background music to videos (mixed or replacing the original audio).",
        schema(json!({ "files": files_prop("videos"), "music": str_prop("Music file path. In a flow it may be left empty: an audio file linked into the node is used."), "replace_audio": bool_prop("Replace the original audio.", false),
            "volume": int_prop("Music volume in percent.", 0, 200, 30), "loop": bool_prop("Repeat the music until the end of the video.", true) }), &["files", "music"]), t_add_music),
    tool!("audio_convert", "Converter áudio", "Convert audios (or the audio of videos) to MP3, WAV, FLAC, OGG, M4A or OPUS.",
        schema(json!({ "files": files_prop("audios or videos"), "format": enum_prop("Target format.", &names(AFMTS), "mp3"),
            "quality": enum_prop("Quality.", &["high", "medium", "low"], "high") }), &["files", "format"]), t_audio_convert),
    tool!("audio_merge", "Juntar áudios", "Join audios one after another into one file.",
        schema(json!({ "files": files_prop("audios, in order"), "format": enum_prop("Output format.", &names(AFMTS), "mp3") }), &["files"]), t_audio_merge),
    tool!("audio_normalize", "Normalizar volume", "Normalize loudness (EBU R128) so files have the same volume.",
        schema(json!({ "files": files_prop("audios or videos"), "lufs": int_prop("Target loudness (-14 streaming, -16 podcast, -23 TV).", -30, -5, -14) }), &["files"]), t_normalize),
    tool!("audio_denoise", "Remover ruído", "Remove background noise (hiss, fan, street, keyboard) from voice recordings in audios and videos. medium/strong use the RNNoise neural network, offline.",
        schema(json!({ "files": files_prop("audios or videos"), "strength": enum_prop("light (only hiss), medium (AI, recommended for voice) or strong.", &["light", "medium", "strong"], "medium") }), &["files"]), t_denoise),
    tool!("watermark", "Marca d'água", "Add a text or logo watermark to images, videos and PDFs in batch (PDF pages keep their quality; videos are re-encoded, audio copied).",
        schema(json!({ "files": files_prop("images, videos or PDFs"), "text": str_prop("Watermark text (or use logo)."), "logo": str_prop("Logo image path (PNG with transparency works best)."),
            "color": str_prop("Text color: \"#RRGGBB\" or white, black, yellow, red, green, blue."),
            "position": enum_prop("Where it goes; diagonal crosses the middle.", &["top_left", "top", "top_right", "left", "center", "right", "bottom_left", "bottom", "bottom_right", "diagonal"], "bottom_right"),
            "opacity": int_prop("Opacity, 0-100.", 0, 100, 70), "size": num_prop("Text: letter height in % of the shorter side (default 5). Logo: width in % of the width (default 18)."),
            "margin": num_prop("Distance from the edge in % of the shorter side (default 3).") }), &["files"]), t_watermark),
    tool!("subtitle_translate", "Traduzir legendas e dublar", "Translate subtitles (.srt/.vtt, or videos/audios, which are transcribed first) with a local language model (Qwen 3.5 2B, 1.3 GB, offline) and optionally dub them with a local voice (Piper): each line is spoken at its subtitle time (sped up when needed) and mixed into the video (original audio kept low) or saved as MP3.",
        schema(json!({ "files": files_prop("subtitles, videos or audios"),
            "to": enum_prop("Target language (\"none\" = keep the text, only dub).", &["none", "pt", "en", "es", "fr", "de", "it", "ru", "ja", "zh", "ko", "ar", "hi"], "none"),
            "dub": bool_prop("Also create the dubbed audio/video.", false),
            "voice": str_prop("Voice id for dubbing (default: the first voice of the target language)."),
            "video": str_prop("Video to receive the dubbing (default: the file itself, or a video with the same name next to the subtitle)."),
            "original_volume": int_prop("Volume of the original audio under the dubbing, 0-100.", 0, 100, 20) }), &["files"]), t_subtitle_translate),
    tool!("pdf_tables", "Tabelas do PDF para Excel", "Extract tables from PDFs (digital or scanned; pages are read with the Windows OCR) to an Excel .xlsx (one sheet per page; numbers like 1.234,56 or 1,234.56 become numbers) or a CSV separated by semicolons.",
        schema(json!({ "files": files_prop("PDFs"), "format": enum_prop("Output.", &["xlsx", "csv"], "xlsx"),
            "only_tables": bool_prop("Only rows with 2+ cells (false: the whole page in columns).", true),
            "language": str_prop("OCR language tag like \"pt-BR\" (default: the Windows languages).") }), &["files"]), t_pdf_tables),
    tool!("image_hide_faces", "Desfocar rostos", "Find faces in photos and videos with a local AI (YuNet, offline) and blur, pixelate or cover them with a black bar, for privacy. Videos are processed frame by frame (audio copied).",
        schema(json!({ "files": files_prop("images or videos"), "style": enum_prop("How to hide each face.", &["blur", "pixelate", "black"], "blur"),
            "sensitivity": int_prop("Minimum detection confidence in % (lower finds more faces, with more false alarms).", 20, 95, 60) }), &["files"]), t_hide_faces),
    tool!("audio_enhance_voice", "Melhorar voz", "Make voice recordings sound like a podcast in one step (audios and videos): optional AI noise removal (RNNoise), low-cut, de-mud and presence EQ, de-esser, compressor and loudness normalization.",
        schema(json!({ "files": files_prop("audios or videos"), "loudness": enum_prop("Target loudness: podcast (-16 LUFS) or streaming (-14 LUFS, YouTube/Reels).", &["podcast", "streaming"], "podcast"),
            "denoise": bool_prop("Also remove background noise with AI.", true) }), &["files"]), t_voice),
    tool!("audio_compress", "Comprimir áudio", "Make audio files smaller (MP3/AAC/OPUS at a bitrate, optional mono).",
        schema(json!({ "files": files_prop("audios"), "codec": enum_prop("Codec.", &["mp3", "aac", "opus"], "mp3"), "kbps": int_prop("Bitrate.", 16, 320, 96),
            "mono": bool_prop("Convert to mono.", false) }), &["files"]), t_audio_compress),
    tool!("audio_separate", "Separar voz e instrumental", "Split songs into vocals and instrumental with a local AI model (UVR MDX-Net). The model (67 MB) is downloaded on first use.",
        schema(json!({ "files": files_prop("songs (audio or video)"), "stems": enum_prop("What to save.", &["both", "vocals", "instrumental"], "both"),
            "format": enum_prop("Output format.", &["wav", "mp3", "flac"], "wav") }), &["files"]), t_separate),
    tool!("transcribe", "Transcrever / legendar", "Transcribe speech in audios/videos to text and subtitles (TXT, SRT, VTT) with Whisper, offline. The model is downloaded on first use. Returns the text.",
        schema(json!({ "files": files_prop("audios or videos"), "model": enum_prop("fast (82 MB), balanced (264 MB) or accurate (574 MB).", &["fast", "balanced", "accurate"], "fast"),
            "language": str_prop("Spoken language code like \"pt\", \"en\" or \"auto\" (default)."),
            "translate_to_english": bool_prop("Translate the speech to English.", false),
            "formats": json!({ "type": "array", "items": { "type": "string", "enum": ["txt", "srt", "vtt"] }, "description": "Files to create (default txt and srt)." }) }), &["files"]), t_transcribe),
    tool!("pdf_merge", "Juntar PDFs", "Join PDFs (in the given order) into one.",
        schema(json!({ "files": files_prop("PDFs, in order"), "output": str_prop("Full output path (optional)."), "name": str_prop("File name without extension (optional).") }), &["files"]), t_pdf_merge),
    tool!("pdf_split", "Dividir PDF", "Extract pages (e.g. \"1-3, 7, 10-\") into a new PDF, or save every page as its own PDF when \"pages\" is empty.",
        schema(json!({ "files": files_prop("PDFs"), "pages": str_prop("Page ranges like \"1-3, 7\". Empty = one PDF per page.") }), &["files"]), t_pdf_split),
    tool!("text_to_speech", "Texto para voz", "Read text aloud with a natural local voice (Piper, offline; ~63 MB per voice, downloaded on first use) and save MP3/WAV. Give \"text\" or text/subtitle files (.txt, .md, .srt, .vtt).",
        json!({ "type": "object", "properties": {
            "text": str_prop("Text to read (instead of files)."), "files": files_prop("text or subtitle files"),
            "voice": enum_prop("Voice id (default: the first one of \"language\").", &crate::tts::all_voices().iter().map(|v| v.id()).collect::<Vec<_>>(), "pf_dora"),
            "language": str_prop("Language code to pick a default voice: pt, en, es, fr, de, it."),
            "speed": num_prop("Speech speed, 0.5 to 2 (1 = normal)."), "format": enum_prop("Output format.", &["mp3", "wav"], "mp3"),
            "output": str_prop("Output file (with \"text\")."), "out_dir": str_prop("Output folder (default: Music, or next to each file).") } }), t_tts),
    tool!("image_generate", "Gerar imagem", "Create images from a text description on this PC (stable-diffusion.cpp on the GPU via Vulkan). Models (downloaded on first use): fast = DreamShaper 8 LCM (2.1 GB, 512 px, quickest), sdxl = DreamShaper XL Lightning (6.9 GB, 1024 px), z_image = Z-Image Turbo (6.7 GB, best quality, follows long prompts and writes text in the image; 768 px with quality fast, 1024 px with better; slowest: minutes per image on a mid-range GPU). auto = the best one already downloaded. Write the prompt in English, or set translate to use the configured AI.",
        json!({ "type": "object", "properties": {
            "prompt": str_prop("What the image shows (English works best)."), "negative": str_prop("What to avoid (optional; ignored by z_image)."),
            "model": enum_prop("Image model.", &["auto", "fast", "sdxl", "z_image"], "auto"),
            "shape": enum_prop("square, portrait or landscape (512 px models: 512×512, 512×768, 768×512; the others: 1024×1024, 832×1216, 1216×832).", &["square", "portrait", "landscape"], "square"),
            "quality": enum_prop("fast (4 steps) or better (8 steps, slower).", &["fast", "better"], "fast"),
            "count": int_prop("How many images.", 1, 8, 1), "seed": num_prop("Seed to repeat a result (default random)."),
            "translate": bool_prop("Translate the prompt to English with the AI configured in Settings.", false),
            "out_dir": str_prop("Folder (default: Pictures\\Conver).") }, "required": ["prompt"] }), t_image_generate),
    tool!("image_edit", "Editar imagem", "Edit images with a local AI (GPU via Vulkan). how = instruction: write what to change (\"make it night\", \"change the shirt to blue\"), FLUX.2 klein 4B (2.8 GB downloaded on first use); how = paint: repaint only the white area of \"mask\" with the prompt; how = vary: a new similar version (strength 0.1-0.95). paint and vary use the image generation models (model). Minutes per image on a mid-range GPU.",
        schema(json!({ "files": files_prop("images"), "prompt": str_prop("What to change (English works best)."),
            "how": enum_prop("How to edit.", &["instruction", "paint", "vary"], "instruction"),
            "mask": str_prop("For how = paint: mask image, white = area to repaint."),
            "strength": num_prop("For how = vary: how much it changes, 0.1 to 0.95 (default 0.7)."),
            "model": enum_prop("Model for paint and vary.", &["auto", "fast", "sdxl", "z_image"], "auto"),
            "quality": enum_prop("fast or better (larger, slower).", &["fast", "better"], "fast"),
            "count": int_prop("Versions per image.", 1, 4, 1), "seed": num_prop("Seed to repeat a result (default random)."),
            "translate": bool_prop("Translate the prompt to English with the AI configured in Settings.", false) }), &["files", "prompt"]), t_image_edit),
    tool!("image_erase", "Apagar objeto", "Erase objects, people, text or watermarks from images with a local AI (LaMa inpainting, 208 MB downloaded on first use): the area is filled with what would be behind it. Give rectangles in \"regions\" or a mask image.",
        schema(json!({ "files": files_prop("images"), "regions": json!({ "type": "array", "items": { "type": "array", "items": { "type": "integer" } }, "description": "Rectangles to erase, each [x, y, width, height] in image pixels." }),
            "mask": str_prop("Mask image path (white = erase), instead of regions.") }), &["files"]), t_image_erase),
    tool!("video_captions", "Legendas", "Burn captions into videos, animated word by word (Reels/TikTok style) or as plain lines. Whisper finds when each word is spoken (offline), or the text comes from a .srt/.vtt given in files (same name as the video) or in subtitle_file, so a corrected subtitle can be used. Start from a preset and override any detail: font, size, colors, outline, shadow, background band, position.",
        schema(json!({ "files": files_prop("videos (and optionally their .srt/.vtt subtitles)"),
            "preset": enum_prop("Starting style: reels (spoken word changes color), box (colored box behind the word), word (one big word at a time), reveal (words appear as spoken), classic (plain lines), band (plain lines on a dark band).", CAPTION_PRESETS, "reels"),
            "animated": bool_prop("Highlight word by word (false: plain lines). Default comes from the preset.", true),
            "effect": enum_prop("When animated: color (spoken word changes color), box (box behind it) or reveal (words appear as spoken).", &["color", "box", "reveal"], "color"),
            "pop": bool_prop("Small pop when each word starts.", true),
            "font": str_prop("Font installed in Windows, e.g. \"Segoe UI Black\", \"Arial\", \"Impact\"."),
            "font_size": num_prop("Font size in % of the video height (vertical videos: of 16/9 of the width). Reels preset: 6.2."),
            "bold": bool_prop("Bold.", true), "italic": bool_prop("Italic.", false), "uppercase": bool_prop("Uppercase text.", true),
            "words_per_line": int_prop("Words shown together.", 1, 12, 3),
            "text_color": str_prop("Text color: \"#RRGGBB\" or white, yellow, green, red, blue, black."),
            "highlight_color": str_prop("Color of the spoken word (or of its box)."),
            "outline_color": str_prop("Outline color."), "outline": num_prop("Outline thickness in % of the font size (0-40)."),
            "shadow": num_prop("Shadow distance in % of the font size (0-40)."),
            "background_color": str_prop("Band behind the text (\"#RRGGBB\"), or \"none\"."), "background_opacity": int_prop("Band opacity, 0-100.", 0, 100, 65),
            "position": enum_prop("Quick vertical position (x/y override it).", &["bottom", "middle", "top"], "bottom"),
            "x": num_prop("Horizontal center of the captions in % of the width (50 = middle)."),
            "y": num_prop("Vertical center of the captions in % of the height (80 = lower part)."),
            "subtitle_file": str_prop("A .srt/.vtt with the text to use instead of transcribing (for one video)."),
            "model": enum_prop("Whisper model: fast, balanced or accurate.", &["fast", "balanced", "accurate"], "fast"),
            "language": str_prop("Spoken language code like \"pt\" or \"auto\" (default)."),
            "keep_ass": bool_prop("Also keep the .ass subtitle file next to the video.", false) }), &["files"]), t_captions),
    tool!("classify", "Classificar com IA local", "Classify files among the options you give, offline, with local AIs: images and video frames (SigLIP 2), sounds of audios/videos (CLAP: speech, music, silence, applause…) and texts of .txt/.srt/.md/PDF files (local language model). Options can be in Portuguese, English and 100+ languages. Returns, for each file, the chosen option (or null below min_confidence), its confidence and the probability of every option (in %, adding up to 100). With sort_into_folders, copies each file into out_dir/<option>/ (\"incerto\" for the uncertain ones; default out_dir: a \"Classificadas\" folder next to the files).",
        schema(json!({ "files": files_prop("images or videos"),
            "options": json!({ "type": ["array", "string"], "items": { "type": "string" }, "description": "The options (at least 2): a list, or a text with one per line or separated by commas." }),
            "min_confidence": num_prop("Minimum confidence in % (0-100) for the best option (default 50)."),
            "sort_into_folders": bool_prop("Copy each file into a folder named after its option.", false),
            "look_at": enum_prop("What to judge: auto (by file type), image, sound or text.", &["auto", "image", "sound", "text"], "auto") }), &["files", "options"]), t_classify),
    tool!("pdf_organize", "Organizar páginas", "Reorder, rotate and delete PDF pages. \"order\" lists the pages of the new PDF (e.g. \"3, 1, 2, 5-8\"; pages left out are deleted, a page may repeat); \"rotate\" maps original page numbers to extra degrees (e.g. {\"2\": 90}).",
        schema(json!({ "files": files_prop("PDF (only the first is used)"), "order": str_prop("New page order, e.g. \"3, 1, 2-5\" (default: all, unchanged)."),
            "rotate": json!({ "type": "object", "description": "Extra rotation per original page number, e.g. {\"1\": 90, \"4\": 180}." }) }), &["files"]), t_pdf_organize),
    tool!("pdf_compress", "Comprimir PDF", "Make PDFs smaller by recompressing the images inside them.",
        schema(json!({ "files": files_prop("PDFs"), "level": enum_prop("Compression level.", &["light", "medium", "strong"], "medium") }), &["files"]), t_pdf_compress),
    tool!("pdf_to_images", "PDF para imagens", "Save PDF pages as PNG or JPG images (rendered by Windows).",
        schema(json!({ "files": files_prop("PDFs"), "format": enum_prop("Image format.", &["png", "jpg"], "png"), "dpi": int_prop("Resolution.", 36, 600, 150),
            "pages": str_prop("Page ranges (default all)."), "password": str_prop("Password, if the PDF is protected.") }), &["files"]), t_pdf_images),
    tool!("pdf_protect", "Proteger PDF com senha", "Protect PDFs with a password (AES-128, opens in every PDF reader).",
        schema(json!({ "files": files_prop("PDFs"), "password": str_prop("Password needed to open."), "owner_password": str_prop("Owner password (optional)."),
            "allow_print": bool_prop("Allow printing.", true), "allow_copy": bool_prop("Allow copying text.", false) }), &["files", "password"]), t_pdf_protect),
    tool!("pdf_unlock", "Tirar senha do PDF", "Remove the password of PDFs you know the password of.",
        schema(json!({ "files": files_prop("PDFs"), "password": str_prop("Current password.") }), &["files", "password"]), t_pdf_unlock),
    tool!("pdf_ocr", "PDF pesquisável (OCR)", "Make scanned PDFs searchable: adds an invisible text layer recognized by Windows OCR.",
        schema(json!({ "files": files_prop("PDFs"), "language": str_prop("OCR language tag like \"pt-BR\" (default: user languages)."),
            "skip_pages_with_text": bool_prop("Skip pages that already have text.", true) }), &["files"]), t_pdf_ocr),
    tool!("download", "Download", "Download videos (MP4) or music (MP3) from YouTube, YouTube Music, TikTok, Instagram, X and hundreds of sites (yt-dlp). Only for content you have the right to download.",
        json!({ "type": "object", "properties": { "urls": json!({ "type": "array", "items": { "type": "string" }, "description": "Links." }),
            "kind": enum_prop("mp4 (video), mp3 (audio), subtitles (only one subtitle file, see subtitle_lang) or thumbnail (only the cover image), the last two without downloading the video.", &["mp4", "mp3", "subtitles", "thumbnail"], "mp4"),
            "subtitle_lang": str_prop("For kind=subtitles: \"original\" (default: the spoken language, the author's subtitle or else the automatic one), a language code (\"pt\", \"en\"; uses YouTube's automatic translation if the video has no such subtitle) or an id from subtitles_list (\"pt-BR\", \"auto:en\", \"tr:es\"). Automatic captions are rebuilt without the repeated lines."),
            "subtitle_format": enum_prop("For kind=subtitles: srt (with timings), txt (plain text) or vtt.", &["srt", "txt", "vtt"], "srt"),
            "quality": str_prop("mp4: best, 1080p, 720p, 480p, 360p. mp3: 320, 192, 128."), "playlist": bool_prop("Download the whole playlist.", false),
            "subtitles": bool_prop("Also save the subtitle in the original language (.srt).", false), "cover": bool_prop("Also save the thumbnail.", false),
            "browser_cookies": str_prop("Browser to take the login from (chrome, edge, firefox) for sites that need an account."),
            "out_dir": str_prop("Folder (default: Downloads).") }, "required": ["urls"] }), t_download),
    tool!("subtitles_list", "Idiomas da legenda", "List the subtitle languages of a video link (the author's, the automatic one in the spoken language and YouTube's automatic translations), with the ids to pass to download as subtitle_lang.",
        json!({ "type": "object", "properties": { "url": str_prop("Video link."), "browser_cookies": str_prop("Browser to take the login from, for sites that need an account.") }, "required": ["url"] }), t_subtitles_list),
    tool!("file_info", "Informações do arquivo", "Show details of files: resolution, duration, codecs, camera, GPS, pages…",
        schema(json!({ "files": files_prop("files") }), &["files"]), t_info),
    tool!("screen_record", "Gravar a tela", "Record the screen (whole desktop, one monitor, one window or a region) to MP4 for a number of seconds, optionally with a microphone, at a chosen quality and maximum resolution.",
        json!({ "type": "object", "properties": { "seconds": num_prop("Duration in seconds."), "window": str_prop("Exact title of a window to record (see list_devices)."),
            "region": json!({ "type": "object", "properties": { "x": { "type": "integer" }, "y": { "type": "integer" }, "width": { "type": "integer" }, "height": { "type": "integer" } }, "description": "Screen region." }),
            "monitor": int_prop("Record only this monitor (1 = primary; see list_devices).", 1, 16, 1),
            "quality": enum_prop("Video quality: high (bigger file), medium or low (smaller file).", &["high", "medium", "low"], "medium"),
            "resolution": enum_prop("Maximum resolution (keeps the aspect ratio).", &["original", "1080p", "720p"], "original"),
            "fps": int_prop("Frames per second.", 5, 60, 30), "microphone": str_prop("Microphone name (see list_devices)."),
            "show_cursor": bool_prop("Show the mouse pointer.", true), "output": str_prop("Output MP4 path (default: Videos folder)."), "out_dir": str_prop("Output folder.") },
            "required": ["seconds"] }), t_screen_record),
    tool!("list_devices", "Microfones e janelas", "List microphones, visible window titles and monitors (for screen_record).",
        json!({ "type": "object", "properties": {} }), t_list_devices),
    tool!("preset_list", "Listar predefinições", "List the saved presets (favorite settings) and what tool/arguments each one uses.",
        json!({ "type": "object", "properties": {} }), t_preset_list),
    tool!("preset_run", "Usar predefinição", "Run a saved preset on files. Extra arguments override the preset's.",
        json!({ "type": "object", "properties": { "name": str_prop("Preset name."), "files": files_prop("input files"), "out_dir": str_prop("Output folder.") },
            "required": ["name"] }), t_preset_run),
    tool!("flow_list", "Listar fluxos", "List the automation flows (node graphs) saved in Conver.",
        json!({ "type": "object", "properties": {} }), t_flow_list),
    tool!("flow_get", "Ver fluxo", "Get a flow as JSON (nodes, their args and positions, links), to inspect or edit it with flow_save.",
        json!({ "type": "object", "properties": { "name": str_prop("Flow name.") }, "required": ["name"] }), t_flow_get),
    tool!("flow_node_types", "Tipos de node", "Describe every node kind a flow can use (inputs/outputs, tools with their args, AI steps, filters) plus an example flow. Read this before flow_save.",
        json!({ "type": "object", "properties": {} }), t_flow_node_types),
    tool!("flow_save", "Salvar fluxo", "Create or replace (by name) an automation flow. It is validated (kinds, tool names, links, no cycles) and shows up in the app's Automation screen.",
        json!({ "type": "object", "properties": { "flow": json!({ "type": "object", "description": "The flow: {name, description, nodes: [{id, kind, title, args, pos: [x, y]}], links: [{from, port, to}], trigger}. Optional trigger runs it by itself: {\"folder\": path watched while Conver is open (new files become the input), \"time\": \"HH:MM\" daily via Windows Task Scheduler (works with Conver closed), \"days\": [0-6, 0 = Sunday; empty = every day], \"notify\": true for a Windows notification}." }),
            "rename_from": str_prop("Old name, when renaming an existing flow.") }, "required": ["flow"] }), t_flow_save),
    tool!("flow_delete", "Apagar fluxo", "Delete a saved flow.",
        json!({ "type": "object", "properties": { "name": str_prop("Flow name.") }, "required": ["name"] }), t_flow_delete),
    tool!("flow_history", "Histórico do fluxo", "The last runs of a flow (newest first): when, how long, input files, number of outputs, failed nodes and the input files that failed somewhere (retry them with flow_run retry_failed).",
        json!({ "type": "object", "properties": { "name": str_prop("Flow name."), "limit": int_prop("How many runs.", 1, 15, 10) }, "required": ["name"] }), t_flow_history),
    tool!("flow_run", "Executar fluxo", "Run a saved flow. \"files\" replace the files saved in its input nodes; \"texts\" are extra texts for them; retry_failed runs again only the input files that failed in the last run. Returns what each node did, the final files/texts and failed_inputs.",
        json!({ "type": "object", "properties": { "name": str_prop("Flow name."), "files": files_prop("input files"),
            "retry_failed": bool_prop("Use as input only the files that failed in the last run.", false),
            "notify": bool_prop("Show a Windows notification when it finishes.", false),
            "texts": json!({ "type": "array", "items": { "type": "string" }, "description": "Extra input texts (e.g. links)." }),
            "out_dir": str_prop("Folder for output nodes that have no folder set.") }, "required": ["name"] }), t_flow_run),
    tool!("image_compose", "Montar imagem (editor)", "Build an image (thumbnail, cover, post) with the Conver image editor from a JSON description and export it (JPG/PNG/WEBP, optionally under max_mb) and/or save an editable .conver project that opens in the editor. Start blank (width/height/background) or from a saved template (see editor_project_info) whose layers can be swapped by name with \"replace\": {\"Layer name\": \"new text\" or \"C:/new/photo.png\" or {\"file\": ..., \"time\": 12.5, \"height\": 540}} (images keep the slot's height and bottom edge). \"layers\" adds layers on top, in order: {\"type\": \"image\", \"file\": image or video (with \"time\" in seconds for a frame), \"trim\": true crops transparent margins, \"fade_bottom\": 0.16 fades the bottom 16%, \"height\" or \"width\" (px, keeps aspect), \"x\"/\"y\" center or \"left\"/\"right\"/\"top\"/\"bottom\" edges, \"flip\", \"rotate\", \"opacity\" 0-100}; {\"type\": \"text\", \"text\" (\\n for line breaks), \"font\" (installed family name, e.g. \"Mosk Ultra-Bold 900\"), \"size\" px, \"bold\", \"color\", \"align\" left/center/right, \"box\": [x, y, width, height] from the top-left, \"fit\": true picks the size so the longest line fills the box width (and fits its height), \"line_height\" multiplier, \"highlights\": [{\"text\": \"WORD\", \"color\": \"#ffd400\"}] colors every occurrence}; {\"type\": \"rect\"|\"ellipse\", \"color\", \"stroke\": {\"color\", \"width\"}, \"radius\", size/position like images}. Any layer may have \"shadow\": {\"color\", \"opacity\" 0-100, \"dx\", \"dy\", \"blur\"}, \"outline\": {\"color\", \"width\"}, \"glow\": {\"color\", \"opacity\", \"size\"}, \"blur\". Colors are \"#rrggbb\" or \"#rrggbbaa\". Returns the files, the layer names and the seconds it took.",
        json!({ "type": "object", "properties": {
            "template": str_prop("Saved template name or a .conver file to start from (optional)."),
            "width": num_prop("Canvas width in px when not using a template (default 1280)."),
            "height": num_prop("Canvas height in px when not using a template (default 720)."),
            "background": str_prop("Canvas color \"#rrggbb\" or \"transparent\" (default black)."),
            "replace": json!({ "type": "object", "description": "Template layers to swap, by layer name: a new text, an image/video file, or {file, time, height, text, highlights, shadow, glow...}." }),
            "layers": json!({ "type": "array", "items": { "type": "object" }, "description": "Layers to add on top, bottom first (see the tool description for the fields)." }),
            "out": str_prop("Output image (.jpg, .png or .webp)."),
            "project": str_prop("Also save the editable project here (.conver)."),
            "max_mb": num_prop("Keep the exported file under this size in MB (JPG/WEBP lower the quality, then the size; YouTube thumbnails: 2).") }, "required": [] }), t_image_compose),
    tool!("video_compose", "Montar vídeo (editor)", "Build a video with the Conver video editor from a JSON description, export it (MP4, MP3 or GIF, GPU-accelerated when available; projects made only of cuts of one H.264 video are copied without re-encoding) and/or save an editable .cvid project that opens in the editor. Start blank (width/height/fps/background; default 1920x1080 30 fps) or from a saved template (see video_project_info) or from \"project_json\" (a full project as saved in .cvid). \"clips\" is the main magnetic track, in order: {\"file\" (video or image), \"start\"/\"end\" seconds in the file (images: \"duration\"), \"speed\" (0.25-4), \"volume\" % (100 = as is), \"mute\", \"fade_in\"/\"fade_out\" s, \"fit\": \"fill\" (default) or \"contain\", \"color\": {\"brightness\"/\"contrast\"/\"saturation\" -1..1, \"look\": bw|sepia|warm|cold|vivid|faded}, \"transition\": {\"type\": dissolve|blur|black|white|slide_left|slide_right|push|zoom|whip|zoom_blur|spin|light_flash|glitch, \"duration\"} (entering this clip from the previous one; they overlap), \"zoom\": [{\"t\" seconds from the clip start on the timeline, \"zoom\" 1-8, \"x\"/\"y\" center 0-1 of the source frame, \"ease\": smooth|linear|hold}] keyframes for dynamic zooms and reframing}. \"texts\": [{\"text\" (*word* uses the accent color), \"start\", \"duration\", \"x\"/\"y\" center px, \"width\" px, \"size\" px, \"font\", \"bold\", \"color\", \"accent\", \"style\": one of Título, Destaque amarelo, Legenda, Neon, Simples, Escuro, \"anim_in\"/\"anim_out\": fade|up|slide|grow, \"opacity\" %}]. \"overlays\": [{\"file\" image/video/.conver, \"start\", \"duration\", \"x\"/\"y\" center, \"width\"/\"height\" px, \"from\" (video start in the file), \"volume\" %, \"opacity\", \"anim_in\"/\"anim_out\"}]. \"effects\": [{\"type\": punch_zoom|slow_zoom|shake|beat|handheld|magnifier|spotlight|blur_area|arrow|circle|highlighter|vignette|grain|glow|light_leak|blur|cinema_bars|glitch|rgb_split|vhs|old_tv, \"start\"/\"duration\" on the timeline, \"strength\" 0-100, \"ease_in\"/\"ease_out\" s, \"x\"/\"y\" 0-1 of the screen (zoom point, area center or arrow tip), \"w\"/\"h\" 0-1 (area size; arrow: tail offset from the tip; the magnifier uses only h), \"color\" #rrggbb (arrow, circle, highlighter), \"bpm\" (beat), \"alt\" (slow_zoom: zoom out; spotlight and blur_area: rectangle instead of ellipse), \"adjust\": {\"<id>\": number} fine settings of each effect (call video_project_info without a file to list them; for options use the index)}]: they change only the main track, not texts or overlays. Sound effects go in the same list: echo|hall|cave|muffled|underwater|deep_voice|high_voice|robot|phone|old_radio|megaphone (\"alt\": false = only the voice of the video, true = all the audio). \"audio\": [{\"file\", \"start\" on the timeline, \"from\"/\"to\" in the file, \"volume\" %, \"fade_in\"/\"fade_out\", \"duck\" (default true: lowers under speech)}]. \"markers\": [{\"time\", \"end\", \"name\"}]. \"out\": output file (.mp4/.mp3/.gif), \"quality\": high|medium|light, \"gpu\" (default true), \"range\": [start, end] to export only part, \"project\": .cvid path to save. Returns the files, duration and seconds taken.",
        json!({ "type": "object", "properties": {
            "clips": { "type": "array", "items": { "type": "object" }, "description": "Main track clips, in order." },
            "texts": { "type": "array", "items": { "type": "object" } },
            "overlays": { "type": "array", "items": { "type": "object" } },
            "effects": { "type": "array", "items": { "type": "object" } },
            "audio": { "type": "array", "items": { "type": "object" } },
            "markers": { "type": "array", "items": { "type": "object" } },
            "width": num_prop("Video width in px (default 1920; the first video sets it only in the editor screen)."),
            "height": num_prop("Video height in px (default 1080)."),
            "fps": num_prop("Frames per second (default 30)."),
            "background": str_prop("Background color #rrggbb (bars and empty time)."),
            "template": str_prop("Saved video template name or .cvid file to start from."),
            "project_json": { "type": "object", "description": "A full project as saved in a .cvid file." },
            "out": str_prop("Output file: .mp4, .mp3 or .gif."),
            "quality": str_prop("high (default), medium or light."),
            "gpu": bool_prop("Use the graphics card to encode when available.", true),
            "range": { "type": "array", "items": { "type": "number" }, "description": "[start, end] in seconds of the timeline to export only that part." },
            "project": str_prop("Save the editable project here (.cvid).") }, "required": [] }), t_video_compose),
    tool!("video_project_info", "Ver projeto de vídeo", "List the saved video editor templates and, given \"file\" (a template name or a .cvid project), its format, duration, clips (file, position, source range, speed, zoom keyframes, transition), texts/overlays (start, duration, position), audio and markers.",
        json!({ "type": "object", "properties": { "file": str_prop("Template name or .cvid file (optional: without it only the template list is returned).") }, "required": [] }), t_video_project_info),
    tool!("editor_project_info", "Ver projeto do editor", "List the saved image editor templates and, given \"file\" (a template name or a .conver project), its size and layers (name, type, center x/y, width, height, text, font, size), top layer first. Use the names with image_compose \"replace\".",
        json!({ "type": "object", "properties": { "file": str_prop("Template name or .conver file (optional: without it only the template list is returned).") }, "required": [] }), t_editor_project_info),
    tool!("preset_save", "Salvar predefinição", "Save (or replace) a preset: a tool name plus its arguments (without files).",
        json!({ "type": "object", "properties": { "name": str_prop("Preset name."), "tool": str_prop("Tool name, e.g. video_compress."),
            "args": json!({ "type": "object", "description": "Arguments for the tool." }), "description": str_prop("Short description.") },
            "required": ["name", "tool", "args"] }), t_preset_save),
];

pub fn find(name: &str) -> Option<&'static Tool> {
    let n = name.trim().to_lowercase().replace('-', "_");
    // nomes antigos continuam valendo (fluxos e predefinições salvos)
    let n = match n.as_str() {
        "video_animated_captions" => "video_captions".to_string(),
        "image_classify" => "classify".to_string(),
        _ => n,
    };
    TOOLS.iter().find(|t| t.name == n)
}

/// Executa uma ferramenta pelo nome.
pub fn call(name: &str, args: &Value, ctx: &Ctx) -> Result<Value, String> {
    let tool = find(name).ok_or_else(|| format!("ferramenta desconhecida: {name}"))?;
    let empty = Map::new();
    let map = match args {
        Value::Object(m) => m,
        Value::Null => &empty,
        _ => return Err("os argumentos devem ser um objeto JSON.".into()),
    };
    (tool.run)(&Args(map), ctx)
}
