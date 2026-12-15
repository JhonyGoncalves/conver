//! Tela do editor de imagens por camadas: ferramentas à esquerda, a tela no meio (zoom e arrastar a vista),
//! propriedades em cima à direita e camadas embaixo. Sem documento aberto, mostra Abrir imagem / Criar do zero.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::photo::{self, Adjust, Assets, Content, Doc, Fill, Layer, Outline, RenderCache, Shadow, ShapeKind, TextAlign};
use crate::theme::Palette;
use crate::widgets;

const PANEL_W: f32 = 300.0;
/// Bit que separa as miniaturas das máscaras das das camadas.
const MASK_BIT: u64 = 1 << 62;
/// Tamanho da miniatura de cada camada.
const THUMB: Vec2 = vec2(46.0, 34.0);
const TOOLS_W: f32 = 52.0;
/// Lado maior da prévia, em pixels.
const PREVIEW_MAX: f32 = 2048.0;

// i18n: fora
const DEMO_TEXT: &str = "Olha isso!";
// i18n: dentro

/// Depois de descartar as alterações: abrir outro arquivo ou começar de novo.
enum Then {
    Load(PathBuf),
    New,
}

/// Painel de baixo no celular.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sheet {
    Props,
    Layers,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Move,
    Select,
    Retouch,
    Text,
    Shape,
    Brush,
    Eraser,
    Bucket,
    Gradient,
    Picker,
    Crop,
}

const TOOLS: &[(Tool, &str, &str)] = &[
    (Tool::Move, "Mover e transformar", "V"),
    (Tool::Select, "Seleção", "M"),
    (Tool::Text, "Caixa de texto", "T"),
    (Tool::Shape, "Formas", "U"),
    (Tool::Brush, "Pincel", "B"),
    (Tool::Eraser, "Borracha", "E"),
    (Tool::Retouch, "Retoque (desfocar, nitidez, clarear, escurecer)", "R"),
    (Tool::Bucket, "Balde de tinta", "G"),
    (Tool::Gradient, "Degradê", "D"),
    (Tool::Picker, "Conta-gotas", "I"),
    (Tool::Crop, "Cortar e tamanho da tela", "C"),
];

/// Proporção do recorte (largura ÷ altura); `None` = livre; 0 = a da imagem.
const ASPECTS: &[(&str, Option<f32>)] = &[
    ("Livre", None),
    ("Original", Some(0.0)),
    ("1:1", Some(1.0)),
    ("4:5", Some(0.8)),
    ("16:9", Some(16.0 / 9.0)),
    ("9:16", Some(9.0 / 16.0)),
    ("3:2", Some(1.5)),
    ("2:3", Some(2.0 / 3.0)),
];

/// Tamanhos prontos para criar do zero.
const PRESETS: &[(&str, u32, u32)] = &[
    ("Quadrado (Instagram)", 1080, 1080),
    ("Vertical (Stories, Reels, TikTok)", 1080, 1920),
    ("Thumbnail do YouTube", 1280, 720),
    ("Full HD", 1920, 1080),
    ("Folha A4 (300 dpi)", 2480, 3508),
];

const SWATCHES: &[[u8; 4]] = &[
    [255, 255, 255, 255],
    [0, 0, 0, 255],
    [241, 48, 48, 255],
    [255, 149, 0, 255],
    [255, 214, 10, 255],
    [52, 199, 89, 255],
    [0, 122, 255, 255],
    [175, 82, 222, 255],
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum SelKind {
    Rect,
    Ellipse,
    Lasso,
    Wand,
    Object,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LassoKind {
    Free,
    Polygon,
    Magnetic,
}

/// Laço poligonal ou magnético em andamento: os pontos já fixos e o trecho que segue o mouse.
struct Poly {
    points: Vec<[f32; 2]>,
    live: Vec<[f32; 2]>,
    op: photo::SelOp,
    edges: Option<Arc<photo::EdgeMap>>,
    hover: [f32; 2],
}

/// Objeto com IA em andamento: os cliques de somar e de tirar (em pixels da imagem da camada).
struct ObjSession {
    layer: u64,
    pos: Vec<[f32; 2]>,
    neg: Vec<[f32; 2]>,
    base: Option<photo::Selection>,
    op: photo::SelOp,
    sent: usize,
}

/// Trabalhos de IA que voltam de outra thread.
enum AiDone {
    Pixels(u64, tiny_skia::Pixmap),
    Object(u64, Vec<u8>, u32, u32, usize),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AiKind {
    RemoveBg,
    /// Recorte detalhado (BiRefNet): bem mais lento.
    RemoveBgDetailed,
    Upscale,
    Restore,
    Colorize,
}

/// Texto sendo escrito direto na imagem: o cursor e a outra ponta da seleção (letras do texto sem os asteriscos).
struct Inline {
    id: u64,
    cursor: usize,
    anchor: usize,
    /// Quando o cursor mexeu (para piscar a partir dali).
    since: f64,
    /// A caixa acompanha o texto (texto de um clique, numa linha só): cresce para o lado do alinhamento.
    auto_w: bool,
    /// O texto (e as cores) como estavam ao começar, para o Ctrl+Z.
    start: (String, Vec<photo::Span>),
    /// O cursor está no fim de uma linha quebrada (e não no começo da de baixo).
    eol: bool,
}

/// Cores da barrinha de destaque.
const ACCENTS: &[[u8; 4]] = &[[255, 214, 10, 255], [241, 48, 48, 255], [52, 199, 89, 255], [0, 122, 255, 255], [255, 255, 255, 255], [0, 0, 0, 255]];

/// As letras do texto e a cor de cada uma (`None` = a do texto).
pub(crate) fn letters(c: &Content) -> Vec<(char, Option<[u8; 4]>)> {
    let Content::Text { text, accent, spans, .. } = c else { return Vec::new() };
    let (plain, colors) = photo::text_colors(text, *accent, spans);
    plain.chars().zip(colors).collect()
}

/// Grava as letras (e as cores delas) de volta no texto.
pub(crate) fn set_letters(c: &mut Content, cs: &[(char, Option<[u8; 4]>)]) {
    if let Content::Text { text, accent, spans, .. } = c {
        *text = cs.iter().map(|c| c.0).collect();
        *spans = photo::spans_from(&cs.iter().map(|c| c.1).collect::<Vec<_>>());
        *accent = None;
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '\'' || c == '-'
}

/// Juntar camadas: com a de baixo, com a de cima ou as escolhidas.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Merge {
    Down,
    Up,
    Selected,
}

/// O que o menu de uma camada (clique direito ou ⋯) pede.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LayerAct {
    Rename,
    Duplicate,
    Merge(Merge),
    Group,
    Ungroup,
    Lock,
    LockAlpha,
    Pixels,
    Delete,
    /// Corta a sobra transparente em volta da imagem.
    Trim,
}

/// Escolher um quadro de um vídeo: a prévia é tirada numa thread, uma de cada vez.
struct FramePick {
    path: PathBuf,
    duration: f64,
    t: f64,
    /// Tempo da prévia mostrada.
    shown: f64,
    tex: Option<egui::TextureHandle>,
    busy: Arc<std::sync::atomic::AtomicBool>,
    slot: Arc<Mutex<Option<(f64, Result<image::RgbaImage, String>)>>>,
    error: Option<String>,
}

/// Modelos de projeto do usuário: `<nome>.conver` (e uma miniatura `<nome>.png`).
fn templates_dir() -> PathBuf {
    // i18n: fora
    crate::tools::app_dir().join("editor").join("modelos")
    // i18n: dentro
}

pub(crate) fn list_templates() -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(templates_dir())
        .map(|d| d.flatten().map(|e| e.path()).filter(|p| crate::tools::ext_lower(p) == "conver").map(|p| (p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), p)).collect())
        .unwrap_or_default();
    v.sort_by_key(|a| a.0.to_lowercase());
    v
}

/// Um modelo pelo nome (sem diferenciar maiúsculas) ou pelo caminho do arquivo.
pub(crate) fn find_template(name_or_path: &str) -> Option<PathBuf> {
    let p = PathBuf::from(name_or_path);
    if p.is_file() {
        return Some(p);
    }
    list_templates().into_iter().find(|(n, _)| n.eq_ignore_ascii_case(name_or_path.trim())).map(|t| t.1)
}

/// Camadas copiadas (Ctrl+C), para colar neste projeto ou em outro. `seq` é o número da área de transferência do
/// Windows logo depois de copiar: se outra coisa for copiada depois, o Ctrl+V cola essa outra coisa.
struct Clip {
    layers: Vec<Layer>,
    assets: Assets,
    seq: u32,
}

static CLIP: Mutex<Option<Clip>> = Mutex::new(None);

#[cfg(windows)]
fn clipboard_seq() -> u32 {
    // SAFETY: só lê um contador do Windows
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

/// Linux: sem contador, a cópia de camadas vale até a área de transferência ganhar outra imagem ou arquivo
/// (o texto não conta: o próprio egui o põe lá).
#[cfg(not(windows))]
fn clipboard_seq() -> u32 {
    let Ok(mut c) = arboard::Clipboard::new() else { return 0 };
    if let Ok(img) = c.get_image() {
        return (img.width as u32).wrapping_mul(31).wrapping_add(img.height as u32).wrapping_add(img.bytes.len() as u32);
    }
    0
}

/// Cópia de segurança do trabalho aberto (a cada minuto, se mudou), para recuperar se o Conver fechar no meio.
#[derive(Clone)]
struct Recovery {
    when: String,
    source: Option<PathBuf>,
    project: Option<PathBuf>,
}

// i18n: fora
fn recovery_file() -> PathBuf {
    crate::tools::app_dir().join("editor").join("recuperacao.conver")
}

fn recovery_info() -> PathBuf {
    crate::tools::app_dir().join("editor").join("recuperacao.json")
}

/// A cópia de uma sessão anterior, à espera da decisão da pessoa: fica separada para o salvamento automático desta
/// sessão não gravar por cima dela.
fn pending_file() -> PathBuf {
    crate::tools::app_dir().join("editor").join("recuperacao_pendente.conver")
}

fn pending_info() -> PathBuf {
    crate::tools::app_dir().join("editor").join("recuperacao_pendente.json")
}

/// Na primeira vez da sessão: a cópia deixada pela anterior vira a pendente.
fn take_recovery() {
    // as capturas não tocam na recuperação de quem usa o app
    if crate::captura::active() {
        return;
    }
    if recovery_file().is_file() {
        let _ = std::fs::rename(recovery_file(), pending_file());
        let _ = std::fs::rename(recovery_info(), pending_info());
    }
}

fn read_recovery() -> Option<Recovery> {
    if crate::captura::active() || !pending_file().is_file() {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(pending_info()).ok()?).ok()?;
    let path = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(PathBuf::from);
    Some(Recovery { when: v["when"].as_str().unwrap_or_default().to_string(), source: path("source"), project: path("project") })
}

fn write_recovery_info(r: &Recovery) {
    let v = serde_json::json!({ "when": r.when, "source": r.source, "project": r.project });
    let _ = std::fs::write(recovery_info(), v.to_string());
}
// i18n: dentro

fn clear_recovery() {
    let _ = std::fs::remove_file(recovery_file());
    let _ = std::fs::remove_file(recovery_info());
}

fn clear_pending() {
    let _ = std::fs::remove_file(pending_file());
    let _ = std::fs::remove_file(pending_info());
}

/// Guarda a cor entre as recentes (a mais nova primeiro, até 8).
fn remember(list: &mut Vec<[u8; 4]>, c: [u8; 4]) {
    list.retain(|x| *x != c);
    list.insert(0, c);
    list.truncate(8);
}

fn hex(c: [u8; 4]) -> String {
    if c[3] == 255 {
        format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
    } else {
        format!("#{:02X}{:02X}{:02X}{:02X}", c[0], c[1], c[2], c[3])
    }
}

pub(crate) fn parse_hex(s: &str) -> Option<[u8; 4]> {
    let t = s.trim().trim_start_matches('#');
    let v = |i: usize| u8::from_str_radix(t.get(i..i + 2)?, 16).ok();
    match t.len() {
        3 => {
            let d: Vec<u8> = t.chars().filter_map(|c| c.to_digit(16)).map(|d| d as u8 * 17).collect();
            (d.len() == 3).then(|| [d[0], d[1], d[2], 255])
        }
        6 => Some([v(0)?, v(2)?, v(4)?, 255]),
        8 => Some([v(0)?, v(2)?, v(4)?, v(6)?]),
        _ => None,
    }
}

/// Espaço da grade (pixels da imagem): o menor que fica com pelo menos `min` pixels na tela.
fn nice_step(zoom: f32, min: f32) -> f32 {
    [1.0, 2.0, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0].into_iter().find(|s| s * zoom >= min).unwrap_or(20000.0)
}

/// Onde as camadas grudam: bordas e centro da tela e das outras camadas e, com a grade ligada, as linhas dela.
fn snap_targets(doc: &Doc, skip: &[u64], grid: Option<f32>) -> (Vec<f32>, Vec<f32>) {
    let (w, h) = (doc.width as f32, doc.height as f32);
    let mut xs = vec![0.0, w / 2.0, w];
    let mut ys = vec![0.0, h / 2.0, h];
    for l in doc.layers.iter().filter(|l| doc.shown(l) && !skip.contains(&l.id)) {
        let o = l.bounds();
        xs.extend([o[0], (o[0] + o[2]) / 2.0, o[2]]);
        ys.extend([o[1], (o[1] + o[3]) / 2.0, o[3]]);
    }
    if let Some(g) = grid.filter(|g| *g > 0.0) {
        xs.extend((1..).map(|i| i as f32 * g).take_while(|x| *x < w));
        ys.extend((1..).map(|i| i as f32 * g).take_while(|y| *y < h));
    }
    (xs, ys)
}

fn nearest(v: f32, targets: &[f32], thr: f32) -> Option<f32> {
    targets.iter().copied().filter(|t| (t - v).abs() < thr).min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()))
}

enum Drag {
    Pan,
    Move { start: [f32; 2], originals: Vec<(u64, f32, f32)> },
    Resize { handle: u8, l0: Layer, keep: bool },
    Rotate { l0: Layer },
    Create { id: u64, start: [f32; 2] },
    /// Pincelada: `temp` é a cópia de trabalho (vira a imagem da camada ao soltar), `ver` conta os trechos.
    Stroke { id: u64, temp: u64, live: photo::LiveStroke, last: [f32; 2], ver: u64 },
    Select { start: [f32; 2], points: Vec<[f32; 2]>, op: photo::SelOp },
    Gradient { start: [f32; 2] },
    Crop { handle: u8, start_rect: [f32; 4], start: [f32; 2] },
}

#[derive(Default)]
enum Status {
    #[default]
    Idle,
    Busy(String),
    Done(String, Option<PathBuf>),
    Failed(String),
}

enum Loaded {
    Image(PathBuf, image::RgbaImage),
    Project(PathBuf, Doc, Assets),
}

pub struct PhotoPage {
    doc: Option<Doc>,
    assets: Assets,
    history: Vec<Doc>,
    at: usize,
    saved: Option<Doc>,
    project_path: Option<PathBuf>,
    source_path: Option<PathBuf>,
    selection: Vec<u64>,
    tool: Tool,
    shape_kind: ShapeKind,
    primary: [u8; 4],
    secondary: [u8; 4],
    brush_size: f32,
    brush_opacity: f32,
    tolerance: f32,
    font: String,
    text_size: f32,
    bold: bool,
    text_align: TextAlign,
    shape_fill: bool,
    shape_stroke: bool,
    stroke_width: f32,
    radius: f32,
    crop: Option<[f32; 4]>,
    crop_aspect: usize,
    canvas_w: u32,
    canvas_h: u32,
    zoom: f32,
    pan: Vec2,
    fit: bool,
    cache: RenderCache,
    tex: Option<egui::TextureHandle>,
    tex_key: String,
    preview: Option<tiny_skia::Pixmap>,
    preview_scale: f32,
    drag: Option<Drag>,
    guides: Vec<(bool, f32)>,
    new_w: u32,
    new_h: u32,
    new_transparent: bool,
    new_bg: [u8; 4],
    loading: Arc<Mutex<Option<Result<Loaded, String>>>>,
    busy_loading: bool,
    status: Arc<Mutex<Status>>,
    renaming: Option<(u64, String)>,
    focus_text: bool,
    pending_open: Vec<PathBuf>,
    /// Miniaturas das camadas (chave = a camada como estava quando foi feita).
    thumbs: std::collections::HashMap<u64, (String, egui::TextureHandle)>,
    thumb_cache: RenderCache,
    /// Seleção de pixels (as camadas escolhidas ficam em `selection`).
    marquee: Option<photo::Selection>,
    marquee_ver: u64,
    marquee_tex: Option<(u64, egui::TextureHandle)>,
    /// Contorno da seleção (versão, linhas em pixels da imagem).
    marquee_lines: Option<(u64, Vec<[f32; 4]>)>,
    /// Escrevendo direto num texto da imagem.
    inline: Option<Inline>,
    /// Hora deste quadro (para o cursor piscar).
    now: f64,
    frame_pick: Option<FramePick>,
    /// Salvar como modelo: o nome sendo digitado.
    template_name: Option<String>,
    /// O que fazer depois que a pessoa aceitar descartar as alterações (a pergunta pode responder num quadro seguinte).
    after_discard: Option<Then>,
    /// Modelo esperando a resposta de "apagar?" ou "substituir?".
    template_pending: Option<PathBuf>,
    /// Painel aberto embaixo no celular (`compact`).
    sheet: Option<Sheet>,
    /// Celular: o texto que está sendo escrito pela barra de baixo (o teclado da tela não serve para escrever direto
    /// na imagem: a barra mostra o campo de texto de verdade, em cima do teclado). O `bool` = pôr o foco no campo.
    /// Toque: segurar uma camada abre um menu (onde, na tela); `hold_done` engole o resto daquele toque.
    hold_menu: Option<Pos2>,
    hold_done: bool,
    /// O projeto que está abrindo é um modelo: abre como trabalho novo, sem nome.
    from_template: bool,
    template_thumbs: std::collections::HashMap<PathBuf, egui::TextureHandle>,
    sel_kind: SelKind,
    wand_contiguous: bool,
    edit_mask: bool,
    retouch: photo::Retouch,
    retouch_strength: f32,
    ai: Arc<Mutex<Option<AiDone>>>,
    ai_busy: Option<String>,
    layer_drag: Option<u64>,
    sizes_open: bool,
    sizes: Vec<(u32, u32, bool)>,
    sizes_fill: bool,
    sizes_ext: &'static str,
    lasso_kind: LassoKind,
    poly: Option<Poly>,
    obj: Option<ObjSession>,
    feather_px: f32,
    grow_px: f32,
    dim_outside: bool,
    marquee_bounds: Option<(u64, Option<[u32; 4]>)>,
    /// Renomear: o foco é pedido só no primeiro quadro (pedido sempre, o Enter não salvava).
    rename_focus: bool,
    /// 0 (borda suave) a 1 (firme).
    brush_hardness: f32,
    /// Fim da última pincelada (camada, ponto na tela): Shift-clique liga com uma linha reta.
    last_paint: Option<(u64, [f32; 2])>,
    recent_colors: Vec<[u8; 4]>,
    /// Alt-clique no olho: a camada que ficou sozinha e como as outras estavam.
    solo: Option<(u64, Vec<(u64, bool)>)>,
    show_grid: bool,
    show_rulers: bool,
    /// Texto em edição (duplo clique): moldura tracejada até sair do campo.
    text_edit: Option<u64>,
    /// Ponto da imagem sob o mouse, para a barra de baixo.
    hover: Option<[f32; 2]>,
    /// O documento como foi aberto (uma imagem sem mexer não pede para salvar).
    opened: Option<Doc>,
    autosave_at: f64,
    autosaved: Option<Doc>,
    autosave_busy: Arc<std::sync::atomic::AtomicBool>,
    /// Trabalho guardado para recuperar (`None` = ainda não olhou).
    recovery: Option<Option<Recovery>>,
    recovering: Option<Recovery>,
    /// Estilos de texto salvos (`None` = ainda não leu o arquivo), o nome sendo digitado e o estilo dos textos novos.
    text_styles: Option<Vec<photo::TextStyle>>,
    style_name: String,
    new_text_style: Option<String>,
    /// Exportar cabendo em tantos MB (a thumbnail do YouTube aceita até 2 MB).
    limit_on: bool,
    limit_mb: f32,
}

impl Default for PhotoPage {
    fn default() -> Self {
        PhotoPage {
            doc: None,
            assets: Assets::new(),
            history: Vec::new(),
            at: 0,
            saved: None,
            project_path: None,
            source_path: None,
            selection: Vec::new(),
            tool: Tool::Move,
            shape_kind: ShapeKind::Rect,
            primary: [241, 48, 48, 255],
            secondary: [255, 255, 255, 255],
            brush_size: 12.0,
            brush_opacity: 1.0,
            tolerance: 0.15,
            font: photo::DEFAULT_FONT.to_string(),
            text_size: 72.0,
            bold: true,
            text_align: TextAlign::Center,
            shape_fill: true,
            shape_stroke: false,
            stroke_width: 6.0,
            radius: 0.0,
            crop: None,
            crop_aspect: 0,
            canvas_w: 1080,
            canvas_h: 1080,
            zoom: 1.0,
            pan: Vec2::ZERO,
            fit: true,
            cache: RenderCache::default(),
            tex: None,
            tex_key: String::new(),
            preview: None,
            preview_scale: 1.0,
            drag: None,
            guides: Vec::new(),
            new_w: 1080,
            new_h: 1080,
            new_transparent: false,
            new_bg: [255, 255, 255, 255],
            loading: Default::default(),
            busy_loading: false,
            status: Default::default(),
            renaming: None,
            focus_text: false,
            pending_open: Vec::new(),
            thumbs: Default::default(),
            thumb_cache: RenderCache::default(),
            marquee: None,
            marquee_ver: 0,
            marquee_tex: None,
            marquee_lines: None,
            inline: None,
            now: 0.0,
            frame_pick: None,
            template_name: None,
            after_discard: None,
            template_pending: None,
            sheet: None,
            hold_menu: None,
            hold_done: false,
            from_template: false,
            template_thumbs: Default::default(),
            sel_kind: SelKind::Rect,
            wand_contiguous: true,
            edit_mask: false,
            retouch: photo::Retouch::Dodge,
            retouch_strength: 0.5,
            ai: Default::default(),
            ai_busy: None,
            layer_drag: None,
            sizes_open: false,
            sizes: vec![(1920, 1080, false), (1280, 720, true), (1080, 1080, true), (1080, 1350, false), (1080, 1920, true)],
            sizes_fill: true,
            sizes_ext: "png",
            lasso_kind: LassoKind::Free,
            poly: None,
            obj: None,
            feather_px: 4.0,
            grow_px: 4.0,
            dim_outside: false,
            marquee_bounds: None,
            rename_focus: false,
            brush_hardness: 1.0,
            last_paint: None,
            recent_colors: Vec::new(),
            solo: None,
            show_grid: false,
            show_rulers: false,
            text_edit: None,
            hover: None,
            opened: None,
            autosave_at: 0.0,
            autosaved: None,
            autosave_busy: Default::default(),
            recovery: None,
            recovering: None,
            text_styles: None,
            style_name: String::new(),
            new_text_style: None,
            limit_on: false,
            limit_mb: 2.0,
        }
    }
}

fn c32(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

fn arr(c: Color32) -> [u8; 4] {
    c.to_srgba_unmultiplied()
}

fn tr(s: &str) -> String {
    crate::i18n::tr(s)
}

fn bold() -> egui::FontFamily {
    crate::theme::bold()
}

/// Onde a tela está na janela.
#[derive(Clone, Copy)]
struct View {
    rect: Rect,
    zoom: f32,
}

impl View {
    fn to_screen(&self, c: [f32; 2]) -> Pos2 {
        pos2(self.rect.min.x + c[0] * self.zoom, self.rect.min.y + c[1] * self.zoom)
    }
    fn to_canvas(&self, p: Pos2) -> [f32; 2] {
        [(p.x - self.rect.min.x) / self.zoom, (p.y - self.rect.min.y) / self.zoom]
    }
}

impl PhotoPage {
    pub fn accepts(p: &Path) -> bool {
        let ext = crate::tools::ext_lower(p);
        ext == "conver" || crate::imaging::IMAGE_EXTS.contains(&ext.as_str()) || Self::is_video(p)
    }

    fn is_video(p: &Path) -> bool {
        let ext = crate::tools::ext_lower(p);
        crate::video::VIDEO_EXTS.contains(&ext.as_str()) && !crate::imaging::IMAGE_EXTS.contains(&ext.as_str())
    }

    /// Abre a escolha do quadro de um vídeo (ele entra como camada, ou abre como imagem nova sem nada aberto).
    fn pick_frame(&mut self, path: PathBuf) {
        let duration = crate::video::duration(&path).unwrap_or(0.0);
        self.frame_pick = Some(FramePick { path, duration, t: duration * 0.1, shown: -1.0, tex: None, busy: Default::default(), slot: Default::default(), error: None });
    }

    pub(crate) fn dirty(&self) -> bool {
        match (&self.doc, self.saved.as_ref().or(self.opened.as_ref())) {
            (Some(d), Some(s)) => d != s,
            (Some(_), None) => true,
            _ => false,
        }
    }

    /// Pergunta se pode descartar as alterações (sem alterações, não pergunta) e faz `then` no "sim" (`answers`).
    fn discard_then(&mut self, then: Then) {
        self.after_discard = Some(then);
        crate::picker::confirm_unless(!self.dirty(), "foto_descartar", "Descartar as alterações desta imagem?");
    }

    /// Respostas que chegam do seletor de arquivos e das perguntas (no toque, num quadro depois do pedido).
    fn answers(&mut self) {
        use crate::picker::{confirmed, got, got_one};
        if confirmed("foto_descartar") {
            clear_recovery();
            match self.after_discard.take() {
                Some(Then::Load(f)) => self.load(f),
                Some(Then::New) => {
                    self.doc = None;
                    self.history.clear();
                    self.saved = None;
                    self.opened = None;
                    self.recovery = None;
                }
                None => {}
            }
        }
        if let Some(f) = got_one("foto_abrir") {
            self.discard_then(Then::Load(f));
        }
        if let Some(f) = got_one("foto_abrir_nada") {
            self.load(f);
        }
        if let Some(f) = got_one("foto_quadro") {
            self.pick_frame(f);
        }
        for f in got("foto_inserir").unwrap_or_default() {
            self.insert_image_file(&f);
        }
        if let Some(f) = got_one("foto_salvar_projeto") {
            self.save_project_to(f);
        }
        if let Some(f) = got_one("foto_exportar") {
            self.export_to(f);
        }
        if let Some(d) = got_one("foto_tamanhos") {
            self.sizes_to(d);
        }
        if confirmed("foto_apagar_modelo") {
            if let Some(d) = self.template_pending.take() {
                let _ = std::fs::remove_file(&d);
                let _ = std::fs::remove_file(d.with_extension("png"));
                self.template_thumbs.remove(&d.with_extension("png"));
            }
        }
        if confirmed("foto_substituir_modelo") {
            if let Some(path) = self.template_pending.take() {
                self.save_template(path);
            }
        }
    }

    /// Arquivos soltos ou colados: sem imagem aberta, abre a primeira; com imagem aberta, entram como camadas.
    pub fn open(&mut self, paths: Vec<PathBuf>) {
        let paths: Vec<PathBuf> = paths.into_iter().filter(|p| Self::accepts(p)).collect();
        if paths.is_empty() {
            return;
        }
        // vídeo: escolher o quadro
        if let Some(v) = paths.iter().find(|p| Self::is_video(p)) {
            self.pick_frame(v.clone());
            return;
        }
        if self.doc.is_some() && paths.iter().all(|p| crate::tools::ext_lower(p) != "conver") {
            self.pending_open = paths;
            return;
        }
        self.discard_then(Then::Load(paths[0].clone()));
    }

    fn load(&mut self, p: PathBuf) {
        self.busy_loading = true;
        let slot = self.loading.clone();
        std::thread::spawn(move || {
            let r = if crate::tools::ext_lower(&p) == "conver" {
                let mut assets = Assets::new();
                photo::load_project(&p, &mut assets).map(|d| Loaded::Project(p, d, assets))
            } else {
                crate::imaging::load(&p).map(|img| Loaded::Image(p, img.to_rgba8()))
            };
            *slot.lock().unwrap() = Some(r);
        });
    }

    fn set_doc(&mut self, doc: Doc, source: Option<PathBuf>, project: Option<PathBuf>) {
        self.history = vec![doc.clone()];
        self.at = 0;
        self.saved = project.as_ref().map(|_| doc.clone());
        self.opened = Some(doc.clone());
        self.autosaved = Some(doc.clone());
        self.solo = None;
        self.text_edit = None;
        self.last_paint = None;
        self.renaming = None;
        self.selection = doc.layers.last().map(|l| vec![l.id]).unwrap_or_default();
        self.doc = Some(doc);
        self.source_path = source;
        self.project_path = project;
        self.cache.clear();
        self.tex_key.clear();
        self.crop = None;
        self.drag = None;
        self.fit = true;
        self.marquee = None;
        self.edit_mask = false;
        *self.status.lock().unwrap() = Status::Idle;
    }

    /// Captura de tela: `CONVER_FOTO_FERRAMENTA` e `CONVER_FOTO_DEMO`.
    pub fn capture(&mut self, files: Vec<PathBuf>) {
        if let Some(f) = files.iter().find(|f| Self::accepts(f)) {
            if let Ok(img) = crate::imaging::load(f) {
                let img = img.to_rgba8();
                let doc = Doc::from_image(&img, &crate::tools::file_name(f), &mut self.assets);
                self.set_doc(doc, Some(f.clone()), None);
            }
        }
        if std::env::var_os("CONVER_FOTO_DEMO").is_some() {
            if let Some(d) = self.doc.as_mut() {
                let (w, h) = (d.width as f32, d.height as f32);
                let id = d.new_id();
                let mut t = Layer::new(
                    id,
                    DEMO_TEXT,
                    Content::Text { text: DEMO_TEXT.into(), font: "Impact".into(), size: h * 0.12, bold: false, fill: Fill::Solid([255, 255, 255, 255]), align: TextAlign::Center, spacing: 1.0, accent: None, spans: Vec::new() },
                    w * 0.68,
                    h * 0.16,
                    w * 0.5,
                    0.0,
                );
                t.outline = Some(Outline { color: [0, 0, 0, 255], width: h * 0.008 });
                // palavra destacada (captura de tela)
                if std::env::var_os("CONVER_FOTO_DESTAQUE").is_some() {
                    if let Content::Text { text, spans, .. } = &mut t.content {
                        if let Some(i) = text.find("isso").map(|b| text[..b].chars().count() as u32) {
                            spans.push(photo::Span { from: i, to: i + 4, color: [255, 214, 10, 255] });
                        }
                    }
                }
                t.shadow = Some(Shadow { color: [0, 0, 0, 150], dx: h * 0.01, dy: h * 0.01, blur: h * 0.015 });
                d.layers.push(t);
                let sid = d.new_id();
                let mut s = Layer::new(sid, "Seta", Content::Shape { kind: ShapeKind::Arrow, fill: None, stroke: Some(([255, 214, 10, 255], h * 0.012)), radius: 0.0 }, w * 0.52, h * 0.33, w * 0.25, h * 0.06);
                s.angle = 140.0;
                d.layers.push(s);
                let eid = d.new_id();
                d.layers.push(Layer::new(eid, "Elipse", Content::Shape { kind: ShapeKind::Ellipse, fill: None, stroke: Some(([241, 48, 48, 255], h * 0.008)), radius: 0.0 }, w * 0.42, h * 0.5, w * 0.2, h * 0.24));
                self.selection = vec![id];
                // um grupo e uma máscara de exemplo
                d.group_layers(&[sid, eid], "Destaques");
                if let Some(img) = d.layers.first().map(|l| l.id) {
                    if let Some(l) = d.layer(img).cloned() {
                        let sel = photo::Selection::ellipse(d.width, d.height, [w * -0.2, h * -0.2, w * 1.2, h * 1.2]);
                        let m = photo::new_mask(&l, &self.assets, Some(&sel));
                        let mid = photo::add_asset(&mut self.assets, m);
                        if let Some(l) = d.layer_mut(img) {
                            l.mask = Some(mid);
                        }
                    }
                }
                self.history = vec![d.clone()];
            }
        }
        self.tool = match std::env::var("CONVER_FOTO_FERRAMENTA").as_deref() {
            Ok("texto") => Tool::Text,
            Ok("forma") => Tool::Shape,
            Ok("pincel") => Tool::Brush,
            Ok("cortar") => Tool::Crop,
            Ok("selecao") => Tool::Select,
            Ok("retoque") => Tool::Retouch,
            _ => Tool::Move,
        };
        if self.tool == Tool::Crop {
            self.start_crop();
        }
        self.sizes_open = std::env::var_os("CONVER_FOTO_TAMANHOS").is_some();
        if std::env::var_os("CONVER_FOTO_CAMADA_FOTO").is_some() {
            if let Some(id) = self.doc.as_ref().and_then(|d| d.layers.first()).map(|l| l.id) {
                self.selection = vec![id];
            }
        }
        self.dim_outside = std::env::var_os("CONVER_FOTO_ESCURECER").is_some();
        // escolha do quadro de um vídeo aberta
        if let Some(v) = std::env::var_os("CONVER_FOTO_VIDEO") {
            self.pick_frame(PathBuf::from(v));
        }
        // escrevendo no texto de exemplo, com a palavra "isso" escolhida
        if std::env::var_os("CONVER_FOTO_ESCREVER").is_some() {
            let found = self.doc.as_ref().and_then(|d| d.layers.iter().find(|l| matches!(&l.content, Content::Text { .. })).map(|l| l.id));
            if let Some(id) = found {
                self.start_inline(id, None, false, false);
                let text = self.doc.as_ref().and_then(|d| d.layer(id)).map(|l| letters(&l.content));
                if let (Some(cs), Some(st)) = (text, self.inline.as_mut()) {
                    let plain: String = cs.iter().map(|c| c.0).collect();
                    if let Some(i) = plain.find("isso").map(|b| plain[..b].chars().count()) {
                        (st.anchor, st.cursor) = (i, i + 4);
                    }
                }
            }
        }
        // grade e réguas ligadas, e o aviso de trabalho para recuperar (sem mexer nos arquivos de verdade)
        self.sheet = match std::env::var("CONVER_FOTO_PAINEL").as_deref() {
            Ok("ajustes") => Some(Sheet::Props),
            Ok("camadas") => Some(Sheet::Layers),
            _ => None,
        };
        if std::env::var_os("CONVER_FOTO_REGUAS").is_some() {
            self.show_grid = true;
            self.show_rulers = true;
            self.hover = Some([120.0, 80.0]);
            self.recent_colors = vec![[241, 48, 48, 255], [255, 214, 10, 255], [0, 0, 0, 255]];
        }
        if std::env::var_os("CONVER_FOTO_RECUPERAR").is_some() {
            self.recovery = Some(Some(Recovery { when: crate::tools::now_string(), source: None, project: None }));
        }
        if self.tool == Tool::Select {
            if let Some(d) = &self.doc {
                let (w, h) = (d.width as f32, d.height as f32);
                self.set_marquee(Some(photo::Selection::ellipse(d.width, d.height, [w * 0.25, h * 0.3, w * 0.6, h * 0.75])));
            }
        }
    }

    // ------------------------------------------------------------- histórico

    fn commit(&mut self) {
        let Some(d) = &self.doc else { return };
        if self.history.get(self.at) != Some(d) {
            self.history.truncate(self.at + 1);
            self.history.push(d.clone());
            if self.history.len() > 60 {
                self.history.remove(0);
            }
            self.at = self.history.len() - 1;
            self.gc_assets();
        }
    }

    /// Solta os pixels que nenhum passo do histórico usa mais.
    fn gc_assets(&mut self) {
        let mut used: Vec<u64> = self.history.iter().flat_map(|d| d.assets_used()).collect();
        if let Some(d) = &self.doc {
            used.extend(d.assets_used());
        }
        if let Some(Drag::Stroke { temp, .. }) = &self.drag {
            used.push(*temp);
        }
        self.assets.retain(|id, _| used.contains(id));
    }

    fn undo(&mut self) {
        if self.drag.is_some() {
            return;
        }
        self.commit();
        if self.at > 0 {
            self.at -= 1;
            self.doc = Some(self.history[self.at].clone());
            self.clean_selection();
        }
    }

    fn redo(&mut self) {
        if self.drag.is_some() {
            return;
        }
        if self.at + 1 < self.history.len() {
            self.at += 1;
            self.doc = Some(self.history[self.at].clone());
            self.clean_selection();
        }
    }

    fn clean_selection(&mut self) {
        if let Some(d) = &self.doc {
            self.selection.retain(|id| d.layer(*id).is_some());
        }
    }

    // ------------------------------------------------------------- tela inteira

    pub fn ui(&mut self, ui: &mut Ui, p: &Palette) {
        self.now = ui.input(|i| i.time);
        let loaded = self.loading.lock().unwrap().take();
        if let Some(r) = loaded {
            self.busy_loading = false;
            match r {
                Ok(Loaded::Image(path, img)) => {
                    let doc = Doc::from_image(&img, &crate::tools::file_name(&path), &mut self.assets);
                    self.set_doc(doc, Some(path), None);
                }
                Ok(Loaded::Project(path, doc, assets)) => {
                    self.assets = assets;
                    match self.recovering.take().filter(|_| path == pending_file()) {
                        // trabalho recuperado: volta com os caminhos de antes e continua sem salvar
                        Some(r) => {
                            clear_pending();
                            self.recovery = Some(None);
                            self.set_doc(doc, r.source, r.project);
                            self.saved = None;
                            self.opened = None;
                        }
                        None if std::mem::take(&mut self.from_template) => {
                            self.set_doc(doc, None, None);
                            // o modelo não é o arquivo deste trabalho: salvar pede um nome novo
                            self.opened = None;
                        }
                        None => self.set_doc(doc, None, Some(path)),
                    }
                }
                Err(e) => crate::pages::alert(e),
            }
        }
        if self.busy_loading {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
        }
        for f in std::mem::take(&mut self.pending_open) {
            self.insert_image_file(&f);
        }
        self.answers();
        self.receive_ai();
        self.run_object();
        if self.ai_busy.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
        }
        self.sizes_modal(ui.ctx(), p);
        self.frame_modal(ui.ctx(), p);
        self.template_modal(ui.ctx(), p);
        self.shortcuts(ui);
        self.top_bar(ui, p);
        ui.add_space(8.0);
        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, Sense::hover());
        if self.doc.is_none() {
            self.start_screen(ui, p, area);
            return;
        }
        if widgets::compact() {
            self.phone_layout(ui, p, area);
        } else {
            self.desktop_layout(ui, p, area);
        }
        // fim de uma mexida (soltou o mouse, saiu do campo de texto): entra no histórico
        if self.drag.is_none() && !ui.input(|i| i.pointer.any_down()) && !ui.ctx().wants_keyboard_input() {
            self.commit();
            self.autosave(ui.input(|i| i.time));
        }
    }

    /// Celular: a imagem em cima, as ferramentas numa faixa embaixo e, se aberto, o painel (ajustes ou camadas) entre os dois.
    fn phone_layout(&mut self, ui: &mut Ui, p: &Palette, area: Rect) {
        let strip_h = 56.0;
        let strip = Rect::from_min_max(pos2(area.min.x, area.max.y - strip_h), area.max);
        let sheet_h = if self.sheet.is_some() { (area.height() * 0.46).max(240.0) } else { 0.0 };
        let sheet = Rect::from_min_max(pos2(area.min.x, strip.min.y - 6.0 - sheet_h), pos2(area.max.x, strip.min.y - 6.0));
        let canvas = Rect::from_min_max(area.min, pos2(area.max.x, if sheet_h > 0.0 { sheet.min.y - 6.0 } else { strip.min.y - 6.0 }));
        // escrevendo num texto: a imagem fica com a tela toda acima do teclado, e "Estilo" e "Pronto" flutuam no canto
        if self.inline.is_some() {
            self.refresh(ui.ctx());
            self.canvas(ui, p, area);
            self.phone_text_chips(ui, p, area);
            return;
        }
        self.refresh(ui.ctx());
        self.canvas(ui, p, canvas);
        match self.sheet {
            Some(Sheet::Props) => {
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(sheet).layout(widgets::down()), |ui| self.properties(ui, p));
            }
            Some(Sheet::Layers) => {
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(sheet).layout(widgets::down()), |ui| self.layers_panel(ui, p));
            }
            None => {}
        }
        self.tool_strip(ui, p, strip);
    }

    /// Celular, escrevendo num texto: "Estilo" (para e abre as propriedades) e "Pronto", no canto de cima da imagem.
    fn phone_text_chips(&mut self, ui: &mut Ui, p: &Palette, area: Rect) {
        let (mut done, mut style) = (false, false);
        let r = Rect::from_min_size(pos2(area.min.x + 8.0, area.min.y + 8.0), vec2(area.width() - 16.0, 40.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(r).layout(widgets::back(Align::Center)), |ui| {
            if widgets::primary(ui, p, "Pronto", true) {
                done = true;
            }
            if widgets::secondary(ui, p, "Estilo", true) {
                style = true;
            }
        });
        if done || style {
            self.end_inline();
            if style && !self.selection.is_empty() {
                self.sheet = Some(Sheet::Props);
            }
        }
    }

    /// A faixa de ferramentas do celular: as ferramentas rolam; ajustes e camadas ficam fixos na ponta. Cada uma tem o
    /// nome curto embaixo do ícone (só o ícone não dizia o que era).
    fn tool_strip(&mut self, ui: &mut Ui, p: &Palette, rect: Rect) {
        ui.painter().rect_filled(rect, 8, p.card);
        ui.painter().rect_stroke(rect, 8, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
        let cell = vec2(56.0, 50.0);
        let fixed_w = 2.0 * cell.x + 8.0;
        let rtl = widgets::rtl();
        let (scroll_r, fixed_r) = if rtl {
            (Rect::from_min_max(pos2(rect.min.x + fixed_w, rect.min.y), rect.max), Rect::from_min_max(rect.min, pos2(rect.min.x + fixed_w, rect.max.y)))
        } else {
            (Rect::from_min_max(rect.min, pos2(rect.max.x - fixed_w, rect.max.y)), Rect::from_min_max(pos2(rect.max.x - fixed_w, rect.min.y), rect.max))
        };
        // nome curto, encolhido para caber na célula
        let label = |ui: &Ui, r: Rect, name: &str, on: bool| {
            let name = tr(name);
            let wide = ui.painter().layout_no_wrap(name.clone(), FontId::proportional(10.5), p.muted).size().x;
            let size = (10.5 * (r.width() - 4.0) / wide.max(1.0)).clamp(8.0, 10.5);
            ui.painter().text(r.center() + vec2(0.0, 14.0), Align2::CENTER_CENTER, name, FontId::proportional(size), if on { p.accent } else { p.muted });
        };
        let short = |t: Tool| match t {
            Tool::Move => "Mover",
            Tool::Select => "Seleção",
            Tool::Text => "Texto",
            Tool::Shape => "Formas",
            Tool::Brush => "Pincel",
            Tool::Eraser => "Borracha",
            Tool::Retouch => "Retoque",
            Tool::Bucket => "Balde",
            Tool::Gradient => "Degradê",
            Tool::Picker => "Conta-gotas",
            Tool::Crop => "Cortar",
        };
        let mut pick: Option<Tool> = None;
        let mut insert = false;
        let mut frame = false;
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(scroll_r.shrink2(vec2(4.0, 2.0))), |ui| {
            let area = egui::ScrollArea::horizontal().id_salt("foto_faixa").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
            let out = area.show(ui, |ui| {
                ui.with_layout(widgets::fwd(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (t, name, _) in TOOLS {
                        let (r, resp) = ui.allocate_exact_size(cell, Sense::click());
                        let on = self.tool == *t;
                        if on {
                            ui.painter().rect_filled(r.shrink(3.0), 8, p.accent_soft);
                        }
                        tool_icon(ui.painter(), *t, r.center() - vec2(0.0, 7.0), if on { p.accent } else { p.text });
                        label(ui, r, short(*t), on);
                        if resp.on_hover_text(tr(name)).clicked() {
                            pick = Some(*t);
                        }
                    }
                    ui.add_space(6.0);
                    let (r, resp) = ui.allocate_exact_size(cell, Sense::click());
                    image_icon(ui.painter(), r.center() - vec2(0.0, 7.0), p.text);
                    label(ui, r, "Imagem", false);
                    insert = resp.on_hover_text(tr("Inserir imagem como camada")).clicked();
                    let (r, resp) = ui.allocate_exact_size(cell, Sense::click());
                    crate::ico::text(ui.painter(), r.center() - vec2(0.0, 7.0), Align2::CENTER_CENTER, "filme", 20.0, p.text);
                    label(ui, r, "Quadro", false);
                    frame = resp.on_hover_text(tr("Inserir um quadro de vídeo como camada")).clicked();
                });
            });
            widgets::scroll_edges(ui, &out, p.card);
        });
        // separador e os dois painéis
        let x = if rtl { fixed_r.max.x } else { fixed_r.min.x };
        ui.painter().line_segment([pos2(x, rect.min.y + 10.0), pos2(x, rect.max.y - 10.0)], Stroke::new(1.0f32, p.border));
        let mut toggle: Option<Sheet> = None;
        for (i, (sheet, icon, tip, name)) in [(Sheet::Props, "ajustes", "Propriedades", "Ajustes"), (Sheet::Layers, "camada", "Camadas", "Camadas")].into_iter().enumerate() {
            let cx = if rtl { fixed_r.max.x - 4.0 - cell.x / 2.0 - i as f32 * cell.x } else { fixed_r.min.x + 4.0 + cell.x / 2.0 + i as f32 * cell.x };
            let r = Rect::from_center_size(pos2(cx, rect.center().y), cell);
            let resp = ui.interact(r, egui::Id::new(("foto_painel", i)), Sense::click()).on_hover_text(tr(tip));
            let on = self.sheet == Some(sheet);
            if on {
                ui.painter().rect_filled(r.shrink(3.0), 8, p.accent_soft);
            }
            crate::ico::text(ui.painter(), r.center() - vec2(0.0, 7.0), Align2::CENTER_CENTER, icon, 20.0, if on { p.accent } else { p.text });
            label(ui, r, name, on);
            if resp.clicked() {
                toggle = Some(sheet);
            }
        }
        if let Some(t) = pick {
            // tocar de novo na ferramenta escolhida abre (ou fecha) os ajustes dela
            if self.tool == t {
                self.sheet = if self.sheet == Some(Sheet::Props) { None } else { Some(Sheet::Props) };
            } else {
                self.set_tool(t);
            }
        }
        if let Some(t) = toggle {
            self.sheet = if self.sheet == Some(t) { None } else { Some(t) };
        }
        if insert {
            crate::picker::Dialog::new("foto_inserir").filter("Imagens", crate::imaging::IMAGE_EXTS).pick_files();
        }
        if frame {
            crate::picker::Dialog::new("foto_quadro").filter("Vídeos", crate::video::VIDEO_EXTS).pick_file();
        }
    }

    fn desktop_layout(&mut self, ui: &mut Ui, p: &Palette, area: Rect) {
        let rtl = widgets::rtl();
        // painel mais largo em telas grandes
        let panel_w = (area.width() * 0.2).clamp(PANEL_W, 380.0);
        let (tools, canvas, panel) = if rtl {
            (
                Rect::from_min_max(pos2(area.max.x - TOOLS_W, area.min.y), area.max),
                Rect::from_min_max(pos2(area.min.x + panel_w + 10.0, area.min.y), pos2(area.max.x - TOOLS_W - 10.0, area.max.y)),
                Rect::from_min_max(area.min, pos2(area.min.x + panel_w, area.max.y)),
            )
        } else {
            (
                Rect::from_min_max(area.min, pos2(area.min.x + TOOLS_W, area.max.y)),
                Rect::from_min_max(pos2(area.min.x + TOOLS_W + 10.0, area.min.y), pos2(area.max.x - panel_w - 10.0, area.max.y)),
                Rect::from_min_max(pos2(area.max.x - panel_w, area.min.y), area.max),
            )
        };
        self.toolbox(ui, p, tools);
        self.refresh(ui.ctx());
        self.canvas(ui, p, canvas);
        let props_h = (panel.height() * 0.6).max(260.0);
        let props = Rect::from_min_max(panel.min, pos2(panel.max.x, panel.min.y + props_h));
        let layers = Rect::from_min_max(pos2(panel.min.x, props.max.y + 8.0), panel.max);
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(props).layout(widgets::down()), |ui| self.properties(ui, p));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(layers).layout(widgets::down()), |ui| self.layers_panel(ui, p));
    }

    /// A cada minuto, se o trabalho mudou, guarda uma cópia (numa thread) para recuperar depois de uma queda.
    fn autosave(&mut self, now: f64) {
        use std::sync::atomic::Ordering;
        if crate::captura::active() || now - self.autosave_at < 60.0 || self.autosave_busy.load(Ordering::Relaxed) || !self.dirty() {
            return;
        }
        if self.recovery.is_none() {
            take_recovery();
            self.recovery = Some(read_recovery());
        }
        let Some(doc) = self.doc.clone() else { return };
        if self.autosaved.as_ref() == Some(&doc) {
            return;
        }
        self.autosave_at = now;
        self.autosaved = Some(doc.clone());
        let assets: Assets = doc.assets_used().into_iter().filter_map(|id| self.assets.get(&id).map(|a| (id, a.clone()))).collect();
        let info = Recovery { when: crate::tools::now_string(), source: self.source_path.clone(), project: self.project_path.clone() };
        let busy = self.autosave_busy.clone();
        busy.store(true, Ordering::Relaxed);
        std::thread::spawn(move || {
            let f = recovery_file();
            if let Some(dir) = f.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let tmp = f.with_extension("tmp");
            if photo::save_project(&doc, &assets, &tmp).is_ok() && std::fs::rename(&tmp, &f).is_ok() {
                write_recovery_info(&info);
            }
            busy.store(false, Ordering::Relaxed);
        });
    }

    fn shortcuts(&mut self, ui: &mut Ui) {
        use egui::{Key, Modifiers};
        if self.doc.is_none() {
            return;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::E)) {
            self.export_dialog();
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.save_project(false);
        }
        if ui.ctx().wants_keyboard_input() {
            return;
        }
        if self.poly.is_some() {
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
                self.close_poly();
            } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Backspace) || i.consume_key(Modifiers::NONE, Key::Delete)) {
                if let Some(pl) = self.poly.as_mut() {
                    pl.points.pop();
                    pl.live.clear();
                    if pl.points.is_empty() {
                        self.poly = None;
                    }
                }
            } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.poly = None;
            }
            return;
        }
        if self.obj.is_some() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter) || i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.obj = None;
            return;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || i.consume_key(Modifiers::COMMAND, Key::Y)) {
            self.redo();
        } else if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
            self.undo();
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::J)) {
            if self.marquee.is_some() {
                self.selection_to_layer();
            } else {
                self.duplicate();
            }
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
            if let Some(d) = &self.doc {
                self.set_marquee(Some(photo::Selection::all(d.width, d.height)));
            }
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::D)) {
            self.set_marquee(None);
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::I)) {
            self.invert_marquee();
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::G)) {
            self.ungroup_selected();
        } else if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::G)) {
            self.group_selected();
        }
        // Ctrl+E: com várias camadas escolhidas junta elas; com uma, junta com a de baixo
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::E)) {
            self.merge(if self.selection.len() > 1 { Merge::Selected } else { Merge::Down });
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F2)) {
            if let Some(id) = self.selection.first().copied() {
                self.start_rename(id);
            }
        }
        // copiar e recortar camadas (ou a área escolhida); colar fica no Ctrl+V do app (main::handle_paste)
        let (copy, cut) = ui.input_mut(|i| {
            let copy = i.consume_key(Modifiers::COMMAND, Key::C) | i.events.iter().any(|e| matches!(e, egui::Event::Copy));
            let cut = i.consume_key(Modifiers::COMMAND, Key::X) | i.events.iter().any(|e| matches!(e, egui::Event::Cut));
            (copy, cut)
        });
        if copy || cut {
            self.copy(cut);
        }
        // pincel: [ e ] mudam o tamanho; Shift+[ e Shift+] (as chaves) a dureza
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::OpenCurlyBracket) || i.consume_key(Modifiers::SHIFT, Key::OpenBracket)) {
            self.brush_hardness = ((self.brush_hardness * 4.0).round() / 4.0 - 0.25).max(0.0);
        } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::OpenBracket)) {
            self.brush_size = (self.brush_size - (self.brush_size * 0.1).max(1.0)).max(1.0).round();
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::CloseCurlyBracket) || i.consume_key(Modifiers::SHIFT, Key::CloseBracket)) {
            self.brush_hardness = ((self.brush_hardness * 4.0).round() / 4.0 + 0.25).min(1.0);
        } else if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::CloseBracket)) {
            self.brush_size = (self.brush_size + (self.brush_size * 0.1).max(1.0)).min(500.0).round();
        }
        // 1 a 9 e 0: opacidade de 10% a 100% (do pincel, da força do retoque ou das camadas escolhidas)
        let digits = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9, Key::Num0];
        for (n, k) in digits.into_iter().enumerate() {
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, k)) {
                self.set_opacity((n + 1) as f32 / 10.0);
            }
        }
        // vista: grade, réguas, zoom
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Quote)) {
            self.show_grid = !self.show_grid;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::R)) {
            self.show_rulers = !self.show_rulers;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num0)) {
            self.fit = true;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Num1)) {
            self.zoom_to(1.0);
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Equals) || i.consume_key(Modifiers::COMMAND, Key::Plus)) {
            self.zoom_to(self.zoom * 1.25);
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Minus)) {
            self.zoom_to(self.zoom / 1.25);
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete) || i.consume_key(Modifiers::NONE, Key::Backspace)) {
            if self.marquee.is_some() {
                self.clear_selected_area();
            } else {
                self.delete_selected();
            }
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if self.marquee.is_some() {
                self.set_marquee(None);
            } else if self.tool == Tool::Crop {
                self.crop = None;
                self.tool = Tool::Move;
            } else {
                self.selection.clear();
            }
        }
        if self.tool == Tool::Crop && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
            self.apply_crop();
        }
        for (t, _, key) in TOOLS {
            let k = match *key {
                "V" => Key::V,
                "T" => Key::T,
                "U" => Key::U,
                "B" => Key::B,
                "E" => Key::E,
                "G" => Key::G,
                "D" => Key::D,
                "I" => Key::I,
                "M" => Key::M,
                "R" => Key::R,
                _ => Key::C,
            };
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, k)) {
                self.set_tool(*t);
            }
        }
        // setas: empurrar 1 px (Shift: 10 px)
        let step = if ui.input(|i| i.modifiers.shift) { 10.0 } else { 1.0 };
        let mut d = [0.0f32, 0.0];
        for (k, v) in [(Key::ArrowLeft, [-step, 0.0]), (Key::ArrowRight, [step, 0.0]), (Key::ArrowUp, [0.0, -step]), (Key::ArrowDown, [0.0, step])] {
            if ui.input_mut(|i| i.consume_key(Modifiers::NONE, k) || i.consume_key(Modifiers::SHIFT, k)) {
                d = [d[0] + v[0], d[1] + v[1]];
            }
        }
        if d != [0.0, 0.0] {
            let sel = self.selection.clone();
            if let Some(doc) = self.doc.as_mut() {
                for id in sel {
                    if let Some(l) = doc.layer_mut(id).filter(|l| !l.locked) {
                        l.cx += d[0];
                        l.cy += d[1];
                    }
                }
            }
        }
    }

    fn zoom_to(&mut self, z: f32) {
        let z = z.clamp(0.02, 32.0);
        // em volta do meio da vista
        self.pan *= z / self.zoom;
        self.zoom = z;
    }

    fn set_opacity(&mut self, v: f32) {
        match self.tool {
            Tool::Brush | Tool::Eraser => self.brush_opacity = v.max(0.05),
            Tool::Retouch => self.retouch_strength = v.max(0.05),
            _ => {
                let sel = self.selection.clone();
                if let Some(d) = self.doc.as_mut() {
                    for id in sel {
                        if let Some(l) = d.layer_mut(id).filter(|l| !l.locked) {
                            l.opacity = v;
                        }
                    }
                }
            }
        }
    }

    fn start_rename(&mut self, id: u64) {
        let Some(d) = &self.doc else { return };
        let name = d.layer(id).map(|l| l.name.clone()).or_else(|| d.group(id).map(|g| g.name.clone()));
        if let Some(n) = name {
            self.renaming = Some((id, n));
            self.rename_focus = true;
        }
    }

    /// A cor da imagem (como aparece) no ponto `c`.
    fn sample(&self, c: [f32; 2]) -> Option<[u8; 4]> {
        let pm = self.preview.as_ref()?;
        let s = self.preview_scale;
        if c[0] < 0.0 || c[1] < 0.0 {
            return None;
        }
        let (x, y) = ((c[0] * s) as u32, (c[1] * s) as u32);
        let k = pm.pixel(x, y)?.demultiply();
        Some([k.red(), k.green(), k.blue(), k.alpha()])
    }

    fn pick_color(&mut self, c: [f32; 2]) {
        match self.sample(c) {
            Some(k) if k[3] > 0 => self.primary = [k[0], k[1], k[2], 255],
            Some(_) => {
                if let Some(bg) = self.doc.as_ref().and_then(|d| d.background) {
                    self.primary = bg;
                }
            }
            None => {}
        }
    }

    fn set_tool(&mut self, t: Tool) {
        if self.tool == Tool::Crop && t != Tool::Crop {
            self.crop = None;
        }
        if t != self.tool {
            self.poly = None;
            self.obj = None;
            self.end_inline();
        }
        self.tool = t;
        if t == Tool::Crop {
            self.start_crop();
        }
    }

    fn top_bar(&mut self, ui: &mut Ui, p: &Palette) {
        let has = self.doc.is_some();
        let phone = widgets::compact();
        ui.horizontal(|ui| {
            if phone {
                // celular: desfazer, refazer, ⋯ e Exportar (o nome do editor já está na barra de baixo)
                let mut act: Option<u8> = None;
                ui.spacing_mut().item_spacing.x = 4.0;
                let can_undo = self.at > 0 || self.history.get(self.at) != self.doc.as_ref();
                let can_redo = self.at + 1 < self.history.len();
                if ui.add_enabled(has && can_undo, egui::Button::image(crate::ico::img("desfazer", 18.0)).frame(false).min_size(vec2(36.0, 34.0))).on_hover_text(tr("Desfazer")).clicked() {
                    act = Some(5);
                }
                if ui.add_enabled(has && can_redo, egui::Button::image(crate::ico::img("refazer", 18.0)).frame(false).min_size(vec2(36.0, 34.0))).on_hover_text(tr("Refazer")).clicked() {
                    act = Some(4);
                }
                ui.with_layout(widgets::back(Align::Center), |ui| {
                    if widgets::primary(ui, p, "Exportar…", has) {
                        act = Some(0);
                    }
                    ui.menu_image_button(crate::ico::img("reticencias", 18.0), |ui| {
                        ui.set_min_width(220.0);
                        for (k, label, on) in [(7u8, "Novo", has), (6, "Abrir…", true), (2, "Salvar projeto", has), (3, "Salvar como modelo…", has), (1, "Vários tamanhos…", has)] {
                            if ui.add_enabled(on, egui::Button::new(tr(label)).min_size(vec2(0.0, 40.0))).clicked() {
                                act = Some(k);
                                ui.close_menu();
                            }
                        }
                    });
                    if let Some(d) = &self.doc {
                        let mark = if self.dirty() { " •" } else { "" };
                        // i18n: fora
                        let size = format!("{} × {}{mark}", d.width, d.height);
                        // i18n: dentro
                        ui.add(egui::Label::new(RichText::new(size).size(12.5).color(p.muted)).truncate());
                    }
                });
                match act {
                    Some(0) => self.export_dialog(),
                    Some(1) => self.sizes_open = true,
                    Some(2) => self.save_project(false),
                    Some(3) => self.template_name = Some(String::new()),
                    Some(4) => self.redo(),
                    Some(5) => self.undo(),
                    Some(6) => crate::picker::Dialog::new("foto_abrir").filter("Imagens e projetos", &[crate::imaging::IMAGE_EXTS, &["conver"]].concat()).pick_file(),
                    Some(7) => self.discard_then(Then::New),
                    _ => {}
                }
                return;
            }
            widgets::vt(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new(tr("Editor de imagens")).family(bold()).size(22.0).color(p.text));
                if let Some(d) = &self.doc {
                    let name = self
                        .project_path
                        .as_ref()
                        .or(self.source_path.as_ref())
                        .map(|f| crate::tools::file_name(f))
                        .unwrap_or_else(|| tr("Sem título"));
                    let mark = if self.dirty() { " •" } else { "" };
                    ui.add(egui::Label::new(RichText::new(format!("{name}{mark}   {} × {} px", d.width, d.height)).size(12.5).color(p.muted)).truncate());
                }
            });
            // janela estreita: os botões menos usados vão para o menu ⋯ (antes eles passavam por cima do título)
            let wide = ui.available_width() >= 1120.0;
            let mut act: Option<u8> = None;
            ui.with_layout(widgets::back(Align::Center), |ui| {
                if widgets::primary(ui, p, "Exportar…", has) {
                    act = Some(0);
                }
                if wide && widgets::secondary(ui, p, "Vários tamanhos…", has) {
                    act = Some(1);
                }
                if widgets::secondary(ui, p, "Salvar projeto", has) {
                    act = Some(2);
                }
                if wide && widgets::secondary(ui, p, "Salvar como modelo…", has) {
                    act = Some(3);
                }
                ui.add_space(6.0);
                if widgets::secondary(ui, p, "Refazer", self.at + 1 < self.history.len()) {
                    act = Some(4);
                }
                if widgets::secondary(ui, p, "Desfazer", self.at > 0 || self.history.get(self.at) != self.doc.as_ref()) {
                    act = Some(5);
                }
                ui.add_space(6.0);
                if wide {
                    if widgets::secondary(ui, p, "Abrir…", true) {
                        act = Some(6);
                    }
                    if widgets::secondary(ui, p, "Novo", has) {
                        act = Some(7);
                    }
                } else {
                    ui.menu_image_button(crate::ico::img('\u{E712}', 16.0), |ui| {
                        ui.set_min_width(200.0);
                        for (k, label, on) in [(7u8, "Novo", has), (6, "Abrir…", true), (3, "Salvar como modelo…", has), (1, "Vários tamanhos…", has)] {
                            if ui.add_enabled(on, egui::Button::new(tr(label))).clicked() {
                                act = Some(k);
                                ui.close_menu();
                            }
                        }
                    })
                    .response
                    .on_hover_text(tr("Mais ações"));
                }
            });
            match act {
                Some(0) => self.export_dialog(),
                Some(1) => self.sizes_open = true,
                Some(2) => self.save_project(false),
                Some(3) => self.template_name = Some(String::new()),
                Some(4) => self.redo(),
                Some(5) => self.undo(),
                Some(6) => crate::picker::Dialog::new("foto_abrir").filter("Imagens e projetos", &[crate::imaging::IMAGE_EXTS, &["conver"]].concat()).pick_file(),
                Some(7) => self.discard_then(Then::New),
                _ => {}
            }
        });
        let status = match &*self.status.lock().unwrap() {
            Status::Idle => None,
            Status::Busy(s) => Some((tr(s), p.muted, None)),
            Status::Done(s, f) => Some((tr(s), p.ok, f.clone())),
            Status::Failed(e) => Some((format!("✖ {}", tr(e)), p.action, None)),
        };
        if let Some((text, color, file)) = status {
            ui.horizontal(|ui| {
                ui.label(RichText::new(text).size(12.5).color(color));
                if let Some(f) = file {
                    if ui.link(tr("Mostrar arquivo")).clicked() {
                        crate::tools::show_in_folder(&f);
                    }
                }
            });
        }
    }

    // ------------------------------------------------------------- começar

    fn start_screen(&mut self, ui: &mut Ui, p: &Palette, area: Rect) {
        if self.busy_loading {
            ui.painter().text(area.center(), Align2::CENTER_CENTER, tr("Abrindo…"), FontId::proportional(16.0), p.muted);
            return;
        }
        if self.recovery.is_none() {
            take_recovery();
            self.recovery = Some(read_recovery());
        }
        let banner = self.recovery.clone().flatten();
        if widgets::compact() {
            // celular: tudo numa coluna que rola
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(area).layout(widgets::down()), |ui| {
                egui::ScrollArea::vertical().id_salt("foto_comecar").auto_shrink([false, false]).show(ui, |ui| {
                    if let Some(r) = &banner {
                        egui::Frame::default().fill(p.accent_soft).stroke(Stroke::new(1.0f32, p.accent)).corner_radius(8).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(tr("Um trabalho do editor não foi salvo")).family(bold()).size(14.5).color(p.text));
                            ui.label(RichText::new(tr(&format!("Cópia guardada em {}", r.when))).size(12.5).color(p.muted));
                            ui.add_space(6.0);
                            ui.horizontal(|ui| self.recovery_buttons(ui, p, r));
                        });
                        ui.add_space(10.0);
                    }
                    widgets::card(ui, p, |ui| self.open_card(ui, p));
                    ui.add_space(10.0);
                    widgets::card(ui, p, |ui| self.new_card(ui, p));
                    ui.add_space(10.0);
                    widgets::card(ui, p, |ui| self.templates_card(ui, p));
                });
            });
            return;
        }
        let w = ((area.width() - 20.0) / 2.0).min(460.0);
        let down = if banner.is_some() { 76.0 } else { 0.0 };
        if let Some(r) = banner {
            let br = Rect::from_center_size(pos2(area.center().x, area.min.y + 34.0), vec2(w * 2.0 + 20.0, 60.0));
            ui.painter().rect_filled(br, 8, p.accent_soft);
            ui.painter().rect_stroke(br, 8, Stroke::new(1.0f32, p.accent), StrokeKind::Inside);
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(br.shrink2(vec2(16.0, 10.0))).layout(widgets::fwd(Align::Center)), |ui| {
                widgets::vt(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new(tr("Um trabalho do editor não foi salvo")).family(bold()).size(14.5).color(p.text));
                    ui.label(RichText::new(tr(&format!("Cópia guardada em {}", r.when))).size(12.5).color(p.muted));
                });
                ui.with_layout(widgets::back(Align::Center), |ui| self.recovery_buttons(ui, p, &r));
            });
        }
        let total = Rect::from_center_size(pos2(area.center().x, area.min.y + 250.0 + down), vec2(w * 2.0 + 20.0, 470.0));
        let (left, right) = (Rect::from_min_size(total.min, vec2(w, total.height())), Rect::from_min_size(pos2(total.min.x + w + 20.0, total.min.y), vec2(w, total.height())));
        let (open_r, new_r) = if widgets::rtl() { (right, left) } else { (left, right) };
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(open_r).layout(widgets::down()), |ui| {
            widgets::card(ui, p, |ui| {
                ui.set_min_height(open_r.height() - 40.0);
                self.open_card(ui, p);
            });
        });
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(new_r).layout(widgets::down()), |ui| {
            widgets::card(ui, p, |ui| {
                ui.set_min_height(new_r.height() - 40.0);
                self.new_card(ui, p);
            });
        });
        // modelos salvos: começar de um layout pronto
        let tr_rect = Rect::from_min_size(pos2(total.min.x, total.max.y + 20.0), vec2(total.width(), 150.0));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(tr_rect).layout(widgets::down()), |ui| {
            widgets::card(ui, p, |ui| self.templates_card(ui, p));
        });
    }

    fn recovery_buttons(&mut self, ui: &mut Ui, p: &Palette, r: &Recovery) {
        if widgets::primary(ui, p, "Recuperar", true) {
            self.recovering = Some(r.clone());
            self.load(pending_file());
        }
        if widgets::secondary(ui, p, "Descartar", true) {
            clear_pending();
            self.recovery = Some(None);
        }
    }

    fn open_card(&mut self, ui: &mut Ui, p: &Palette) {
        ui.label(RichText::new(tr("Abrir imagem")).family(bold()).size(16.0).color(p.text));
        widgets::hint(ui, p, "A edição começa pela própria imagem, do tamanho dela. A original não é alterada.");
        ui.add_space(12.0);
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), if widgets::compact() { 150.0 } else { 200.0 }), Sense::click());
        let hover = resp.hovered();
        ui.painter().rect_filled(r, 8, if hover { p.accent_soft } else { p.input });
        ui.painter().rect_stroke(r, 8, Stroke::new(1.0f32, if hover { p.accent } else { p.border }), StrokeKind::Inside);
        crate::ico::text(ui.painter(), r.center() - vec2(0.0, 24.0), Align2::CENTER_CENTER, '\u{E8B9}', 34.0, p.accent);
        ui.painter().text(r.center() + vec2(0.0, 18.0), Align2::CENTER_CENTER, tr("Escolher imagem…"), FontId::new(15.0, bold()), p.text);
        if !widgets::touch() {
            ui.painter().text(r.center() + vec2(0.0, 42.0), Align2::CENTER_CENTER, format!("{}   •   {}", tr("ou solte aqui"), tr("Ctrl+V cola um print")), FontId::proportional(12.5), p.muted);
        }
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            crate::picker::Dialog::new("foto_abrir_nada").filter("Imagens", crate::imaging::IMAGE_EXTS).pick_file();
        }
        ui.add_space(14.0);
        if widgets::secondary(ui, p, "Abrir projeto (.conver)…", true) {
            crate::picker::Dialog::new("foto_abrir_nada").filter("Projeto do Conver", &["conver"]).pick_file();
        }
        widgets::hint(ui, p, "O projeto guarda as camadas para continuar editando depois.");
        ui.add_space(8.0);
        if widgets::secondary(ui, p, "Usar um quadro de vídeo…", true) {
            crate::picker::Dialog::new("foto_quadro").filter("Vídeos", crate::video::VIDEO_EXTS).pick_file();
        }
        widgets::hint(ui, p, "Escolha o momento do vídeo: o quadro vira a imagem para editar.");
    }

    fn new_card(&mut self, ui: &mut Ui, p: &Palette) {
        ui.label(RichText::new(tr("Criar do zero")).family(bold()).size(16.0).color(p.text));
        widgets::hint(ui, p, "Uma tela em branco do tamanho que você quiser.");
        ui.add_space(8.0);
        for (name, w, h) in PRESETS {
            let sel = self.new_w == *w && self.new_h == *h;
            if ui.selectable_label(sel, format!("{}   {w} × {h}", tr(name))).clicked() {
                self.new_w = *w;
                self.new_h = *h;
            }
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Largura"));
            ui.add(egui::DragValue::new(&mut self.new_w).range(1..=12000).suffix(" px"));
            ui.label(tr("Altura"));
            ui.add(egui::DragValue::new(&mut self.new_h).range(1..=12000).suffix(" px"));
            if crate::ico::button(ui, "converter", "Trocar largura e altura", true) {
                std::mem::swap(&mut self.new_w, &mut self.new_h);
            }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Fundo"));
            widgets::segmented(ui, p, &mut self.new_transparent, &[(false, "Cor"), (true, "Transparente (PNG)")]);
            if !self.new_transparent {
                let mut c = c32(self.new_bg);
                if egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::Opaque).changed() {
                    self.new_bg = arr(c);
                }
            }
        });
        ui.add_space(12.0);
        if widgets::primary(ui, p, "Criar", true) {
            let doc = Doc::new(self.new_w, self.new_h, (!self.new_transparent).then_some(self.new_bg));
            self.set_doc(doc, None, None);
        }
    }

    fn templates_card(&mut self, ui: &mut Ui, p: &Palette) {
        let templates = list_templates();
        ui.label(RichText::new(tr("Começar de um modelo")).family(bold()).size(15.0).color(p.text));
        if templates.is_empty() {
            widgets::hint(ui, p, "Com uma imagem aberta, \"Salvar como modelo…\" guarda o layout (camadas, textos, efeitos) para começar a próxima a partir dele, trocando só as fotos e os textos.");
            return;
        }
        let mut delete: Option<PathBuf> = None;
        egui::ScrollArea::horizontal().id_salt("modelos_editor").show(ui, |ui| {
            ui.with_layout(widgets::fwd(Align::Min), |ui| {
                for (name, path) in &templates {
                    let thumb = path.with_extension("png");
                    if !self.template_thumbs.contains_key(&thumb) {
                        if let Ok(img) = image::open(&thumb) {
                            let img = img.to_rgba8();
                            let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                            self.template_thumbs.insert(thumb.clone(), ui.ctx().load_texture(format!("modelo_{name}"), ci, egui::TextureOptions::LINEAR));
                        }
                    }
                    let (r, resp) = ui.allocate_exact_size(vec2(150.0, 108.0), Sense::click());
                    let hover = resp.hovered();
                    ui.painter().rect_filled(r, 6, if hover { p.accent_soft } else { p.input });
                    let img_r = Rect::from_min_size(r.min + vec2(6.0, 6.0), vec2(138.0, 76.0));
                    if let Some(t) = self.template_thumbs.get(&thumb) {
                        let size = widgets::fit((t.size()[0] as f32, t.size()[1] as f32), img_r.size());
                        ui.painter().image(t.id(), Rect::from_center_size(img_r.center(), size), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    ui.painter().text(pos2(r.center().x, r.max.y - 13.0), Align2::CENTER_CENTER, name, FontId::proportional(12.5), p.text);
                    let resp = resp.on_hover_text(tr("Começar a partir deste modelo (clique direito: apagar)")).on_hover_cursor(CursorIcon::PointingHand);
                    if resp.clicked() {
                        self.from_template = true;
                        self.load(path.clone());
                    }
                    resp.context_menu(|ui| {
                        if ui.button(tr("Apagar modelo")).clicked() {
                            delete = Some(path.clone());
                            ui.close_menu();
                        }
                    });
                }
            });
        });
        if let Some(d) = delete {
            crate::picker::confirm("foto_apagar_modelo", &format!("{} \"{}\"?", tr("Apagar o modelo"), d.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()));
            self.template_pending = Some(d);
        }
    }

    /// "Salvar como modelo…": o nome e o botão.
    fn template_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(name) = self.template_name.as_mut() else { return };
        let mut save = false;
        let mut close = false;
        egui::Modal::new(egui::Id::new("editor_salvar_modelo")).show(ctx, |ui| {
            ui.set_width(widgets::modal_width(ui.ctx(), 380.0));
            ui.label(RichText::new(tr("Salvar como modelo")).family(bold()).size(16.0).color(p.text));
            widgets::hint(ui, p, "O modelo guarda o layout inteiro. Ele aparece em \"Começar de um modelo\" quando nada está aberto; o trabalho atual continua como está.");
            let r = ui.add(egui::TextEdit::singleline(name).hint_text(tr("Nome do modelo")).desired_width(f32::INFINITY));
            r.request_focus();
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                save = true;
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if widgets::primary(ui, p, "Salvar", !name.trim().is_empty()) {
                    save = true;
                }
                if widgets::secondary(ui, p, "Cancelar", true) {
                    close = true;
                }
            });
        });
        if save {
            let name: String = self.template_name.take().unwrap_or_default().trim().chars().filter(|c| !"\\/:*?\"<>|".contains(*c)).collect();
            if name.is_empty() {
                return;
            }
            let dir = templates_dir();
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join(format!("{name}.conver"));
            if path.exists() {
                self.template_pending = Some(path);
                crate::picker::confirm("foto_substituir_modelo", &format!("{} \"{name}\"?", tr("Já existe um modelo com esse nome. Substituir")));
            } else {
                self.save_template(path);
            }
        } else if close {
            self.template_name = None;
        }
    }

    fn save_template(&mut self, path: PathBuf) {
        let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        {
            self.commit();
            let Some(doc) = self.doc.clone() else { return };
            let r = photo::save_project(&doc, &self.assets, &path).and_then(|_| {
                // miniatura para a tela de começar
                let s = (320.0 / doc.width.max(doc.height) as f32).min(1.0);
                let pm = photo::render(&doc, &self.assets, s, &mut RenderCache::default());
                photo::rgba_from_pixmap(&pm).save(path.with_extension("png")).map_err(|e| e.to_string())
            });
            self.template_thumbs.remove(&path.with_extension("png"));
            *self.status.lock().unwrap() = match r {
                Ok(()) => Status::Done(format!("✔ Modelo salvo: {name}"), None),
                Err(e) => Status::Failed(e),
            };
        }
    }

    /// Escolher o quadro do vídeo: prévia, barra do tempo e passo de um quadro.
    fn frame_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(fp) = self.frame_pick.as_mut() else { return };
        // prévia pronta?
        if let Some((t, r)) = fp.slot.lock().unwrap().take() {
            fp.shown = t;
            match r {
                Ok(img) => {
                    let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                    match &mut fp.tex {
                        Some(tex) => tex.set(ci, egui::TextureOptions::LINEAR),
                        None => fp.tex = Some(ctx.load_texture("editor_quadro_video", ci, egui::TextureOptions::LINEAR)),
                    }
                    fp.error = None;
                }
                Err(e) => fp.error = Some(e),
            }
        }
        // pede a prévia do tempo escolhido (uma de cada vez)
        if (fp.t - fp.shown).abs() > 1e-3 && !fp.busy.load(std::sync::atomic::Ordering::Relaxed) {
            fp.busy.store(true, std::sync::atomic::Ordering::Relaxed);
            let (path, t, slot, busy, ctx2) = (fp.path.clone(), fp.t, fp.slot.clone(), fp.busy.clone(), ctx.clone());
            std::thread::spawn(move || {
                let r = crate::video::frame_at(&path, t, Some(960));
                *slot.lock().unwrap() = Some((t, r));
                busy.store(false, std::sync::atomic::Ordering::Relaxed);
                ctx2.request_repaint();
            });
        }
        let mut insert = false;
        let mut close = false;
        let step = 1.0 / 30.0;
        egui::Modal::new(egui::Id::new("editor_quadro_video")).show(ctx, |ui| {
            // tudo pela largura da janela (no celular ela é a da tela)
            let w = widgets::modal_width(ui.ctx(), 700.0);
            ui.set_width(w);
            ui.label(RichText::new(tr("Quadro do vídeo")).family(bold()).size(16.0).color(p.text));
            ui.add(egui::Label::new(RichText::new(crate::tools::file_name(&fp.path)).size(12.5).color(p.muted)).truncate());
            ui.add_space(6.0);
            let (r, _) = ui.allocate_exact_size(vec2(w, w * 9.0 / 16.0), Sense::hover());
            ui.painter().rect_filled(r, 6, Color32::BLACK);
            match (&fp.tex, &fp.error) {
                (_, Some(e)) => {
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("✖ {e}"), FontId::proportional(13.0), p.action);
                }
                (Some(t), None) => {
                    let size = widgets::fit((t.size()[0] as f32, t.size()[1] as f32), r.size());
                    ui.painter().image(t.id(), Rect::from_center_size(r.center(), size), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                _ => {
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, tr("Carregando…"), FontId::proportional(13.0), p.muted);
                }
            }
            ui.add_space(6.0);
            let stamp = |t: f64| format!("{}:{:05.2}", (t / 60.0) as u64, t % 60.0);
            ui.spacing_mut().slider_width = w;
            ui.add(crate::widgets::Slider::new(&mut fp.t, 0.0..=fp.duration.max(0.1)).show_value(false));
            ui.horizontal(|ui| {
                if crate::ico::button(ui, "chevron_esquerda", "Quadro anterior", true) {
                    fp.t = (fp.t - step).max(0.0);
                }
                ui.label(RichText::new(stamp(fp.t)).monospace().color(p.text));
                if crate::ico::button(ui, "chevron_direita", "Próximo quadro", true) {
                    fp.t = (fp.t + step).min(fp.duration);
                }
            });
            if !widgets::touch() {
                ui.label(RichText::new(tr("Arraste a barra para achar o momento; as setas andam um quadro.")).size(12.0).color(p.muted));
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                if widgets::primary(ui, p, "Usar este quadro", fp.error.is_none()) {
                    insert = true;
                }
                if widgets::secondary(ui, p, "Cancelar", true) {
                    close = true;
                }
            });
        });
        if close {
            self.frame_pick = None;
        }
        if insert {
            let Some(fp) = self.frame_pick.take() else { return };
            match crate::video::frame_at(&fp.path, fp.t, None) {
                Ok(img) => {
                    let name = format!("{} {}", crate::tools::file_name(&fp.path), format_args!("{}:{:05.2}", (fp.t / 60.0) as u64, fp.t % 60.0));
                    match self.doc.as_mut() {
                        Some(d) => {
                            let id = d.insert_image(&img, &name, &mut self.assets);
                            self.selection = vec![id];
                            self.set_tool(Tool::Move);
                        }
                        None => {
                            let doc = Doc::from_image(&img, &name, &mut self.assets);
                            self.set_doc(doc, Some(fp.path.clone()), None);
                        }
                    }
                }
                Err(e) => crate::pages::alert(e),
            }
        }
    }

    // ------------------------------------------------------------- ferramentas

    fn toolbox(&mut self, ui: &mut Ui, p: &Palette, rect: Rect) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8, p.card);
        painter.rect_stroke(rect, 8, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
        let mut y = rect.min.y + 8.0;
        for (t, name, key) in TOOLS {
            let r = Rect::from_center_size(pos2(rect.center().x, y + 18.0), vec2(38.0, 36.0));
            let resp = ui.interact(r, egui::Id::new(("foto_ferramenta", *key)), Sense::click()).on_hover_text(format!("{} ({key})", tr(name)));
            let on = self.tool == *t;
            if on {
                painter.rect_filled(r, 6, p.accent_soft);
            } else if resp.hovered() {
                painter.rect_filled(r, 6, p.input);
            }
            tool_icon(&painter, *t, r.center(), if on { p.accent } else { p.text });
            if resp.clicked() {
                self.set_tool(*t);
            }
            y += 40.0;
        }
        // inserir imagem e nova camada de pintura
        y += 6.0;
        painter.line_segment([pos2(rect.min.x + 10.0, y), pos2(rect.max.x - 10.0, y)], Stroke::new(1.0f32, p.border));
        y += 6.0;
        let r = Rect::from_center_size(pos2(rect.center().x, y + 18.0), vec2(38.0, 36.0));
        let resp = ui.interact(r, egui::Id::new("foto_inserir"), Sense::click()).on_hover_text(tr("Inserir imagem como camada"));
        if resp.hovered() {
            painter.rect_filled(r, 6, p.input);
        }
        image_icon(&painter, r.center(), p.text);
        if resp.clicked() {
            crate::picker::Dialog::new("foto_inserir").filter("Imagens", crate::imaging::IMAGE_EXTS).pick_files();
        }
        y += 40.0;
        let r = Rect::from_center_size(pos2(rect.center().x, y + 18.0), vec2(38.0, 36.0));
        let resp = ui.interact(r, egui::Id::new("foto_quadro_video"), Sense::click()).on_hover_text(tr("Inserir um quadro de vídeo como camada"));
        if resp.hovered() {
            painter.rect_filled(r, 6, p.input);
        }
        crate::ico::text(&painter, r.center(), Align2::CENTER_CENTER, '\u{E714}', 18.0, p.text);
        if resp.clicked() {
            crate::picker::Dialog::new("foto_quadro").filter("Vídeos", crate::video::VIDEO_EXTS).pick_file();
        }
        // cores: principal e secundária
        let base = pos2(rect.center().x, rect.max.y - 56.0);
        let sec = Rect::from_center_size(base + vec2(7.0, 7.0), vec2(22.0, 22.0));
        let pri = Rect::from_center_size(base - vec2(5.0, 5.0), vec2(22.0, 22.0));
        widgets::checkerboard(&painter, sec);
        painter.rect_filled(sec, 3, c32(self.secondary));
        painter.rect_stroke(sec, 3, Stroke::new(1.0f32, p.border), StrokeKind::Outside);
        widgets::checkerboard(&painter, pri);
        painter.rect_filled(pri, 3, c32(self.primary));
        painter.rect_stroke(pri, 3, Stroke::new(1.5f32, p.text), StrokeKind::Outside);
        let swap = Rect::from_center_size(base + vec2(0.0, 30.0), vec2(30.0, 16.0));
        if ui.interact(swap, egui::Id::new("foto_trocar_cores"), Sense::click()).on_hover_text(tr("Trocar as cores")).clicked() {
            std::mem::swap(&mut self.primary, &mut self.secondary);
        }
        crate::ico::text(&painter, swap.center(), Align2::CENTER_CENTER, "converter", 14.0, p.muted);
        let pr = ui.interact(pri, egui::Id::new("foto_cor1"), Sense::click()).on_hover_text(tr("Cor principal"));
        let sr = ui.interact(sec.translate(vec2(4.0, 4.0)), egui::Id::new("foto_cor2"), Sense::click()).on_hover_text(tr("Cor secundária"));
        for (resp, which) in [(pr, 0), (sr, 1)] {
            let popup = egui::Id::new(("foto_cor_popup", which));
            if resp.clicked() {
                ui.memory_mut(|m| m.toggle_popup(popup));
            }
            egui::popup_below_widget(ui, popup, &resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                ui.set_min_width(220.0);
                let c = if which == 0 { &mut self.primary } else { &mut self.secondary };
                ui.horizontal_wrapped(|ui| {
                    for sw in SWATCHES {
                        let (r, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
                        ui.painter().rect_filled(r, 3, c32(*sw));
                        ui.painter().rect_stroke(r, 3, Stroke::new(1.0f32, Color32::from_gray(140)), StrokeKind::Inside);
                        if resp.clicked() {
                            *c = *sw;
                        }
                    }
                });
                if !self.recent_colors.is_empty() {
                    ui.label(RichText::new(tr("Recentes")).size(12.0).color(p.muted));
                    ui.horizontal_wrapped(|ui| {
                        for rc in &self.recent_colors {
                            let (r, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
                            widgets::checkerboard(ui.painter(), r);
                            ui.painter().rect_filled(r, 3, c32(*rc));
                            ui.painter().rect_stroke(r, 3, Stroke::new(1.0f32, Color32::from_gray(140)), StrokeKind::Inside);
                            if resp.on_hover_text(hex(*rc)).clicked() {
                                *c = *rc;
                            }
                        }
                    });
                }
                let mut col = c32(*c);
                egui::color_picker::color_picker_color32(ui, &mut col, egui::color_picker::Alpha::OnlyBlend);
                *c = arr(col);
                // código da cor: enquanto digita, guarda o texto; fora do campo, mostra a cor atual
                let hid = egui::Id::new(("foto_hex", which));
                let mut text = ui.data(|d| d.get_temp::<String>(hid)).unwrap_or_else(|| hex(*c));
                ui.horizontal(|ui| {
                    ui.label(tr("Código"));
                    let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(96.0).hint_text("#RRGGBB"));
                    if r.changed() {
                        if let Some(v) = parse_hex(&text) {
                            *c = v;
                        }
                    }
                    if r.has_focus() {
                        ui.data_mut(|d| d.insert_temp(hid, text.clone()));
                    } else {
                        ui.data_mut(|d| d.remove::<String>(hid));
                    }
                });
            });
        }
    }

    fn insert_image_file(&mut self, f: &Path) {
        if crate::tools::ext_lower(f) == "conver" {
            return;
        }
        match crate::imaging::load(f) {
            Ok(img) => {
                let img = img.to_rgba8();
                let assets = &mut self.assets;
                if let Some(d) = self.doc.as_mut() {
                    let id = d.insert_image(&img, &crate::tools::file_name(f), assets);
                    self.selection = vec![id];
                    self.tool = Tool::Move;
                }
            }
            Err(e) => crate::pages::alert(e),
        }
    }

    // ------------------------------------------------------------- prévia

    fn refresh(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.doc else { return };
        let s = (PREVIEW_MAX / doc.width.max(doc.height) as f32).min(1.0);
        let key = format!("{s}|{}|{}", serde_json::to_string(doc).unwrap_or_default(), match &self.drag {
            Some(Drag::Stroke { ver, .. }) => *ver,
            _ => 0,
        });
        if key == self.tex_key {
            return;
        }
        let pm = photo::render(doc, &self.assets, s, &mut self.cache);
        let ci = egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data());
        match &mut self.tex {
            Some(t) => t.set(ci, egui::TextureOptions::LINEAR),
            None => self.tex = Some(ctx.load_texture("editor_imagem", ci, egui::TextureOptions::LINEAR)),
        }
        self.preview = Some(pm);
        self.preview_scale = s;
        self.tex_key = key;
    }

    // ------------------------------------------------------------- a tela de desenho

    fn canvas(&mut self, ui: &mut Ui, p: &Palette, area: Rect) {
        let Some((dw, dh)) = self.doc.as_ref().map(|d| (d.width as f32, d.height as f32)) else { return };
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 8, if p.dark { Color32::from_gray(20) } else { Color32::from_gray(214) });
        if self.fit {
            self.zoom = ((area.width() - 40.0) / dw).min((area.height() - 40.0) / dh).max(0.01);
            self.pan = Vec2::ZERO;
            self.fit = false;
        }
        let resp = ui.interact(area, egui::Id::new("editor_tela"), Sense::click_and_drag());
        // zoom com a roda (em volta do ponteiro) e Ctrl+roda / pinça
        if resp.hovered() {
            let (scroll, pinch, hover) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta(), i.pointer.hover_pos()));
            let factor = pinch * (scroll * 0.0018).exp();
            if (factor - 1.0).abs() > 1e-4 {
                let old = self.zoom;
                self.zoom = (self.zoom * factor).clamp(0.02, 32.0);
                if let Some(h) = hover {
                    let center = area.center() + self.pan;
                    let rel = h - center;
                    self.pan += rel - rel * (self.zoom / old);
                }
            }
        }
        // escrevendo no toque: o teclado tomou parte da tela; a vista anda para o texto ficar à mostra
        if widgets::touch()
            && let Some(id) = self.inline.as_ref().map(|s| s.id)
            && let Some(l) = self.doc.as_ref().and_then(|d| d.layer(id))
        {
            let view = View { rect: Rect::from_center_size(area.center() + self.pan, vec2(dw * self.zoom, dh * self.zoom)), zoom: self.zoom };
            let b = Rect::from_points(&l.corners().map(|q| view.to_screen(q)));
            // a faixa de cima é dos botões "Estilo" e "Pronto"
            let room = Rect::from_min_max(pos2(area.min.x + 12.0, area.min.y + 56.0), pos2(area.max.x - 12.0, area.max.y - 12.0));
            let fix = |lo: f32, hi: f32, a: f32, z: f32| if hi - lo > z - a { (a + z - lo - hi) / 2.0 } else if lo < a { a - lo } else if hi > z { z - hi } else { 0.0 };
            self.pan += vec2(fix(b.min.x, b.max.x, room.min.x, room.max.x), fix(b.min.y, b.max.y, room.min.y, room.max.y));
        }
        let view = View { rect: Rect::from_center_size(area.center() + self.pan, vec2(dw * self.zoom, dh * self.zoom)), zoom: self.zoom };
        if self.doc.as_ref().is_some_and(|d| d.background.is_none()) {
            widgets::checkerboard(&painter, view.rect.intersect(area));
        }
        if let Some(t) = &self.tex {
            painter.image(t.id(), view.rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
        painter.rect_stroke(view.rect, 0, Stroke::new(1.0f32, p.border), StrokeKind::Outside);
        if self.show_grid {
            let step = nice_step(self.zoom, 24.0);
            let clip = view.rect.intersect(area);
            let st = Stroke::new(1.0f32, Color32::from_rgba_unmultiplied(0, 150, 255, 70));
            for x in (1..).map(|i| i as f32 * step).take_while(|x| *x < dw) {
                let sx = view.to_screen([x, 0.0]).x;
                if sx >= clip.min.x && sx <= clip.max.x {
                    painter.line_segment([pos2(sx, clip.min.y), pos2(sx, clip.max.y)], st);
                }
            }
            for y in (1..).map(|i| i as f32 * step).take_while(|y| *y < dh) {
                let sy = view.to_screen([0.0, y]).y;
                if sy >= clip.min.y && sy <= clip.max.y {
                    painter.line_segment([pos2(clip.min.x, sy), pos2(clip.max.x, sy)], st);
                }
            }
        }
        self.hover = resp.hover_pos().map(|h| view.to_canvas(h)).filter(|c| c[0] >= 0.0 && c[1] >= 0.0 && c[0] < dw && c[1] < dh);
        self.draw_marquee(ui, view);
        // arrastar a vista: botão do meio ou espaço + arrastar
        let space = ui.input(|i| i.key_down(egui::Key::Space)) && !ui.ctx().wants_keyboard_input();
        if resp.drag_started_by(egui::PointerButton::Middle) || (space && resp.drag_started_by(egui::PointerButton::Primary)) {
            self.drag = Some(Drag::Pan);
        }
        // dois dedos (toque): pinça e arrasta a vista; o que o primeiro dedo tinha começado é desfeito
        let touch = ui.input(|i| i.multi_touch());
        if touch.is_some() && !matches!(self.drag, Some(Drag::Pan)) {
            if self.drag.take().is_some() {
                self.doc = self.history.get(self.at).cloned().or(self.doc.take());
            }
            self.drag = Some(Drag::Pan);
        }
        if matches!(self.drag, Some(Drag::Pan)) {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            self.pan += touch.map(|t| t.translation_delta).unwrap_or_else(|| resp.drag_delta());
            if touch.is_none() && !ui.input(|i| i.pointer.any_down()) {
                self.drag = None;
            }
            if resp.drag_stopped() {
                self.drag = None;
            }
            return;
        }
        if space && resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        self.inline_ui(ui, p, view);
        match self.tool {
            Tool::Crop => self.crop_ui(ui, p, &resp, view),
            _ => self.tool_ui(ui, p, &resp, view),
        }
        // guias magnéticas
        for (vertical, at) in std::mem::take(&mut self.guides) {
            let st = Stroke::new(1.0f32, Color32::from_rgb(255, 64, 160));
            if vertical {
                let x = view.to_screen([at, 0.0]).x;
                painter.line_segment([pos2(x, area.min.y), pos2(x, area.max.y)], st);
            } else {
                let y = view.to_screen([0.0, at]).y;
                painter.line_segment([pos2(area.min.x, y), pos2(area.max.x, y)], st);
            }
        }
        if self.tool != Tool::Crop {
            self.draw_selection(ui, p, view);
        }
        self.selection_bar(ui, p, view, area);
        self.hold_menu_ui(ui.ctx(), p, area);
        if self.show_rulers {
            self.draw_rulers(ui, p, view, area);
        }
        // zoom no canto de baixo; no toque (zoom pela pinça) só o número, que mostra a imagem inteira
        if widgets::touch() {
            let chip = Rect::from_min_size(pos2(area.max.x - 62.0, area.max.y - 34.0), vec2(54.0, 26.0));
            let chip = if widgets::rtl() { widgets::mirror(chip, area) } else { chip };
            let r = ui.interact(chip, egui::Id::new("foto_zoom_chip"), Sense::click());
            ui.painter().rect_filled(chip, 13, p.card.gamma_multiply(0.92));
            ui.painter().rect_stroke(chip, 13, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
            ui.painter().text(chip.center(), Align2::CENTER_CENTER, format!("{:.0}%", self.zoom * 100.0), FontId::proportional(12.5), p.text);
            if r.on_hover_text(tr("Mostrar a imagem inteira (Ctrl+0)")).clicked() {
                self.fit = true;
            }
            return;
        }
        let bar = Rect::from_min_size(pos2(area.max.x - 206.0, area.max.y - 40.0), vec2(196.0, 30.0));
        let bar = if widgets::rtl() { widgets::mirror(bar, area) } else { bar };
        ui.painter().rect_filled(bar, 6, p.card);
        ui.painter().rect_stroke(bar, 6, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(bar.shrink2(vec2(6.0, 3.0))).layout(egui::Layout::left_to_right(Align::Center)), |ui| {
            compact(ui);
            if ui.add(egui::Button::image(crate::ico::img('\u{E71F}', 15.0)).frame(false)).on_hover_text(tr("Afastar (Ctrl+-)")).clicked() {
                self.zoom_to(self.zoom / 1.25);
            }
            // clique para digitar o zoom, ou arraste
            let mut pct = self.zoom * 100.0;
            let r = ui.add_sized(vec2(56.0, 20.0), egui::DragValue::new(&mut pct).range(2.0..=3200.0).speed(1.0).suffix("%").max_decimals(0));
            if r.on_hover_text(tr("Clique para digitar o zoom. Ctrl+1: tamanho real")).changed() {
                self.zoom_to(pct / 100.0);
            }
            if ui.add(egui::Button::image(crate::ico::img('\u{E8A3}', 15.0)).frame(false)).on_hover_text(tr("Aproximar (Ctrl+=)")).clicked() {
                self.zoom_to(self.zoom * 1.25);
            }
            if ui.add(egui::Button::new(tr("Ajustar")).frame(false)).on_hover_text(tr("Mostrar a imagem inteira (Ctrl+0)")).clicked() {
                self.fit = true;
            }
        });
        // barra de baixo: tamanho, posição do mouse, cor embaixo dele, grade e réguas
        let w = (area.width() - 206.0 - 30.0).min(470.0);
        if w > 200.0 {
            let info = Rect::from_min_size(pos2(area.min.x + 10.0 + if self.show_rulers { 20.0 } else { 0.0 }, area.max.y - 40.0), vec2(w, 30.0));
            let info = if widgets::rtl() { widgets::mirror(info, area) } else { info };
            ui.painter().rect_filled(info, 6, p.card);
            ui.painter().rect_stroke(info, 6, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
            let here = self.hover;
            let color = here.and_then(|c| self.sample(c));
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(info.shrink2(vec2(10.0, 3.0))).layout(widgets::fwd(Align::Center)), |ui| {
                compact(ui);
                ui.spacing_mut().item_spacing.x = 10.0;
                let small = |t: String| RichText::new(t).size(12.0).color(p.muted);
                ui.label(small(format!("{} × {} px", dw, dh)));
                match here {
                    Some(c) => ui.label(small(format!("X {:.0}  Y {:.0}", c[0].floor(), c[1].floor()))),
                    None => ui.label(small("X –  Y –".into())),
                };
                if let Some(k) = color {
                    let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                    widgets::checkerboard(ui.painter(), r);
                    ui.painter().rect_filled(r, 2, c32(k));
                    ui.painter().rect_stroke(r, 2, Stroke::new(1.0f32, p.border), StrokeKind::Outside);
                    ui.label(small(hex(k)));
                }
                ui.with_layout(widgets::back(Align::Center), |ui| {
                    ui.toggle_value(&mut self.show_rulers, RichText::new(tr("Réguas")).size(12.0)).on_hover_text("Ctrl+R");
                    ui.toggle_value(&mut self.show_grid, RichText::new(tr("Grade")).size(12.0)).on_hover_text("Ctrl+'");
                });
            });
        }
    }

    /// Réguas em cima e do lado, em pixels da imagem, com a posição do mouse marcada.
    fn draw_rulers(&self, ui: &Ui, p: &Palette, view: View, area: Rect) {
        let rh = 20.0;
        let painter = ui.painter_at(area);
        let rtl = widgets::rtl();
        let top = Rect::from_min_size(area.min, vec2(area.width(), rh));
        let side = if rtl { Rect::from_min_max(pos2(area.max.x - rh, area.min.y), area.max) } else { Rect::from_min_size(area.min, vec2(rh, area.height())) };
        for r in [top, side] {
            painter.rect_filled(r, 0, p.card);
        }
        painter.line_segment([top.left_bottom(), top.right_bottom()], Stroke::new(1.0f32, p.border));
        let edge = if rtl { side.min.x } else { side.max.x };
        painter.line_segment([pos2(edge, side.min.y), pos2(edge, side.max.y)], Stroke::new(1.0f32, p.border));
        let major = nice_step(view.zoom, 70.0);
        let minor = major / if major == 25.0 || major == 250.0 { 5.0 } else { 5.0f32.min(major) };
        let tick = Stroke::new(1.0f32, p.muted);
        let font = FontId::proportional(10.0);
        let is_major = |v: f32| ((v / major).round() * major - v).abs() < minor * 0.5;
        // de cima
        let mut x = (view.to_canvas(top.min)[0] / minor).floor() * minor;
        while view.to_screen([x, 0.0]).x <= top.max.x {
            let sx = view.to_screen([x, 0.0]).x;
            let big = is_major(x);
            let len = if big { rh } else { rh * 0.3 };
            painter.line_segment([pos2(sx, top.max.y - len), pos2(sx, top.max.y)], tick);
            if big {
                painter.text(pos2(sx + 3.0, top.min.y + 1.0), Align2::LEFT_TOP, format!("{}", x.round() as i64), font.clone(), p.muted);
            }
            x += minor;
        }
        // do lado (números de pé)
        let mut y = (view.to_canvas(side.min)[1] / minor).floor() * minor;
        while view.to_screen([0.0, y]).y <= side.max.y {
            let sy = view.to_screen([0.0, y]).y;
            let big = is_major(y);
            let len = if big { rh } else { rh * 0.3 };
            let (a, b) = if rtl { (side.min.x, side.min.x + len) } else { (side.max.x - len, side.max.x) };
            painter.line_segment([pos2(a, sy), pos2(b, sy)], tick);
            if big && sy > top.max.y + 4.0 {
                let galley = painter.layout_no_wrap(format!("{}", y.round() as i64), font.clone(), p.muted);
                painter.add(egui::epaint::TextShape::new(pos2(side.min.x + 2.0, sy - 3.0), galley, p.muted).with_angle(-std::f32::consts::FRAC_PI_2));
            }
            y += minor;
        }
        painter.rect_filled(Rect::from_min_size(if rtl { pos2(side.min.x, area.min.y) } else { area.min }, vec2(rh, rh)), 0, p.card);
        if let Some(h) = self.hover {
            let at = view.to_screen(h);
            let st = Stroke::new(1.0f32, p.action);
            painter.line_segment([pos2(at.x, top.min.y), pos2(at.x, top.max.y)], st);
            painter.line_segment([pos2(side.min.x, at.y), pos2(side.max.x, at.y)], st);
        }
    }

    /// A ferramenta move e transforma camadas: a de mover e, no toque, também Texto e Formas (arrastar a caixa move,
    /// sem trocar de ferramenta).
    fn moves_layers(&self) -> bool {
        self.tool == Tool::Move || (widgets::touch() && matches!(self.tool, Tool::Text | Tool::Shape))
    }

    /// Toque com Texto ou Formas: o arrasto começou na camada escolhida (ou numa alça dela), ou num texto (com Texto)
    /// ou numa forma (com Formas)? Então ele move em vez de criar outra.
    fn grabs_layer(&self, c: [f32; 2], pos: Pos2, view: View) -> bool {
        let Some(d) = &self.doc else { return false };
        if self.selection.len() == 1 {
            if let Some(l) = d.layer(self.selection[0]).filter(|l| !l.locked) {
                if l.contains(c) || Self::handles(l, view).iter().any(|(_, pt)| pt.distance(pos) < 24.0) {
                    return true;
                }
            }
        }
        self.top_layer_at(c).and_then(|id| d.layer(id)).is_some_and(|l| match self.tool {
            Tool::Text => matches!(l.content, Content::Text { .. }),
            Tool::Shape => matches!(l.content, Content::Shape { .. }),
            _ => false,
        })
    }

    /// Toque: segurar parado meio segundo numa camada a escolhe e abre o menu dela. Verdadeiro enquanto esse toque
    /// não acabar (o soltar não pode virar clique da ferramenta).
    fn long_press(&mut self, ui: &Ui, resp: &egui::Response, view: View) -> bool {
        let key = egui::Id::new("foto_segurar");
        let down = resp.is_pointer_button_down_on() && ui.input(|i| i.multi_touch().is_none());
        if self.hold_done {
            if !ui.input(|i| i.pointer.any_down()) {
                self.hold_done = false;
            }
            return true;
        }
        if !down || self.drag.is_some() {
            ui.data_mut(|d| d.remove::<(f64, Pos2, bool)>(key));
            return false;
        }
        let (now, Some(pos)) = (ui.input(|i| i.time), resp.interact_pointer_pos()) else { return false };
        let (t0, p0, mut moved) = ui.data(|d| d.get_temp::<(f64, Pos2, bool)>(key)).unwrap_or((now, pos, false));
        moved |= pos.distance(p0) > 12.0;
        ui.data_mut(|d| d.insert_temp(key, (t0, p0, moved)));
        if moved {
            return false;
        }
        if now - t0 < 0.45 {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
            return false;
        }
        let c = view.to_canvas(p0);
        let Some(id) = self.top_layer_at(c) else { return false };
        if !self.selection.contains(&id) {
            self.selection = vec![id];
        }
        self.hold_menu = Some(p0);
        self.hold_done = true;
        ui.data_mut(|d| d.remove::<(f64, Pos2, bool)>(key));
        true
    }

    /// O menu de segurar uma camada (toque): as ações mais comuns, em botões do tamanho do dedo.
    fn hold_menu_ui(&mut self, ctx: &egui::Context, p: &Palette, area: Rect) {
        let Some(at) = self.hold_menu else { return };
        if self.selection.is_empty() {
            self.hold_menu = None;
            return;
        }
        let d = self.doc.as_ref();
        let one = self.selection.first().and_then(|id| d?.layer(*id));
        let is_text = self.selection.len() == 1 && one.is_some_and(|l| matches!(l.content, Content::Text { .. }));
        let locked = one.is_some_and(|l| l.locked);
        let items: Vec<(u8, &str, &str)> = [
            (1, "texto", "Editar texto"),
            (2, "copiar", "Duplicar"),
            (3, "seta_cima", "Trazer para frente"),
            (4, "seta_baixo", "Enviar para trás"),
            (5, if locked { "cadeado_aberto" } else { "cadeado" }, if locked { "Destravar" } else { "Travar" }),
            (6, "ajustes", "Propriedades"),
            (7, "apagar", "Apagar"),
        ]
        .into_iter()
        .filter(|(k, _, _)| *k != 1 || is_text)
        .collect();
        let w = 210.0;
        let h = items.len() as f32 * 40.0 + 12.0;
        let x = (at.x - w / 2.0).clamp(area.min.x + 6.0, area.max.x - w - 6.0);
        let y = if at.y + 16.0 + h < area.max.y { at.y + 16.0 } else { (at.y - 16.0 - h).max(area.min.y + 6.0) };
        let mut act = 0u8;
        let r = egui::Area::new(egui::Id::new("foto_menu_segurar")).order(egui::Order::Foreground).fixed_pos(pos2(x, y)).show(ctx, |ui| {
            egui::Frame::new().fill(p.card).stroke(Stroke::new(1.0f32, p.border)).corner_radius(10).inner_margin(6).shadow(egui::epaint::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(60) }).show(ui, |ui| {
                ui.set_width(w - 12.0);
                for (k, icon, name) in &items {
                    let color = if *k == 7 { Color32::from_rgb(0xD1, 0x34, 0x38) } else { p.text };
                    let b = egui::Button::image_and_text(crate::ico::img(*icon, 16.0).tint(color), RichText::new(tr(name)).size(14.5).color(color)).frame(false).min_size(vec2(w - 12.0, 38.0));
                    if ui.add(b).clicked() {
                        act = *k;
                    }
                }
            });
        });
        // tocar fora fecha
        let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|q| !r.response.rect.contains(q)));
        if outside {
            self.hold_menu = None;
        }
        if act == 0 {
            return;
        }
        self.hold_menu = None;
        match act {
            1 => {
                if let Some(id) = self.selection.first().copied() {
                    self.start_inline(id, None, true, false);
                }
            }
            2 => self.duplicate(),
            3 | 4 => {
                // até a ponta, num passo só do desfazer
                for _ in 0..self.doc.as_ref().map_or(0, |d| d.layers.len()) {
                    self.shift_layer(act == 3);
                }
                self.commit();
            }
            5 => self.layer_act(LayerAct::Lock),
            6 => self.sheet = Some(Sheet::Props),
            7 => self.delete_selected(),
            _ => {}
        }
    }

    fn top_layer_at(&self, c: [f32; 2]) -> Option<u64> {
        let d = self.doc.as_ref()?;
        d.layers.iter().rev().find(|l| d.shown(l) && d.editable(l) && l.contains(c)).map(|l| l.id)
    }

    /// Alças da camada selecionada na tela (0..3 cantos, 4..7 lados, 9 = girar).
    fn handles(l: &Layer, view: View) -> Vec<(u8, Pos2)> {
        let c = l.corners().map(|q| view.to_screen(q));
        let mid = |a: Pos2, b: Pos2| pos2((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
        let top = mid(c[0], c[1]);
        let center = mid(c[0], c[2]);
        let up = (top - center).normalized();
        let up = if up.is_finite() { up } else { vec2(0.0, -1.0) };
        // no toque, numa caixa pequena na tela, só os cantos (as bolinhas do meio cobririam o conteúdo)
        let small = widgets::touch() && (c[0].distance(c[1]) < 70.0 || c[1].distance(c[2]) < 70.0);
        let mut v = vec![(0, c[0]), (1, c[1]), (2, c[2]), (3, c[3])];
        if !small {
            v.push((5, mid(c[1], c[2])));
            v.push((7, mid(c[3], c[0])));
        }
        if !matches!(l.content, Content::Text { .. }) && !small {
            v.push((4, top));
            v.push((6, mid(c[2], c[3])));
        }
        v.push((9, top + up * 26.0));
        v
    }

    fn draw_selection(&self, ui: &Ui, p: &Palette, view: View) {
        let Some(d) = &self.doc else { return };
        let painter = ui.painter();
        for (i, id) in self.selection.iter().enumerate() {
            let Some(l) = d.layer(*id) else { continue };
            let c = l.corners().map(|q| view.to_screen(q));
            if self.text_edit == Some(*id) {
                painter.extend(egui::Shape::dashed_line(&[c[0], c[1], c[2], c[3], c[0]], Stroke::new(1.5f32, p.accent), 6.0, 4.0));
                continue;
            }
            painter.add(egui::Shape::closed_line(c.to_vec(), Stroke::new(1.5f32, p.accent)));
            if i == 0 && self.selection.len() == 1 && self.moves_layers() && !l.locked {
                let touch = widgets::touch();
                for (h, pt) in Self::handles(l, view) {
                    if h == 9 {
                        let top = pos2((c[0].x + c[1].x) / 2.0, (c[0].y + c[1].y) / 2.0);
                        painter.line_segment([top, pt], Stroke::new(1.0f32, p.accent));
                        let r = if touch { 9.0 } else { 6.0 };
                        painter.circle_filled(pt, r, Color32::WHITE);
                        painter.circle_stroke(pt, r, Stroke::new(1.5f32, p.accent));
                        if touch {
                            crate::ico::text(painter, pt, Align2::CENTER_CENTER, "girar", 11.0, p.accent);
                        }
                    } else if touch {
                        // no toque, bolinhas (o dedo acha melhor que quadradinhos)
                        painter.circle_filled(pt, 7.0, Color32::WHITE);
                        painter.circle_stroke(pt, 7.0, Stroke::new(1.5f32, p.accent));
                    } else {
                        let r = Rect::from_center_size(pt, vec2(9.0, 9.0));
                        painter.rect_filled(r, 1, Color32::WHITE);
                        painter.rect_stroke(r, 1, Stroke::new(1.5f32, p.accent), StrokeKind::Outside);
                    }
                }
            }
        }
    }

    fn tool_ui(&mut self, ui: &mut Ui, _p: &Palette, resp: &egui::Response, view: View) {
        let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
        let shift = ui.input(|i| i.modifiers.shift);
        let ctrl = ui.input(|i| i.modifiers.command);
        // escrevendo num texto: clicar fora da caixa só termina (não cria outro texto nem escolhe outra camada)
        if self.inline.is_some() && self.drag.is_none() {
            if resp.clicked() || resp.drag_started() {
                self.end_inline();
            }
            return;
        }
        if resp.hovered() {
            let icon = match self.tool {
                Tool::Move => CursorIcon::Default,
                Tool::Text => CursorIcon::Text,
                Tool::Picker | Tool::Bucket => CursorIcon::PointingHand,
                _ => CursorIcon::Crosshair,
            };
            ui.ctx().set_cursor_icon(icon);
        }
        // Alt com pincel, balde ou degradê: conta-gotas enquanto segura
        let alt = ui.input(|i| i.modifiers.alt);
        let picking = alt && matches!(self.tool, Tool::Brush | Tool::Bucket | Tool::Gradient) && self.drag.is_none();
        // contorno do pincel, preto e branco para aparecer em qualquer fundo; o de dentro marca onde a borda começa a suavizar
        if matches!(self.tool, Tool::Brush | Tool::Eraser | Tool::Retouch) && !picking {
            if let Some(h) = resp.hover_pos() {
                let r = self.brush_size * view.zoom / 2.0;
                let painter = ui.painter_at(resp.rect);
                if r >= 4.0 {
                    ui.ctx().set_cursor_icon(CursorIcon::None);
                    painter.circle_stroke(h, r, Stroke::new(2.5f32, Color32::from_black_alpha(120)));
                    painter.circle_stroke(h, r, Stroke::new(1.0f32, Color32::WHITE));
                    if self.brush_hardness < 0.97 {
                        painter.circle_stroke(h, r * self.brush_hardness.max(0.04), Stroke::new(1.0f32, Color32::from_white_alpha(120)));
                    }
                }
            }
        }
        if picking && resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        // toque: segurar uma camada abre o menu dela (não serve para pintar: lá segurar é o começo do traço)
        if widgets::touch() && !matches!(self.tool, Tool::Brush | Tool::Eraser | Tool::Retouch | Tool::Select | Tool::Gradient) && self.long_press(ui, resp, view) {
            return;
        }
        if self.tool == Tool::Select && self.sel_kind == SelKind::Lasso && self.lasso_kind != LassoKind::Free {
            self.poly_ui(ui, resp, view, shift, ctrl);
            return;
        }
        let Some(pos) = pointer else { return };
        let c = view.to_canvas(pos);
        if picking {
            if resp.is_pointer_button_down_on() || resp.clicked() {
                self.pick_color(c);
            }
            return;
        }
        // o arrasto só "começa" depois que o dedo (ou o mouse) andou um pouco: ele começa onde encostou
        let (c0, pos0) = match ui.input(|i| i.pointer.press_origin()).filter(|_| resp.drag_started()) {
            Some(o) => (view.to_canvas(o), o),
            None => (c, pos),
        };
        // toque com Texto ou Formas: arrastar a caixa (ou uma alça) move e transforma, como a ferramenta de mover
        if widgets::touch() && matches!(self.tool, Tool::Text | Tool::Shape) && resp.drag_started_by(egui::PointerButton::Primary) && self.drag.is_none() && self.grabs_layer(c0, pos0, view) {
            let t = self.tool;
            self.tool = Tool::Move;
            self.begin(ui, c0, view, pos0, shift, ctrl, false);
            self.tool = t;
        }
        if resp.drag_started_by(egui::PointerButton::Primary) || (resp.clicked() && !matches!(self.tool, Tool::Move)) {
            if self.drag.is_none() {
                self.begin(ui, c0, view, pos0, shift, ctrl, resp.clicked());
            }
        }
        if resp.double_clicked() && self.tool == Tool::Move {
            if let Some(id) = self.top_layer_at(c) {
                if self.doc.as_ref().and_then(|d| d.layer(id)).is_some_and(|l| matches!(l.content, Content::Text { .. })) {
                    // dois cliques num texto: escreve nele, com a palavra clicada escolhida
                    self.start_inline(id, Some(c), true, false);
                }
            }
        }
        if resp.clicked() && self.tool == Tool::Move && self.drag.is_none() {
            match self.top_layer_at(c) {
                Some(id) if ctrl || shift => {
                    if let Some(i) = self.selection.iter().position(|s| *s == id) {
                        self.selection.remove(i);
                    } else {
                        self.selection.push(id);
                    }
                }
                Some(id) => self.selection = vec![id],
                None => self.selection.clear(),
            }
        }
        if resp.dragged() {
            self.drag_to(c, shift, alt, ctrl, view);
        }
        if resp.drag_stopped() || (resp.clicked() && self.drag.is_some()) {
            self.end_drag(c);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn begin(&mut self, _ui: &Ui, c: [f32; 2], view: View, pos: Pos2, shift: bool, ctrl: bool, click: bool) {
        if self.tool == Tool::Picker {
            self.pick_color(c);
            return;
        }
        let sel = self.selection.clone();
        let primary = self.primary;
        let Some(doc) = self.doc.as_mut() else { return };
        match self.tool {
            Tool::Move => {
                // alça da camada selecionada?
                if sel.len() == 1 {
                    if let Some(l) = doc.layer(sel[0]).filter(|l| !l.locked) {
                        let reach = if widgets::touch() { 24.0 } else { 10.0 };
                        if let Some((h, _)) = Self::handles(l, view).into_iter().find(|(_, pt)| pt.distance(pos) < reach) {
                            let l0 = l.clone();
                            self.drag = Some(if h == 9 {
                                Drag::Rotate { l0 }
                            } else {
                                let keep = (h < 4) != shift && !matches!(l0.content, Content::Shape { .. });
                                Drag::Resize { handle: h, l0, keep }
                            });
                            return;
                        }
                    }
                }
                let hit = doc.layers.iter().rev().find(|l| doc.shown(l) && doc.editable(l) && l.contains(c)).map(|l| l.id);
                if let Some(id) = hit {
                    if !self.selection.contains(&id) {
                        if ctrl || shift {
                            self.selection.push(id);
                        } else {
                            self.selection = vec![id];
                        }
                    }
                    if _ui.input(|i| i.modifiers.alt) {
                        // Alt: arrasta uma cópia e a original fica
                        let mut copies = Vec::new();
                        for sid in self.selection.clone() {
                            if let Some(i) = doc.index_of(sid).filter(|i| doc.editable(&doc.layers[*i])) {
                                let mut l = doc.layers[i].clone();
                                l.id = doc.new_id();
                                l.name = format!("{} ({})", l.name, tr("cópia"));
                                copies.push(l.id);
                                doc.layers.insert(i + 1, l);
                            }
                        }
                        if !copies.is_empty() {
                            doc.normalize_groups();
                            self.selection = copies;
                        }
                    }
                    let originals = self.selection.iter().filter_map(|i| doc.layer(*i).filter(|l| !l.locked).map(|l| (l.id, l.cx, l.cy))).collect();
                    self.drag = Some(Drag::Move { start: c, originals });
                } else if !click {
                    self.selection.clear();
                }
            }
            Tool::Text => {
                if let Some(id) = doc.layers.iter().rev().find(|l| l.visible && doc.editable(l) && l.contains(c) && matches!(l.content, Content::Text { .. })).map(|l| l.id) {
                    // clique num texto: o cursor vai para onde clicou
                    self.start_inline(id, Some(c), false, false);
                    return;
                }
                // no toque não se desenha a caixa arrastando: o toque cria o texto, e a caixa cresce com ele
                let click = click || widgets::touch();
                let text = tr("Texto");
                let w = photo::text_natural_width(&text, &self.font, self.text_size, self.bold).max(40.0);
                let id = doc.new_id();
                let content = Content::Text { text: text.clone(), font: self.font.clone(), size: self.text_size, bold: self.bold, fill: Fill::Solid(primary), align: self.text_align, spacing: 1.0, accent: None, spans: Vec::new() };
                let mut l = Layer::new(id, tr("Texto"), content, c[0] + w / 2.0, c[1], w, 0.0);
                // estilo escolhido para os textos novos: a caixa acompanha a fonte dele
                if let Some(st) = self.new_text_style.as_ref().and_then(|n| self.text_styles.as_ref()?.iter().find(|s| &s.name == n)) {
                    st.apply(&mut l);
                    if let Content::Text { font, bold, .. } = &l.content {
                        l.w = photo::text_natural_width(&text, font, self.text_size, *bold).max(40.0);
                        l.cx = c[0] + l.w / 2.0;
                    }
                }
                doc.layers.push(l);
                remember(&mut self.recent_colors, primary);
                if !click {
                    self.drag = Some(Drag::Create { id, start: c });
                }
                // já escrevendo, com "Texto" escolhido (o que digitar entra no lugar); de um clique, a caixa cresce
                self.start_inline(id, None, false, true);
                if let Some(st) = self.inline.as_mut() {
                    st.auto_w = click;
                }
            }
            Tool::Shape => {
                if click {
                    return;
                }
                let id = doc.new_id();
                let line = matches!(self.shape_kind, ShapeKind::Line | ShapeKind::Arrow);
                let fill = (self.shape_fill && !line).then_some(Fill::Solid(primary));
                let stroke = (self.shape_stroke || line).then_some((if line || !self.shape_fill { primary } else { self.secondary }, self.stroke_width));
                let name = match self.shape_kind {
                    ShapeKind::Rect => tr("Retângulo"),
                    ShapeKind::Ellipse => tr("Elipse"),
                    ShapeKind::Line => tr("Linha"),
                    ShapeKind::Arrow => tr("Seta"),
                };
                let h = if line { (self.stroke_width * 6.0).max(16.0) } else { 1.0 };
                doc.layers.push(Layer::new(id, name, Content::Shape { kind: self.shape_kind, fill, stroke, radius: self.radius }, c[0], c[1], 1.0, h));
                self.selection = vec![id];
                remember(&mut self.recent_colors, primary);
                self.drag = Some(Drag::Create { id, start: c });
            }
            Tool::Brush | Tool::Eraser | Tool::Retouch => {
                let erase = self.tool == Tool::Eraser;
                let retouch = self.tool == Tool::Retouch;
                // pintando na máscara da camada escolhida?
                let mask_target = sel.first().and_then(|id| doc.layer(*id)).filter(|l| self.edit_mask && l.mask.is_some() && doc.editable(l) && !retouch).map(|l| l.id);
                let target = mask_target.or_else(|| sel.first().and_then(|id| doc.layer(*id)).filter(|l| l.is_image() && doc.editable(l) && doc.shown(l)).map(|l| l.id));
                let id = match target {
                    Some(id) => id,
                    None if erase || retouch => {
                        *self.status.lock().unwrap() = Status::Failed("Escolha em Camadas uma camada de imagem ou de pintura.".into());
                        return;
                    }
                    None => {
                        let id = doc.new_paint_layer(&tr("Pintura"), &mut self.assets, sel.first().copied());
                        self.selection = vec![id];
                        id
                    }
                };
                let on_mask = mask_target.is_some();
                let Some(l) = doc.layer(id) else { return };
                let lock_alpha = l.lock_alpha;
                let asset = if on_mask {
                    match l.mask {
                        Some(m) => m,
                        None => return,
                    }
                } else {
                    match l.content {
                        Content::Image { asset } => asset,
                        _ => return,
                    }
                };
                let Some(base) = self.assets.get(&asset).cloned() else { return };
                let Some(pt) = photo::to_pixel(l, &base, c) else { return };
                let sel_w = self.marquee.as_ref().map(|m| Arc::new(photo::selection_in_layer(m, l, base.width(), base.height())));
                let effect = retouch.then(|| Arc::new(photo::retouch_effect(&base, self.retouch, (self.brush_size * photo::pixel_scale(l, &base) * 0.25).max(1.5))));
                let (mode, amount) = if retouch {
                    (photo::LiveMode::Retouch, self.retouch_strength)
                } else if on_mask {
                    // na máscara: cor escura esconde, clara (ou a borracha) mostra
                    let lum = self.primary[0] as u32 * 3 + self.primary[1] as u32 * 6 + self.primary[2] as u32;
                    (if !erase && lum < 1280 { photo::LiveMode::Erase } else { photo::LiveMode::Paint([255, 255, 255]) }, self.brush_opacity)
                } else if erase {
                    (photo::LiveMode::Erase, self.brush_opacity)
                } else {
                    let c = self.primary;
                    (photo::LiveMode::Paint([c[0], c[1], c[2]]), self.brush_opacity * c[3] as f32 / 255.0)
                };
                let width = self.brush_size * photo::pixel_scale(l, &base);
                let temp = photo::add_asset(&mut self.assets, (*base).clone());
                // a cópia de trabalho começa com as reduções da original: a prévia não reduz a foto de novo
                self.cache.alias(asset, temp, &base);
                if let Some(l) = doc.layer_mut(id) {
                    if on_mask {
                        l.mask = Some(temp);
                    } else {
                        l.content = Content::Image { asset: temp };
                    }
                }
                let mut live = photo::LiveStroke::new(base.clone(), mode, width, amount, effect, sel_w);
                live.hardness = self.brush_hardness;
                live.keep_alpha = lock_alpha && !on_mask && !erase;
                // Shift-clique: linha reta desde o fim da pincelada anterior nesta camada
                let from = self.last_paint.filter(|(lid, _)| shift && *lid == id).and_then(|(_, pc)| doc.layer(id).and_then(|l| photo::to_pixel(l, &base, pc)));
                self.drag = Some(Drag::Stroke { id, temp, live, last: pt, ver: 0 });
                if let Some(f) = from {
                    self.stroke_to(f);
                }
                self.stroke_to(pt);
                if matches!(mode, photo::LiveMode::Paint(_)) && !on_mask {
                    remember(&mut self.recent_colors, primary);
                }
            }
            Tool::Select => {
                let op = if ctrl { photo::SelOp::Subtract } else if shift { photo::SelOp::Add } else { photo::SelOp::Replace };
                match self.sel_kind {
                    SelKind::Rect | SelKind::Ellipse | SelKind::Lasso => {
                        if click {
                            if op == photo::SelOp::Replace {
                                self.marquee = None;
                                self.marquee_ver += 1;
                            }
                        } else {
                            self.drag = Some(Drag::Select { start: c, points: vec![c], op });
                        }
                    }
                    SelKind::Wand => {
                        let full = photo::render(doc, &self.assets, 1.0, &mut RenderCache::default());
                        let found = photo::magic_wand(&full, c, self.tolerance, self.wand_contiguous);
                        let mut m = match (&self.marquee, op) {
                            (Some(old), photo::SelOp::Add | photo::SelOp::Subtract) => old.clone(),
                            _ => photo::Selection::empty(doc.width, doc.height),
                        };
                        m.combine(&found, if op == photo::SelOp::Replace { photo::SelOp::Add } else { op });
                        self.marquee = (!m.is_empty()).then_some(m);
                        self.marquee_ver += 1;
                    }
                    SelKind::Object => {
                        let alt = _ui.input(|i| i.modifiers.alt);
                        // a camada de imagem da sessão, a escolhida, ou a de cima que tem esse ponto
                        let target = self
                            .obj
                            .as_ref()
                            .filter(|_| !(shift || ctrl))
                            .and_then(|o| doc.layer(o.layer))
                            .filter(|l| l.contains(c))
                            .or_else(|| sel.first().and_then(|id| doc.layer(*id)).filter(|l| l.is_image() && l.contains(c)))
                            .or_else(|| doc.layers.iter().rev().find(|l| l.is_image() && doc.shown(l) && l.contains(c)))
                            .cloned();
                        let Some(l) = target else {
                            *self.status.lock().unwrap() = Status::Failed("Clique em cima de uma foto ou imagem.".into());
                            return;
                        };
                        let Content::Image { asset } = l.content else { return };
                        let Some(a) = self.assets.get(&asset) else { return };
                        let Some(pt) = photo::to_pixel(&l, a, c) else { return };
                        let new_session = self.obj.as_ref().is_none_or(|o| o.layer != l.id) || shift || ctrl;
                        if new_session {
                            if alt {
                                return;
                            }
                            let base = match op {
                                photo::SelOp::Replace => None,
                                _ => self.marquee.clone(),
                            };
                            self.obj = Some(ObjSession { layer: l.id, pos: Vec::new(), neg: Vec::new(), base, op, sent: 0 });
                        }
                        if let Some(o) = self.obj.as_mut() {
                            if alt {
                                o.neg.push(pt);
                            } else {
                                o.pos.push(pt);
                            }
                        }
                    }
                }
            }
            Tool::Bucket => {
                let target = sel.first().and_then(|id| doc.layer(*id).cloned()).or_else(|| doc.layers.iter().rev().find(|l| l.visible && l.contains(c)).cloned());
                match target {
                    Some(l) if !l.locked => match &l.content {
                        Content::Image { asset } => {
                            let Some(base) = self.assets.get(asset).cloned() else { return };
                            if let Some(pt) = photo::to_pixel(&l, &base, c) {
                                let mut filled = photo::flood_fill(&base, pt, primary, self.tolerance);
                                if let Some(m) = &self.marquee {
                                    filled = photo::blend_masked(&base, &filled, &photo::selection_in_layer(m, &l, base.width(), base.height()));
                                }
                                if l.lock_alpha {
                                    photo::keep_alpha(&base, &mut filled);
                                }
                                remember(&mut self.recent_colors, primary);
                                let new = photo::add_asset(&mut self.assets, filled);
                                if let Some(m) = doc.layer_mut(l.id) {
                                    m.content = Content::Image { asset: new };
                                }
                                self.cache.clear();
                            }
                        }
                        Content::Text { .. } => {
                            if let Some(Content::Text { fill, .. }) = doc.layer_mut(l.id).map(|m| &mut m.content) {
                                *fill = Fill::Solid(primary);
                            }
                        }
                        Content::Shape { .. } => {
                            if let Some(Content::Shape { fill, kind, stroke, .. }) = doc.layer_mut(l.id).map(|m| &mut m.content) {
                                if matches!(kind, ShapeKind::Line | ShapeKind::Arrow) {
                                    if let Some(s) = stroke {
                                        s.0 = primary;
                                    }
                                } else {
                                    *fill = Some(Fill::Solid(primary));
                                }
                            }
                        }
                    },
                    Some(_) => {}
                    None => doc.background = Some(primary),
                }
            }
            Tool::Gradient => {
                if !click {
                    self.drag = Some(Drag::Gradient { start: c });
                }
            }
            Tool::Picker | Tool::Crop => {}
        }
    }

    /// Leva a pincelada até `pt` (pixels da imagem da camada): só os pixels em volta do trecho novo mudam.
    fn stroke_to(&mut self, pt: [f32; 2]) {
        let Some(Drag::Stroke { id, temp, live, last, ver }) = &mut self.drag else { return };
        let Some(arc) = self.assets.get_mut(temp) else { return };
        self.cache.release(*temp, arc);
        let work = Arc::make_mut(arc);
        if let Some(r) = live.add(work, pt) {
            self.cache.patch(*id, *temp, work, r);
            *ver += 1;
        }
        *last = pt;
    }

    fn drag_to(&mut self, c: [f32; 2], shift: bool, alt: bool, ctrl: bool, view: View) {
        let snap_on = !matches!(self.drag, Some(Drag::Stroke { .. })) && !ctrl;
        let thr = 6.0 / view.zoom;
        let grid = self.show_grid.then(|| nice_step(view.zoom, 24.0));
        let sel = self.selection.clone();
        let Some(doc) = self.doc.as_mut() else { return };
        let mut stroke_pt = None;
        match &mut self.drag {
            Some(Drag::Move { start, originals }) => {
                let (mut dx, mut dy) = (c[0] - start[0], c[1] - start[1]);
                if shift {
                    // Shift: só na horizontal ou na vertical
                    if dx.abs() > dy.abs() {
                        dy = 0.0;
                    } else {
                        dx = 0.0;
                    }
                }
                for (id, x, y) in originals.iter() {
                    if let Some(l) = doc.layer_mut(*id) {
                        l.cx = x + dx;
                        l.cy = y + dy;
                    }
                }
                // guias: bordas e centro da tela e das outras camadas
                if snap_on {
                    let ids: Vec<u64> = originals.iter().map(|o| o.0).collect();
                    let b = ids.iter().filter_map(|i| doc.layer(*i).map(|l| l.bounds())).fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
                    let (xs, ys) = snap_targets(doc, &ids, grid);
                    let best = |mine: [f32; 3], targets: &[f32]| -> Option<(f32, f32)> {
                        let mut out: Option<(f32, f32)> = None;
                        for m in mine {
                            for t in targets {
                                let d = t - m;
                                if d.abs() < thr && out.is_none_or(|o| d.abs() < o.0.abs()) {
                                    out = Some((d, *t));
                                }
                            }
                        }
                        out
                    };
                    let mut guides = Vec::new();
                    if let Some((d, at)) = best([b[0], (b[0] + b[2]) / 2.0, b[2]], &xs) {
                        for id in &ids {
                            if let Some(l) = doc.layer_mut(*id) {
                                l.cx += d;
                            }
                        }
                        guides.push((true, at));
                    }
                    if let Some((d, at)) = best([b[1], (b[1] + b[3]) / 2.0, b[3]], &ys) {
                        for id in &ids {
                            if let Some(l) = doc.layer_mut(*id) {
                                l.cy += d;
                            }
                        }
                        guides.push((false, at));
                    }
                    self.guides = guides;
                }
            }
            Some(Drag::Resize { handle, l0, keep }) => {
                let Some(p) = l0.to_local(c) else { return };
                let h0 = l0.height();
                let (mut x0, mut y0, mut x1, mut y1) = (0.0, 0.0, l0.w, h0);
                let hnd = *handle;
                if matches!(hnd, 0 | 3 | 7) {
                    x0 = p[0].min(x1 - 4.0);
                }
                if matches!(hnd, 1 | 2 | 5) {
                    x1 = p[0].max(x0 + 4.0);
                }
                if matches!(hnd, 0 | 1 | 4) {
                    y0 = p[1].min(y1 - 4.0);
                }
                if matches!(hnd, 2 | 3 | 6) {
                    y1 = p[1].max(y0 + 4.0);
                }
                let is_text = matches!(l0.content, Content::Text { .. });
                // guias: a borda que se mexe gruda nas da tela e das outras camadas (só com a camada reta)
                if snap_on && l0.angle.abs() < 0.01 && !l0.flip_h && !l0.flip_v {
                    let (xs, ys) = snap_targets(doc, &[l0.id], grid);
                    let (ox, oy) = (l0.cx - l0.w / 2.0, l0.cy - h0 / 2.0);
                    let mut guides = Vec::new();
                    let mut snap = |v: &mut f32, off: f32, ts: &[f32], vertical: bool| {
                        if let Some(t) = nearest(*v + off, ts, thr) {
                            *v = t - off;
                            guides.push((vertical, t));
                        }
                    };
                    if matches!(hnd, 0 | 3 | 7) {
                        snap(&mut x0, ox, &xs, true);
                    }
                    if matches!(hnd, 1 | 2 | 5) {
                        snap(&mut x1, ox, &xs, true);
                    }
                    if !is_text && matches!(hnd, 0 | 1 | 4) {
                        snap(&mut y0, oy, &ys, false);
                    }
                    if !is_text && matches!(hnd, 2 | 3 | 6) {
                        snap(&mut y1, oy, &ys, false);
                    }
                    self.guides = guides;
                }
                // Alt: muda a partir do centro (a borda do outro lado acompanha)
                if alt {
                    if matches!(hnd, 0 | 3 | 7) {
                        x1 = l0.w - x0;
                    }
                    if matches!(hnd, 1 | 2 | 5) {
                        x0 = l0.w - x1;
                    }
                    if matches!(hnd, 0 | 1 | 4) {
                        y1 = h0 - y0;
                    }
                    if matches!(hnd, 2 | 3 | 6) {
                        y0 = h0 - y1;
                    }
                    if x1 - x0 < 4.0 {
                        (x0, x1) = (l0.w / 2.0 - 2.0, l0.w / 2.0 + 2.0);
                    }
                    if y1 - y0 < 4.0 {
                        (y0, y1) = (h0 / 2.0 - 2.0, h0 / 2.0 + 2.0);
                    }
                }
                if (*keep || is_text) && hnd < 4 {
                    // proporção: a maior mudança manda, ancorada no canto oposto (ou no centro, com Alt)
                    let k = ((x1 - x0) / l0.w).max((y1 - y0) / h0.max(1e-3));
                    let (nw, nh) = (l0.w * k, h0 * k);
                    if alt {
                        (x0, x1) = ((l0.w - nw) / 2.0, (l0.w + nw) / 2.0);
                        (y0, y1) = ((h0 - nh) / 2.0, (h0 + nh) / 2.0);
                    } else if matches!(hnd, 0 | 3) {
                        x0 = l0.w - nw;
                        x1 = l0.w;
                    } else {
                        x0 = 0.0;
                        x1 = nw;
                    }
                    if alt {
                    } else if matches!(hnd, 0 | 1) {
                        y0 = h0 - nh;
                        y1 = h0;
                    } else {
                        y0 = 0.0;
                        y1 = nh;
                    }
                }
                let mut pts = [tiny_skia::Point::from_xy((x0 + x1) / 2.0, (y0 + y1) / 2.0)];
                l0.transform().map_points(&mut pts);
                let Some(l) = doc.layer_mut(l0.id) else { return };
                l.cx = pts[0].x;
                l.cy = pts[0].y;
                l.w = x1 - x0;
                if is_text {
                    if hnd < 4 {
                        if let (Content::Text { size, .. }, Content::Text { size: s0, .. }) = (&mut l.content, &l0.content) {
                            *size = (s0 * (x1 - x0) / l0.w).max(4.0);
                        }
                    }
                    // a altura do texto acompanha: recentra no lado de cima que ficou parado (com Alt, fica no centro)
                    if !alt {
                        let nh = l.height();
                        let mut top = [tiny_skia::Point::from_xy((x0 + x1) / 2.0, y0 + nh / 2.0)];
                        if matches!(hnd, 0 | 1) {
                            top = [tiny_skia::Point::from_xy((x0 + x1) / 2.0, y1 - nh / 2.0)];
                        }
                        l0.transform().map_points(&mut top);
                        l.cx = top[0].x;
                        l.cy = top[0].y;
                    }
                } else {
                    l.h = y1 - y0;
                }
            }
            Some(Drag::Rotate { l0 }) => {
                let a = (c[1] - l0.cy).atan2(c[0] - l0.cx).to_degrees() + 90.0;
                let a = if shift { (a / 15.0).round() * 15.0 } else { a };
                if let Some(l) = doc.layer_mut(l0.id) {
                    l.angle = ((a + 540.0) % 360.0) - 180.0;
                }
            }
            Some(Drag::Create { id, start }) => {
                let Some(l) = doc.layer_mut(*id) else { return };
                match &l.content {
                    Content::Text { .. } => {
                        let w = (c[0] - start[0]).abs().max(40.0);
                        l.w = w;
                        l.cx = start[0].min(c[0]) + w / 2.0;
                        let h = l.height();
                        l.cy = start[1] + h / 2.0;
                    }
                    Content::Shape { kind: ShapeKind::Line | ShapeKind::Arrow, .. } => {
                        let (dx, dy) = (c[0] - start[0], c[1] - start[1]);
                        let mut ang = dy.atan2(dx).to_degrees();
                        if shift {
                            ang = (ang / 45.0).round() * 45.0;
                        }
                        let len = dx.hypot(dy).max(1.0);
                        l.w = len;
                        l.angle = ang;
                        l.cx = start[0] + ang.to_radians().cos() * len / 2.0;
                        l.cy = start[1] + ang.to_radians().sin() * len / 2.0;
                    }
                    _ => {
                        let (mut w, mut h) = ((c[0] - start[0]).abs().max(1.0), (c[1] - start[1]).abs().max(1.0));
                        if shift {
                            w = w.max(h);
                            h = w;
                        }
                        let sx = if c[0] >= start[0] { 1.0 } else { -1.0 };
                        let sy = if c[1] >= start[1] { 1.0 } else { -1.0 };
                        l.w = w;
                        l.h = h;
                        l.cx = start[0] + sx * w / 2.0;
                        l.cy = start[1] + sy * h / 2.0;
                    }
                }
            }
            Some(Drag::Select { points, .. }) => {
                if points.last().is_none_or(|q| (q[0] - c[0]).hypot(q[1] - c[1]) > 1.0) {
                    points.push(c);
                }
            }
            Some(Drag::Stroke { id, live, last, .. }) => {
                let pt = doc.layer(*id).and_then(|l| photo::to_pixel(l, &live.base, c));
                stroke_pt = pt.filter(|pt| (last[0] - pt[0]).hypot(last[1] - pt[1]) > 1.0);
            }
            _ => {}
        }
        let _ = sel;
        if let Some(pt) = stroke_pt {
            self.stroke_to(pt);
        }
    }

    fn end_drag(&mut self, c: [f32; 2]) {
        self.guides.clear();
        let drag = self.drag.take();
        let secondary = self.secondary;
        let primary = self.primary;
        let sel = self.selection.clone();
        let Some(doc) = self.doc.as_mut() else { return };
        match drag {
            Some(Drag::Create { id, .. }) => {
                // forma de um clique só: fica com um tamanho razoável
                if let Some(l) = doc.layer_mut(id) {
                    if matches!(l.content, Content::Shape { .. }) && l.w < 4.0 {
                        let s = doc_side(doc) * 0.2;
                        if let Some(l) = doc.layer_mut(id) {
                            l.w = s;
                            if !matches!(l.content, Content::Shape { kind: ShapeKind::Line | ShapeKind::Arrow, .. }) {
                                l.h = s;
                            }
                            l.cx += s / 2.0;
                            l.cy += s / 2.0;
                        }
                    }
                }
            }
            Some(Drag::Select { start, points, op }) => {
                let (w, h) = (doc.width, doc.height);
                let r = [start[0], start[1], c[0], c[1]];
                let found = match self.sel_kind {
                    SelKind::Ellipse => photo::Selection::ellipse(w, h, r),
                    SelKind::Lasso => photo::Selection::lasso(w, h, &points),
                    _ => photo::Selection::rect(w, h, r),
                };
                let mut m = match (&self.marquee, op) {
                    (Some(old), photo::SelOp::Add | photo::SelOp::Subtract) => old.clone(),
                    _ => photo::Selection::empty(w, h),
                };
                m.combine(&found, if op == photo::SelOp::Replace { photo::SelOp::Add } else { op });
                self.marquee = (!m.is_empty()).then_some(m);
                self.marquee_ver += 1;
            }
            Some(Drag::Stroke { id, .. }) => {
                // a cópia de trabalho já é a imagem da camada (ou da máscara dela) e não muda mais
                self.last_paint = Some((id, c));
            }
            Some(Drag::Gradient { start }) => {
                let target = sel.first().and_then(|id| doc.layer(*id).cloned()).filter(|l| !l.locked);
                let target = match target {
                    Some(l) => l,
                    None => {
                        let id = doc.new_paint_layer(&tr("Degradê"), &mut self.assets, None);
                        self.selection = vec![id];
                        doc.layer(id).cloned().expect("camada nova")
                    }
                };
                match &target.content {
                    Content::Image { asset } => {
                        if let Some(base) = self.assets.get(asset).cloned() {
                            if let (Some(a), Some(b)) = (photo::to_pixel(&target, &base, start), photo::to_pixel(&target, &base, c)) {
                                let mut g = photo::gradient_fill(&base, a, b, primary, secondary);
                                if let Some(m) = &self.marquee {
                                    g = photo::blend_masked(&base, &g, &photo::selection_in_layer(m, &target, base.width(), base.height()));
                                }
                                if target.lock_alpha {
                                    photo::keep_alpha(&base, &mut g);
                                }
                                remember(&mut self.recent_colors, secondary);
                                remember(&mut self.recent_colors, primary);
                                let new = photo::add_asset(&mut self.assets, g);
                                if let Some(l) = doc.layer_mut(target.id) {
                                    l.content = Content::Image { asset: new };
                                }
                                self.cache.clear();
                            }
                        }
                    }
                    Content::Text { .. } | Content::Shape { .. } => {
                        let h = target.height();
                        if let (Some(a), Some(b)) = (target.to_local(start), target.to_local(c)) {
                            let g = Fill::Linear { a: [a[0] / target.w, a[1] / h], b: [b[0] / target.w, b[1] / h], from: primary, to: secondary };
                            if let Some(l) = doc.layer_mut(target.id) {
                                match &mut l.content {
                                    Content::Text { fill, .. } => *fill = g,
                                    Content::Shape { fill, .. } => *fill = Some(g),
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        self.commit();
    }

    // ------------------------------------------------------------- cortar

    fn start_crop(&mut self) {
        if let Some(d) = &self.doc {
            self.crop = Some([0.0, 0.0, d.width as f32, d.height as f32]);
            self.canvas_w = d.width;
            self.canvas_h = d.height;
        }
    }

    fn apply_crop(&mut self) {
        if let (Some(r), Some(d)) = (self.crop, self.doc.as_mut()) {
            if r != [0.0, 0.0, d.width as f32, d.height as f32] {
                d.crop(r);
                self.fit = true;
                self.commit();
            }
        }
        self.start_crop();
    }

    fn crop_aspect_ratio(&self) -> Option<f32> {
        let d = self.doc.as_ref()?;
        ASPECTS[self.crop_aspect].1.map(|r| if r == 0.0 { d.width as f32 / d.height as f32 } else { r })
    }

    fn apply_aspect(&mut self) {
        let Some(r) = self.crop_aspect_ratio() else { return };
        let Some(c) = self.crop else { return };
        let (w, h) = (c[2] - c[0], c[3] - c[1]);
        let (nw, nh) = if w / h > r { (h * r, h) } else { (w, w / r) };
        let (cx, cy) = ((c[0] + c[2]) / 2.0, (c[1] + c[3]) / 2.0);
        self.crop = Some([cx - nw / 2.0, cy - nh / 2.0, cx + nw / 2.0, cy + nh / 2.0]);
    }

    fn crop_ui(&mut self, ui: &mut Ui, p: &Palette, resp: &egui::Response, view: View) {
        let Some(c) = self.crop else { return };
        let Some((dw, dh)) = self.doc.as_ref().map(|d| (d.width as f32, d.height as f32)) else { return };
        let r = Rect::from_min_max(view.to_screen([c[0], c[1]]), view.to_screen([c[2], c[3]]));
        let img = view.rect;
        let painter = ui.painter();
        let dim = Color32::from_black_alpha(150);
        painter.rect_filled(Rect::from_min_max(img.min, pos2(img.max.x, r.min.y)), 0, dim);
        painter.rect_filled(Rect::from_min_max(pos2(img.min.x, r.max.y), img.max), 0, dim);
        painter.rect_filled(Rect::from_min_max(pos2(img.min.x, r.min.y), pos2(r.min.x, r.max.y)), 0, dim);
        painter.rect_filled(Rect::from_min_max(pos2(r.max.x, r.min.y), pos2(img.max.x, r.max.y)), 0, dim);
        painter.rect_stroke(r, 0, Stroke::new(1.5f32, Color32::WHITE), StrokeKind::Middle);
        let thin = Stroke::new(1.0f32, Color32::from_white_alpha(110));
        for k in [1.0 / 3.0, 2.0 / 3.0] {
            painter.line_segment([pos2(r.min.x + r.width() * k, r.min.y), pos2(r.min.x + r.width() * k, r.max.y)], thin);
            painter.line_segment([pos2(r.min.x, r.min.y + r.height() * k), pos2(r.max.x, r.min.y + r.height() * k)], thin);
        }
        let locked = ASPECTS[self.crop_aspect].1.is_some();
        let handles: Vec<(u8, Pos2)> = [(0, r.left_top()), (1, r.right_top()), (2, r.right_bottom()), (3, r.left_bottom()), (4, r.center_top()), (5, r.right_center()), (6, r.center_bottom()), (7, r.left_center())]
            .into_iter()
            .filter(|(h, _)| *h < 4 || !locked)
            .collect();
        for (h, pt) in &handles {
            let s = if *h < 4 { vec2(13.0, 13.0) } else { vec2(9.0, 9.0) };
            painter.rect_filled(Rect::from_center_size(*pt, s), 2, Color32::WHITE);
            painter.rect_stroke(Rect::from_center_size(*pt, s), 2, Stroke::new(1.0f32, p.accent), StrokeKind::Outside);
        }
        painter.text(r.center_bottom() + vec2(0.0, 14.0), Align2::CENTER_TOP, format!("{} × {}", (c[2] - c[0]).round(), (c[3] - c[1]).round()), FontId::proportional(12.0), Color32::WHITE);
        let hover = |pos: Pos2| handles.iter().find(|(_, pt)| pt.distance(pos) < 12.0).map(|(h, _)| *h).or_else(|| r.contains(pos).then_some(8));
        if let Some(pos) = resp.hover_pos() {
            match hover(pos) {
                Some(0 | 2) => ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe),
                Some(1 | 3) => ui.ctx().set_cursor_icon(CursorIcon::ResizeNeSw),
                Some(4 | 6) => ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical),
                Some(5 | 7) => ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal),
                Some(_) => ui.ctx().set_cursor_icon(CursorIcon::Grab),
                None => {}
            }
        }
        if resp.drag_started_by(egui::PointerButton::Primary) {
            if let Some(pos) = resp.interact_pointer_pos() {
                if let Some(h) = hover(pos) {
                    self.drag = Some(Drag::Crop { handle: h, start_rect: c, start: view.to_canvas(pos) });
                }
            }
        }
        if let (Some(Drag::Crop { handle, start_rect, start }), Some(pos)) = (&self.drag, resp.interact_pointer_pos()) {
            if resp.dragged() {
                let n = view.to_canvas(pos);
                let (dx, dy) = (n[0] - start[0], n[1] - start[1]);
                let mut c = *start_rect;
                let min = 8.0;
                if *handle == 8 {
                    let (w, h) = (c[2] - c[0], c[3] - c[1]);
                    c[0] = (c[0] + dx).clamp(0.0, dw - w);
                    c[1] = (c[1] + dy).clamp(0.0, dh - h);
                    c[2] = c[0] + w;
                    c[3] = c[1] + h;
                } else {
                    if matches!(handle, 0 | 3 | 7) {
                        c[0] = (c[0] + dx).clamp(0.0, c[2] - min);
                    }
                    if matches!(handle, 1 | 2 | 5) {
                        c[2] = (c[2] + dx).clamp(c[0] + min, dw.max(c[0] + min));
                    }
                    if matches!(handle, 0 | 1 | 4) {
                        c[1] = (c[1] + dy).clamp(0.0, c[3] - min);
                    }
                    if matches!(handle, 2 | 3 | 6) {
                        c[3] = (c[3] + dy).clamp(c[1] + min, dh.max(c[1] + min));
                    }
                    if let Some(ratio) = self.crop_aspect_ratio() {
                        c = fix_ratio(c, ratio, *handle, dw, dh);
                    }
                }
                self.crop = Some(c);
            }
        }
        if resp.drag_stopped() && matches!(self.drag, Some(Drag::Crop { .. })) {
            self.drag = None;
        }
        if resp.double_clicked() {
            self.apply_crop();
        }
    }

    // ------------------------------------------------------------- propriedades

    fn properties(&mut self, ui: &mut Ui, p: &Palette) {
        // a largura vem do painel: nada aqui dentro pode passar dela
        // o cartão é desenhado no tamanho do painel (com um Frame, em árabe/urdu/persa ele crescia sobre a imagem)
        let outer = ui.max_rect();
        ui.painter().rect_filled(outer, 8, p.card);
        ui.painter().rect_stroke(outer, 8, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
        let body = outer.shrink(13.0);
        let inner = body.width();
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(body).layout(widgets::down()), |ui| {
            ui.set_clip_rect(body.expand(2.0));
            ui.label(RichText::new(tr("Propriedades")).family(bold()).size(15.0).color(p.text));
            ui.add_space(4.0);
            let mut area = egui::ScrollArea::vertical().id_salt("editor_props").auto_shrink([false, false]).max_width(inner);
            // captura de tela: o painel rolado (CONVER_FOTO_ROLAR=pixels)
            if let Some(y) = std::env::var("CONVER_FOTO_ROLAR").ok().and_then(|v| v.parse::<f32>().ok()) {
                area = area.vertical_scroll_offset(y);
            }
            area.show(ui, |ui| {
                let w = inner - 14.0;
                ui.set_width(w);
                ui.set_max_width(w);
                ui.spacing_mut().slider_width = (w - 150.0).clamp(70.0, 170.0);
                ui.spacing_mut().combo_width = 120.0;
                self.tool_options(ui, p);
                ui.add_space(6.0);
                ui.separator();
                self.layer_options(ui, p);
            });
        });
    }

    fn tool_options(&mut self, ui: &mut Ui, p: &Palette) {
        let name = TOOLS.iter().find(|t| t.0 == self.tool).map(|t| tr(t.1)).unwrap_or_default();
        section(ui, p, &name);
        match self.tool {
            Tool::Move => {
                widgets::hint(ui, p, "Clique para escolher (Ctrl ou Shift para várias), arraste para mover; as alças mudam o tamanho e a de cima gira. Shift trava a proporção e o ângulo; Alt muda a partir do centro e, arrastando a camada, leva uma cópia. Segure Ctrl para soltar das guias.");
                self.align_buttons(ui, p);
            }
            Tool::Text => {
                widgets::hint(ui, p, "Clique para escrever direto na imagem (a caixa cresce com o texto), ou arraste para fazer uma caixa da largura certa, onde o texto quebra. Clique num texto para mudar o que está escrito; arraste ou dê dois cliques para escolher palavras e destacar com uma cor. Esc ou clicar fora termina.");
                self.text_defaults(ui);
            }
            Tool::Shape => {
                ui.horizontal_wrapped(|ui| {
                    for (k, n) in [(ShapeKind::Rect, "Retângulo"), (ShapeKind::Ellipse, "Elipse"), (ShapeKind::Line, "Linha"), (ShapeKind::Arrow, "Seta")] {
                        if ui.selectable_label(self.shape_kind == k, tr(n)).clicked() {
                            self.shape_kind = k;
                        }
                    }
                });
                if !matches!(self.shape_kind, ShapeKind::Line | ShapeKind::Arrow) {
                    widgets::check(ui, &mut self.shape_fill, tr("Preencher com a cor principal"));
                    widgets::check(ui, &mut self.shape_stroke, tr("Borda"));
                    if self.shape_kind == ShapeKind::Rect {
                        num(ui, "Cantos arredondados", &mut self.radius, 0.0..=500.0, " px");
                    }
                }
                num(ui, "Espessura da borda", &mut self.stroke_width, 1.0..=200.0, " px");
                widgets::hint(ui, p, "Arraste na imagem para desenhar. Shift: quadrado, círculo ou linha reta.");
            }
            Tool::Select => {
                ui.horizontal_wrapped(|ui| {
                    for (k, n) in [(SelKind::Rect, "Retângulo"), (SelKind::Ellipse, "Elipse"), (SelKind::Lasso, "Laço"), (SelKind::Wand, "Varinha"), (SelKind::Object, "Objeto (IA)")] {
                        if ui.selectable_label(self.sel_kind == k, tr(n)).clicked() {
                            self.sel_kind = k;
                        }
                    }
                });
                match self.sel_kind {
                    SelKind::Wand => {
                        ui.horizontal(|ui| {
                            ui.label(tr("Tolerância"));
                            ui.add(crate::widgets::Slider::new(&mut self.tolerance, 0.0..=1.0).show_value(false));
                            ui.label(format!("{:.0}%", self.tolerance * 100.0));
                        });
                        widgets::check(ui, &mut self.wand_contiguous, tr("Só a área ligada ao ponto"));
                        widgets::hint(ui, p, "Clique numa cor: escolhe a área de cor parecida, olhando a imagem inteira.");
                    }
                    SelKind::Object => {
                        widgets::hint(ui, p, "Clique numa pessoa ou objeto da foto: a IA escolhe o contorno. Clique de novo para somar partes e Alt-clique para tirar. Enter conclui; Shift-clique começa outro objeto somando.");
                        if self.obj.is_some() {
                            ui.horizontal(|ui| {
                                let (n, m) = self.obj.as_ref().map(|o| (o.pos.len(), o.neg.len())).unwrap_or_default();
                                ui.label(RichText::new(tr(&format!("{} ponto(s) de somar, {} de tirar", n, m))).size(12.5).color(p.muted));
                                if ui.button(tr("Concluir")).clicked() {
                                    self.obj = None;
                                }
                            });
                        }
                    }
                    SelKind::Lasso => {
                        ui.horizontal_wrapped(|ui| {
                            for (k, n) in [(LassoKind::Free, "Livre"), (LassoKind::Polygon, "Poligonal"), (LassoKind::Magnetic, "Magnético")] {
                                if ui.selectable_label(self.lasso_kind == k, tr(n)).clicked() {
                                    self.lasso_kind = k;
                                    self.poly = None;
                                }
                            }
                        });
                        widgets::hint(
                            ui,
                            p,
                            match self.lasso_kind {
                                LassoKind::Free => "Arraste em volta do que quer escolher; solte para fechar.",
                                LassoKind::Polygon => "Clique ponto a ponto. Feche clicando no primeiro ponto, com dois cliques ou Enter; Backspace desfaz o último ponto, Esc cancela.",
                                LassoKind::Magnetic => "Clique na borda do objeto e vá passando o mouse em volta: a linha gruda na borda sozinha. Clique para fixar um ponto onde ela errar; feche no primeiro ponto, com dois cliques ou Enter.",
                            },
                        );
                    }
                    _ => widgets::hint(ui, p, "Arraste para escolher a área."),
                }
                widgets::hint(ui, p, "Shift soma à seleção e Ctrl tira dela. Ctrl+A tudo, Ctrl+D nada, Ctrl+Shift+I inverte.");
                let has = self.marquee.is_some();
                ui.horizontal_wrapped(|ui| {
                    if ui.button(tr("Tudo")).clicked() {
                        if let Some(d) = &self.doc {
                            self.set_marquee(Some(photo::Selection::all(d.width, d.height)));
                        }
                    }
                    if ui.add_enabled(has, egui::Button::new(tr("Inverter"))).clicked() {
                        self.invert_marquee();
                    }
                    if ui.add_enabled(has, egui::Button::new(tr("Desmarcar"))).clicked() {
                        self.set_marquee(None);
                    }
                });
                ui.add_space(6.0);
                section(ui, p, "Borda da seleção");
                ui.add_enabled_ui(has, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(tr("Suavizar"));
                        ui.add(egui::DragValue::new(&mut self.feather_px).range(0.5..=200.0).speed(0.2).suffix(" px"));
                        if ui.button(tr("Aplicar")).clicked() {
                            if let Some(m) = self.marquee.as_mut() {
                                m.feather(self.feather_px);
                            }
                            self.marquee_ver += 1;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr("Expandir / contrair"));
                        ui.add(egui::DragValue::new(&mut self.grow_px).range(-200.0..=200.0).speed(0.2).suffix(" px"));
                        if ui.button(tr("Aplicar")).clicked() {
                            if let Some(m) = self.marquee.as_mut() {
                                m.grow(self.grow_px);
                            }
                            self.marquee_ver += 1;
                        }
                    });
                    widgets::hint(ui, p, "Número positivo aumenta a seleção; negativo diminui.");
                });
                if widgets::check(ui, &mut self.dim_outside, tr("Escurecer o que está fora da seleção")).changed() {
                    self.marquee_tex = None;
                }
                ui.add_space(6.0);
                ui.add_enabled_ui(has, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(tr("Copiar para nova camada (Ctrl+J)")).clicked() {
                            self.selection_to_layer();
                        }
                        if ui.button(tr("Apagar a área (Delete)")).clicked() {
                            self.clear_selected_area();
                        }
                        if ui.button(tr("Virar máscara da camada")).clicked() {
                            self.mask_from_marquee();
                        }
                    });
                });
            }
            Tool::Retouch => {
                ui.horizontal_wrapped(|ui| {
                    for (k, n) in [(photo::Retouch::Blur, "Desfocar"), (photo::Retouch::Sharpen, "Nitidez"), (photo::Retouch::Dodge, "Clarear"), (photo::Retouch::Burn, "Escurecer")] {
                        if ui.selectable_label(self.retouch == k, tr(n)).clicked() {
                            self.retouch = k;
                        }
                    }
                });
                num(ui, "Tamanho", &mut self.brush_size, 1.0..=500.0, " px");
                hardness_slider(ui, &mut self.brush_hardness);
                ui.horizontal(|ui| {
                    ui.label(tr("Força"));
                    ui.add(crate::widgets::Slider::new(&mut self.retouch_strength, 0.05..=1.0).show_value(false));
                    ui.label(format!("{:.0}%", self.retouch_strength * 100.0));
                });
                widgets::hint(ui, p, "Passe o pincel na camada de imagem escolhida: o efeito entra só onde ele passa (e dentro da seleção, se houver).");
            }
            Tool::Brush | Tool::Eraser => {
                num(ui, "Tamanho", &mut self.brush_size, 1.0..=500.0, " px");
                ui.horizontal(|ui| {
                    ui.label(tr("Opacidade"));
                    ui.add(crate::widgets::Slider::new(&mut self.brush_opacity, 0.05..=1.0).show_value(false));
                    ui.label(format!("{:.0}%", self.brush_opacity * 100.0));
                });
                hardness_slider(ui, &mut self.brush_hardness);
                widgets::hint(
                    ui,
                    p,
                    if self.tool == Tool::Brush {
                        "Pinta na camada escolhida se ela for de imagem ou de pintura; se não, cria uma camada de pintura."
                    } else {
                        "Apaga só na camada escolhida (imagem ou pintura), deixando transparente."
                    },
                );
                widgets::hint(ui, p, "[ e ] mudam o tamanho; Shift+[ e Shift+] a dureza; 1 a 0 a opacidade. Shift-clique faz uma linha reta desde o fim da última pincelada; Alt-clique pega a cor.");
            }
            Tool::Bucket => {
                ui.horizontal(|ui| {
                    ui.label(tr("Tolerância"));
                    ui.add(crate::widgets::Slider::new(&mut self.tolerance, 0.0..=1.0).show_value(false));
                    ui.label(format!("{:.0}%", self.tolerance * 100.0));
                });
                widgets::hint(ui, p, "Na imagem, pinta a área de cor parecida; em texto e formas, troca a cor; fora de tudo, pinta o fundo.");
            }
            Tool::Gradient => widgets::hint(ui, p, "Arraste na camada: vai da cor principal à secundária. Em texto e formas vira o preenchimento; sem camada escolhida, cria uma camada."),
            Tool::Picker => widgets::hint(ui, p, "Clique na imagem para pegar a cor como cor principal."),
            Tool::Crop => {
                ui.horizontal_wrapped(|ui| {
                    for (i, (n, _)) in ASPECTS.iter().enumerate() {
                        let label = if i < 2 { tr(n) } else { n.to_string() };
                        if ui.selectable_label(self.crop_aspect == i, label).clicked() {
                            self.crop_aspect = i;
                            self.apply_aspect();
                        }
                    }
                });
                ui.horizontal(|ui| {
                    if widgets::primary(ui, p, "Aplicar recorte", true) {
                        self.apply_crop();
                    }
                    if widgets::secondary(ui, p, "Cancelar", true) {
                        self.start_crop();
                    }
                });
                widgets::hint(ui, p, "Enter ou dois cliques aplicam. As camadas não são cortadas: dá para mover depois.");
                ui.add_space(8.0);
                section(ui, p, "Tamanho da tela");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut self.canvas_w).range(1..=12000).suffix(" px"));
                    ui.label("×");
                    ui.add(egui::DragValue::new(&mut self.canvas_h).range(1..=12000).suffix(" px"));
                });
                if widgets::secondary(ui, p, "Mudar o tamanho da tela", true) {
                    if let Some(d) = self.doc.as_mut() {
                        d.resize_canvas(self.canvas_w, self.canvas_h);
                        self.fit = true;
                    }
                    self.commit();
                    self.start_crop();
                }
                widgets::hint(ui, p, "Aumenta ou diminui a tela em volta do centro, sem esticar as camadas.");
            }
        }
    }

    fn text_defaults(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("Fonte"));
            font_combo(ui, "fonte_padrao", &mut self.font);
            widgets::check(ui, &mut self.bold, tr("Negrito"));
        });
        num(ui, "Tamanho", &mut self.text_size, 4.0..=1000.0, " px");
        let styles = self.text_styles.get_or_insert_with(load_styles);
        if !styles.is_empty() {
            ui.label(tr("Estilo dos textos novos"));
            ui.horizontal_wrapped(|ui| {
                if ui.selectable_label(self.new_text_style.is_none(), tr("Nenhum")).clicked() {
                    self.new_text_style = None;
                }
                for st in styles.iter() {
                    let on = self.new_text_style.as_deref() == Some(st.name.as_str());
                    if ui.selectable_label(on, &st.name).clicked() {
                        self.new_text_style = Some(st.name.clone());
                    }
                }
            });
        }
    }

    fn align_buttons(&mut self, ui: &mut Ui, p: &Palette) {
        let n = self.selection.len();
        ui.add_space(6.0);
        ui.label(RichText::new(if n > 1 { tr("Alinhar entre as camadas escolhidas") } else { tr("Alinhar na tela") }).size(12.5).color(p.muted));
        let mut act: Option<photo::Align> = None;
        let mut dist: Option<bool> = None;
        ui.add_enabled_ui(n > 0, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (a, tip) in [
                    (photo::Align::Left, "Alinhar à esquerda"),
                    (photo::Align::CenterH, "Centralizar na horizontal"),
                    (photo::Align::Right, "Alinhar à direita"),
                    (photo::Align::Top, "Alinhar no topo"),
                    (photo::Align::Middle, "Centralizar na vertical"),
                    (photo::Align::Bottom, "Alinhar na base"),
                ] {
                    let (r, resp) = ui.allocate_exact_size(vec2(34.0, 28.0), Sense::click());
                    let resp = resp.on_hover_text(tr(tip));
                    let on = ui.is_enabled();
                    ui.painter().rect_filled(r, 4, if resp.hovered() && on { p.accent_soft } else { p.input });
                    ui.painter().rect_stroke(r, 4, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
                    align_icon(ui.painter(), a, r.center(), if on { p.text } else { p.muted });
                    if resp.clicked() && on {
                        act = Some(a);
                    }
                }
            });
        });
        ui.add_enabled_ui(n >= 3, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("Distribuir na horizontal")).clicked() {
                    dist = Some(true);
                }
                if ui.button(tr("Na vertical")).clicked() {
                    dist = Some(false);
                }
            });
        });
        let sel = self.selection.clone();
        if let Some(d) = self.doc.as_mut() {
            if let Some(a) = act {
                photo::align(d, &sel, a);
            }
            if let Some(h) = dist {
                photo::distribute(d, &sel, h);
            }
        }
    }

    fn layer_options(&mut self, ui: &mut Ui, p: &Palette) {
        let n = self.selection.len();
        if n == 0 {
            section(ui, p, "Imagem");
            if let Some(d) = self.doc.as_mut() {
                ui.label(format!("{} × {} px", d.width, d.height));
                ui.horizontal(|ui| {
                    ui.label(tr("Fundo"));
                    let mut transparent = d.background.is_none();
                    widgets::check(ui, &mut transparent, tr("Transparente"));
                    if transparent {
                        d.background = None;
                    } else {
                        let mut c = c32(d.background.unwrap_or([255; 4]));
                        egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::Opaque);
                        d.background = Some(arr(c));
                    }
                });
            }
            limit_row(ui, &mut self.limit_on, &mut self.limit_mb);
            widgets::hint(ui, p, "Escolha uma camada para ver e mudar as propriedades dela.");
            return;
        }
        if n > 1 {
            section(ui, p, &tr(&format!("{} camadas escolhidas", n)));
            self.align_buttons(ui, p);
            return;
        }
        let id = self.selection[0];
        let focus = std::mem::take(&mut self.focus_text);
        let mut ai_action: Option<AiKind> = None;
        let mut mask_action: Option<u8> = None;
        let has_marquee = self.marquee.is_some();
        let edit_mask = &mut self.edit_mask;
        let text_edit = &mut self.text_edit;
        let styles = self.text_styles.get_or_insert_with(load_styles);
        let style_name = &mut self.style_name;
        let mut style_act: Option<(u8, usize)> = None;
        let Some(doc) = self.doc.as_mut() else { return };
        let Some(l) = doc.layer_mut(id) else { return };
        section(ui, p, &l.name.clone());
        ui.add_enabled_ui(!l.locked, |ui| {
            ui.horizontal(|ui| {
                ui.label("X");
                ui.add(egui::DragValue::new(&mut l.cx).speed(1.0).max_decimals(0));
                ui.label("Y");
                ui.add(egui::DragValue::new(&mut l.cy).speed(1.0).max_decimals(0));
            });
            ui.horizontal(|ui| {
                ui.label(tr("L"));
                ui.add(egui::DragValue::new(&mut l.w).range(1.0..=50000.0).speed(1.0).max_decimals(0));
                if !matches!(l.content, Content::Text { .. }) {
                    ui.label(tr("A"));
                    ui.add(egui::DragValue::new(&mut l.h).range(1.0..=50000.0).speed(1.0).max_decimals(0));
                }
                ui.add(crate::ico::img_c("girar", 15.0, p.muted)).on_hover_text(tr("Giro"));
                ui.add(egui::DragValue::new(&mut l.angle).range(-180.0..=180.0).speed(0.5).suffix("°").max_decimals(1));
            });
            ui.horizontal_wrapped(|ui| {
                if crate::ico::labeled(ui, "espelhar_h", "Espelhar", l.flip_h).clicked() {
                    l.flip_h = !l.flip_h;
                }
                if crate::ico::labeled(ui, "espelhar_v", "Virar", l.flip_v).clicked() {
                    l.flip_v = !l.flip_v;
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("Opacidade"));
                let mut o = l.opacity * 100.0;
                ui.add(crate::widgets::Slider::new(&mut o, 0.0..=100.0).show_value(false));
                ui.label(format!("{o:.0}%"));
                l.opacity = o / 100.0;
            });
            ui.horizontal(|ui| {
                ui.label(tr("Mesclagem"));
                let cur = photo::BLENDS.iter().find(|b| b.0 == l.blend).map(|b| tr(b.1)).unwrap_or_default();
                egui::ComboBox::from_id_salt("editor_mescla").wrap_mode(egui::TextWrapMode::Truncate).selected_text(cur).show_ui(ui, |ui| {
                    for (b, n) in photo::BLENDS {
                        ui.selectable_value(&mut l.blend, *b, tr(n));
                    }
                });
            });
            if l.is_image() {
                widgets::check(ui, &mut l.lock_alpha, tr("Travar a transparência (pintar só onde já tem pixel)"));
            }
            ui.add_space(6.0);
            let box_w = l.w;
            match &mut l.content {
                Content::Text { text, font, size, bold, fill, align, spacing, accent, spans } => {
                    section(ui, p, "Texto");
                    // destaque antigo (*asteriscos*): vira cores por trecho
                    photo::normalize_parts(text, accent, spans);
                    let before = text.clone();
                    let r = ui.add(egui::TextEdit::multiline(text).desired_rows(3).desired_width(ui.available_width()));
                    // as cores andam junto com as letras
                    if *text != before && !spans.is_empty() {
                        photo::shift_spans(&before, text, spans);
                    }
                    // a camada leva o nome do texto, enquanto ninguém deu outro nome a ela
                    if *text != before && (l.name == auto_name(&before) || l.name == tr("Texto")) {
                        // o nome não leva os asteriscos do destaque
                        l.name = auto_name(text);
                    }
                    if r.lost_focus() {
                        *text_edit = None;
                    }
                    if focus {
                        r.request_focus();
                        let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(text.chars().count()));
                        if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                            st.cursor.set_char_range(Some(all));
                            st.store(ui.ctx(), r.id);
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("Fonte"));
                        font_combo(ui, "fonte_camada", font);
                        widgets::check(ui, bold, tr("Negrito"));
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr("Tamanho"));
                        ui.add(egui::DragValue::new(size).range(4.0..=2000.0).speed(0.5).suffix(" px").max_decimals(1));
                        if ui.button(tr("Encaixar na largura")).on_hover_text(tr("A linha mais comprida passa a ocupar a largura da caixa (as quebras de linha continuam onde estão)")).clicked() {
                            *size = photo::fit_text_size(text, font, *bold, box_w, *spacing, None);
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("Alinhamento"));
                        for (a, n) in [(TextAlign::Left, "Esquerda"), (TextAlign::Center, "Centro"), (TextAlign::Right, "Direita")] {
                            if ui.selectable_label(*align == a, tr(n)).clicked() {
                                *align = a;
                            }
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr("Entrelinhas"));
                        ui.add(crate::widgets::Slider::new(spacing, 0.6..=2.5).show_value(false));
                    });
                    fill_editor(ui, fill);
                    // cores de algumas letras: escolhidas no próprio texto da imagem
                    if !spans.is_empty() && ui.button(tr("Tirar as cores das palavras")).clicked() {
                        spans.clear();
                    }
                    widgets::hint(ui, p, "Para colorir só algumas palavras, escolha-as no próprio texto da imagem (arraste ou dois cliques) e clique numa cor da barrinha que aparece em cima dele.");
                    // estilos salvos
                    section(ui, p, "Estilos de texto");
                    if styles.is_empty() {
                        widgets::hint(ui, p, "Salve o visual deste texto (fonte, cores, contorno, sombra e brilho) para usar de novo com um clique.");
                    }
                    if !styles.is_empty() {
                        ui.horizontal_wrapped(|ui| {
                            for (i, st) in styles.iter().enumerate() {
                                let b = ui.button(&st.name).on_hover_text(tr("Aplicar neste texto (clique direito: apagar)"));
                                if b.clicked() {
                                    style_act = Some((0, i));
                                }
                                b.context_menu(|ui| {
                                    if ui.button(tr("Apagar estilo")).clicked() {
                                        style_act = Some((1, i));
                                        ui.close_menu();
                                    }
                                });
                            }
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(style_name).desired_width(140.0).hint_text(tr("Nome do estilo")));
                        if ui.add_enabled(!style_name.trim().is_empty(), egui::Button::new(tr("Salvar estilo"))).clicked() {
                            style_act = Some((2, 0));
                        }
                    });
                }
                Content::Shape { kind, fill, stroke, radius } => {
                    section(ui, p, "Forma");
                    let line = matches!(kind, ShapeKind::Line | ShapeKind::Arrow);
                    if !line {
                        let mut on = fill.is_some();
                        ui.horizontal(|ui| {
                            widgets::check(ui, &mut on, tr("Preenchimento"));
                        });
                        if on && fill.is_none() {
                            *fill = Some(Fill::Solid([255, 255, 255, 255]));
                        }
                        if !on {
                            *fill = None;
                        }
                        if let Some(f) = fill {
                            fill_editor(ui, f);
                        }
                    }
                    let mut on = stroke.is_some();
                    ui.horizontal(|ui| {
                        widgets::check(ui, &mut on, tr(if line { "Cor da linha" } else { "Borda" }));
                        if on && stroke.is_none() {
                            *stroke = Some(([0, 0, 0, 255], 6.0));
                        }
                        if !on {
                            *stroke = None;
                        }
                        if let Some((c, _)) = stroke {
                            let mut col = c32(*c);
                            egui::color_picker::color_edit_button_srgba(ui, &mut col, egui::color_picker::Alpha::OnlyBlend);
                            *c = arr(col);
                        }
                    });
                    if let Some((_, w)) = stroke {
                        num(ui, "Espessura", w, 0.5..=500.0, " px");
                    }
                    if *kind == ShapeKind::Rect {
                        num(ui, "Cantos arredondados", radius, 0.0..=2000.0, " px");
                    }
                }
                Content::Image { .. } => {
                    egui::CollapsingHeader::new(RichText::new(tr("Luz e cor")).family(bold()).size(13.5)).default_open(!l.adjust.is_identity()).show(ui, |ui| {
                        adjust_editor(ui, p, &mut l.adjust);
                    });
                    section(ui, p, "Inteligência artificial");
                    match &self.ai_busy {
                        Some(msg) => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new(tr(msg)).size(12.5).color(p.muted));
                            });
                        }
                        None => {
                            ui.horizontal_wrapped(|ui| {
                                for (k, n, tip) in [
                                    (AiKind::RemoveBg, "Remover fundo", "Tira o fundo desta camada, deixando transparente"),
                                    (AiKind::RemoveBgDetailed, "Remover fundo (detalhado)", "Como \"Remover fundo\", com outro modelo de IA (BiRefNet), que acerta melhor cabelo e mãos em movimento, mas é bem mais lento e é baixado na primeira vez (224 MB)"),
                                    (AiKind::Upscale, "Ampliar 2×", "Mais pixels e mais nitidez (Real-ESRGAN); a camada fica do mesmo tamanho na tela"),
                                    (AiKind::Restore, "Restaurar rosto", "Recupera rostos borrados ou gastos (GFPGAN)"),
                                    (AiKind::Colorize, "Colorir", "Dá cor a uma foto em preto e branco (DDColor)"),
                                ] {
                                    if ui.button(tr(n)).on_hover_text(tr(tip)).clicked() {
                                        ai_action = Some(k);
                                    }
                                }
                            });
                        }
                    }
                }
            }
            ui.add_space(6.0);
            section(ui, p, "Máscara");
            ui.horizontal_wrapped(|ui| {
                match l.mask {
                    None => {
                        if ui.button(tr(if has_marquee { "Máscara da seleção" } else { "Adicionar máscara" })).clicked() {
                            mask_action = Some(1);
                        }
                    }
                    Some(_) => {
                        ui.toggle_value(edit_mask, tr("Pintar na máscara"));
                        if ui.button(tr("Inverter")).clicked() {
                            mask_action = Some(2);
                        }
                        if ui.button(tr("Tirar máscara")).clicked() {
                            mask_action = Some(3);
                        }
                    }
                }
            });
            if l.mask.is_some() {
                widgets::hint(ui, p, "Com \"Pintar na máscara\" ligado, o pincel com cor escura esconde e com cor clara (ou a borracha) mostra de volta.");
            }
            widgets::check(ui, &mut l.clip, tr("Máscara de recorte: só aparece em cima da camada de baixo"));
            ui.add_space(6.0);
            section(ui, p, "Efeitos");
            let mut on = l.shadow.is_some();
            let side = l.w.min(l.height()).max(10.0);
            ui.horizontal(|ui| {
                widgets::check(ui, &mut on, tr("Sombra"));
                if on && l.shadow.is_none() {
                    l.shadow = Some(Shadow { color: [0, 0, 0, 140], dx: side * 0.03 + 2.0, dy: side * 0.03 + 2.0, blur: side * 0.05 + 2.0 });
                }
                if !on {
                    l.shadow = None;
                }
                if let Some(s) = &mut l.shadow {
                    let mut c = c32(s.color);
                    egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::OnlyBlend);
                    s.color = arr(c);
                }
            });
            if let Some(s) = &mut l.shadow {
                ui.horizontal(|ui| {
                    ui.label(tr("Distância"));
                    ui.add(egui::DragValue::new(&mut s.dx).speed(0.5).prefix("x "));
                    ui.add(egui::DragValue::new(&mut s.dy).speed(0.5).prefix("y "));
                });
                num(ui, "Desfoque", &mut s.blur, 0.0..=300.0, " px");
            }
            let mut on = l.outline.is_some();
            ui.horizontal(|ui| {
                widgets::check(ui, &mut on, tr("Contorno"));
                if on && l.outline.is_none() {
                    l.outline = Some(Outline { color: [255, 255, 255, 255], width: (side * 0.02).max(2.0) });
                }
                if !on {
                    l.outline = None;
                }
                if let Some(o) = &mut l.outline {
                    let mut c = c32(o.color);
                    egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::OnlyBlend);
                    o.color = arr(c);
                }
            });
            if let Some(o) = &mut l.outline {
                num(ui, "Largura do contorno", &mut o.width, 0.5..=300.0, " px");
            }
            let mut on = l.glow.is_some();
            ui.horizontal(|ui| {
                widgets::check(ui, &mut on, tr("Brilho externo"));
                if on && l.glow.is_none() {
                    l.glow = Some(photo::Glow { color: [255, 230, 80, 220], size: (side * 0.06).max(6.0) });
                }
                if !on {
                    l.glow = None;
                }
                if let Some(g) = &mut l.glow {
                    let mut c = c32(g.color);
                    egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::OnlyBlend);
                    g.color = arr(c);
                }
            });
            if let Some(g) = &mut l.glow {
                num(ui, "Tamanho do brilho", &mut g.size, 1.0..=300.0, " px");
            }
            num(ui, "Desfocar a camada", &mut l.blur, 0.0..=200.0, " px");
        });
        // estilos: aplicar, apagar ou salvar (fora do painel, que segura a camada)
        match style_act {
            Some((0, i)) => {
                if let Some(st) = styles.get(i) {
                    st.apply(l);
                }
            }
            Some((1, i)) => {
                if i < styles.len() {
                    styles.remove(i);
                    save_styles(styles);
                }
            }
            Some((2, _)) => {
                let name = style_name.trim().to_string();
                if let Some(st) = photo::TextStyle::from_layer(&name, l) {
                    // mesmo nome: substitui
                    styles.retain(|s| s.name != name);
                    styles.push(st);
                    save_styles(styles);
                    style_name.clear();
                }
            }
            _ => {}
        }
        ui.add_space(6.0);
        self.align_buttons(ui, p);
        if let Some(k) = ai_action {
            self.run_ai(id, k);
        }
        match mask_action {
            Some(1) => {
                if self.marquee.is_some() {
                    self.mask_from_marquee();
                } else {
                    self.add_mask(id, None);
                }
            }
            Some(2) => self.invert_mask(id),
            Some(3) => {
                if let Some(l) = self.doc.as_mut().and_then(|d| d.layer_mut(id)) {
                    l.mask = None;
                }
                self.edit_mask = false;
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------- camadas

    fn update_thumbs(&mut self, ctx: &egui::Context) {
        let Some(doc) = &self.doc else { return };
        let mut keep = Vec::new();
        for l in &doc.layers {
            keep.push(l.id);
            // sem a posição: mover a camada não refaz a miniatura
            let mut k = l.clone();
            k.cx = 0.0;
            k.cy = 0.0;
            let key = serde_json::to_string(&k).unwrap_or_default();
            if self.thumbs.get(&l.id).is_some_and(|t| t.0 == key) {
                continue;
            }
            if let Some(pm) = photo::layer_thumb(l, &self.assets, THUMB.x * 2.0, THUMB.y * 2.0, &mut self.thumb_cache) {
                let ci = egui::ColorImage::from_rgba_premultiplied([pm.width() as usize, pm.height() as usize], pm.data());
                let tex = ctx.load_texture(format!("camada_{}", l.id), ci, egui::TextureOptions::LINEAR);
                self.thumbs.insert(l.id, (key, tex));
            }
        }
        // máscaras: cinza (o alfa da máscara vira o brilho)
        for l in &doc.layers {
            let Some(m) = l.mask else { continue };
            let key = format!("mascara{m}");
            keep.push(m | MASK_BIT);
            if self.thumbs.get(&(m | MASK_BIT)).is_some_and(|t| t.0 == key) {
                continue;
            }
            let Some(a) = self.assets.get(&m) else { continue };
            let k = (THUMB.y * 2.0 / a.width().max(a.height()) as f32).min(1.0);
            let (w, h) = (((a.width() as f32 * k) as usize).max(1), ((a.height() as f32 * k) as usize).max(1));
            let mut px = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                for x in 0..w {
                    let v = a.pixel((x as f32 / k) as u32, (y as f32 / k) as u32).map(|c| c.alpha()).unwrap_or(0);
                    px.extend([v, v, v, 255]);
                }
            }
            let ci = egui::ColorImage::from_rgba_unmultiplied([w, h], &px);
            self.thumbs.insert(m | MASK_BIT, (key, ctx.load_texture(format!("mascara_{m}"), ci, egui::TextureOptions::LINEAR)));
        }
        self.thumbs.retain(|id, _| keep.contains(id));
    }

    fn layers_panel(&mut self, ui: &mut Ui, p: &Palette) {
        self.update_thumbs(ui.ctx());
        let outer = ui.max_rect();
        let (inner, height) = (outer.width() - 22.0, outer.height() - 22.0);
        egui::Frame::default().fill(p.card).stroke(Stroke::new(1.0f32, p.border)).corner_radius(8).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            ui.set_width(inner);
            ui.set_height(height);
            ui.set_max_width(inner);
            ui.label(RichText::new(tr("Camadas")).family(bold()).size(15.0).color(p.text));
            let icon_btn = |ui: &mut Ui, glyph: char, tip: &str, on: bool| icon_button(ui, p, glyph, tip, on).clicked();
            let n_sel = self.selection.len();
            let grouped_sel = self.selected_group().is_some();
            let first_layer = self.selection.first().and_then(|id| self.doc.as_ref().and_then(|d| d.layer(*id)));
            let (first_locked, first_alpha) = (first_layer.is_some_and(|l| l.locked), first_layer.filter(|l| l.is_image()).map(|l| l.lock_alpha));
            let mut menu_act: Option<LayerAct> = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.with_layout(widgets::back(Align::Center), |ui| {
                    let has = !self.selection.is_empty();
                    // ⋯: o mesmo menu do clique direito numa camada
                    let more = icon_button(ui, p, '\u{E712}', "Mais ações da camada", has);
                    let popup = egui::Id::new("foto_camada_mais");
                    if more.clicked() {
                        ui.memory_mut(|m| m.toggle_popup(popup));
                    }
                    egui::popup_below_widget(ui, popup, &more, egui::PopupCloseBehavior::CloseOnClick, |ui| {
                        ui.set_min_width(240.0);
                        if let Some(a) = layer_menu(ui, n_sel, first_locked, first_alpha, grouped_sel) {
                            menu_act = Some(a);
                        }
                    });
                    if icon_btn(ui, '\u{E74D}', "Apagar camada (Delete)", has) {
                        self.delete_selected();
                    }
                    if icon_btn(ui, '\u{E8C8}', "Duplicar camada (Ctrl+J)", has) {
                        self.duplicate();
                    }
                    let grouped = self.selected_group().is_some();
                    if grouped {
                        if icon_btn(ui, '\u{E8B7}', "Desagrupar (Ctrl+Shift+G)", true) {
                            self.ungroup_selected();
                        }
                    } else if icon_btn(ui, '\u{E8F4}', "Agrupar (Ctrl+G)", has) {
                        self.group_selected();
                    }
                    if icon_btn(ui, '\u{E74B}', "Descer", has) {
                        self.move_layer(false);
                    }
                    if icon_btn(ui, '\u{E74A}', "Subir", has) {
                        self.move_layer(true);
                    }
                    if icon_btn(ui, '\u{E710}', "Nova camada de pintura", true) {
                        let above = self.selection.first().copied();
                        let name = tr("Pintura");
                        if let Some(d) = self.doc.as_mut() {
                            let id = d.new_paint_layer(&name, &mut self.assets, above);
                            self.selection = vec![id];
                        }
                    }
                });
            });
            ui.add_space(4.0);
            let ctrl = ui.input(|i| i.modifiers.command || i.modifiers.shift);
            let (cmd, shift_k, alt) = ui.input(|i| (i.modifiers.command, i.modifiers.shift, i.modifiers.alt));
            let mut select: Option<Vec<u64>> = None;
            let mut solo_click: Option<u64> = None;
            let mut pixels: Option<(u64, bool)> = None;
            let mut rename_done = false;
            // linhas desenhadas: (camada ou grupo, retângulo), para soltar uma camada arrastada
            let mut rows: Vec<(Option<u64>, Option<u64>, Rect)> = Vec::new();
            let mut drop_at: Option<f32> = None;
            let mut start_drag: Option<u64> = None;
            let mut toggle_mask_edit: Option<u64> = None;
            let touch = widgets::touch();
            let dragging = self.layer_drag;
            egui::ScrollArea::vertical().id_salt("editor_camadas").auto_shrink([false, false]).show(ui, |ui| {
                let Some(doc) = self.doc.as_mut() else { return };
                // mudou de lugar na lista: a linha desliza da posição antiga até a nova
                let top = ui.min_rect().top();
                let actx = ui.ctx().clone();
                let slide = |key: u64, r: Rect| -> Rect {
                    let rel = r.min.y - top;
                    let shown = actx.animate_value_with_time(egui::Id::new(("camada_linha", key)), rel, 0.16);
                    r.translate(vec2(0.0, shown - rel))
                };
                let order: Vec<(u64, Option<u64>)> = doc.layers.iter().rev().map(|l| (l.id, l.group)).collect();
                let mut seen_groups: Vec<u64> = Vec::new();
                for (id, group) in order {
                    // cabeçalho do grupo, antes da primeira camada dele
                    if let Some(g) = group {
                        if !seen_groups.contains(&g) {
                            seen_groups.push(g);
                            let members: Vec<u64> = doc.layers.iter().filter(|l| l.group == Some(g)).map(|l| l.id).collect();
                            let all_sel = members.iter().all(|m| self.selection.contains(m));
                            let Some(gr) = doc.groups.iter_mut().find(|x| x.id == g) else { continue };
                            let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                            rows.push((None, Some(g), row));
                            let row = slide(g | (1 << 62), row);
                            if all_sel {
                                ui.painter().rect_filled(row, 4, p.accent_soft);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(row, 4, p.input);
                            }
                            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(row.shrink2(vec2(4.0, 2.0))).layout(widgets::fwd(Align::Center)));
                            let eye = child.add(egui::Button::image(crate::ico::img_c('\u{E7B3}', 15.0, if gr.visible { p.text } else { p.muted })).small().frame(false));
                            if !gr.visible {
                                let r = eye.rect.shrink(3.0);
                                child.painter().line_segment([r.left_bottom(), r.right_top()], Stroke::new(1.5f32, p.muted));
                            }
                            if eye.on_hover_text(tr(if gr.visible { "Esconder" } else { "Mostrar" })).clicked() {
                                gr.visible = !gr.visible;
                            }
                            let lock = if gr.locked { '\u{E72E}' } else { '\u{E785}' };
                            if child.add(egui::Button::image(crate::ico::img_c(lock, 15.0, if gr.locked { p.text } else { p.muted })).small().frame(false)).on_hover_text(tr("Travar")).clicked() {
                                gr.locked = !gr.locked;
                            }
                            let arrow = if gr.collapsed { '\u{E76C}' } else { '\u{E70D}' };
                            if child.add(egui::Button::image(crate::ico::img(arrow, 10.0)).small().frame(false)).on_hover_text(tr("Abrir ou fechar o grupo")).clicked() {
                                gr.collapsed = !gr.collapsed;
                            }
                            child.add(crate::ico::img_c('\u{E8B7}', 15.0, p.muted));
                            match &mut self.renaming {
                                Some((rid, name)) if *rid == g => {
                                    let r = child.add(egui::TextEdit::singleline(name).desired_width(child.available_width()));
                                    if std::mem::take(&mut self.rename_focus) {
                                        r.request_focus();
                                    }
                                    // Enter ou clicar fora salva; Esc desiste
                                    if r.lost_focus() {
                                        if !child.input(|i| i.key_pressed(egui::Key::Escape)) && !name.trim().is_empty() {
                                            gr.name = name.trim().to_string();
                                        }
                                        rename_done = true;
                                    }
                                }
                                _ => {
                                    child.add(egui::Label::new(RichText::new(&gr.name).family(bold()).color(p.text)).truncate().selectable(false));
                                }
                            }
                            if resp.double_clicked() {
                                self.renaming = Some((g, gr.name.clone()));
                                self.rename_focus = true;
                            } else if resp.clicked() {
                                select = Some(members);
                            }
                        }
                        if doc.group(g).is_some_and(|gr| gr.collapsed) {
                            continue;
                        }
                    }
                    let Some(l) = doc.layer_mut(id) else { continue };
                    let selected = self.selection.contains(&id);
                    // no toque, arrastar a linha rola a lista; a camada muda de lugar pela alça (≡) da ponta
                    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), THUMB.y + 8.0), if touch { Sense::click() } else { Sense::click_and_drag() });
                    rows.push((Some(id), group, row));
                    let row = slide(id, row);
                    if selected {
                        ui.painter().rect_filled(row, 4, p.accent_soft);
                    } else if resp.hovered() && !touch {
                        ui.painter().rect_filled(row, 4, p.input);
                    }
                    if resp.drag_started() {
                        start_drag = Some(id);
                    }
                    let grip_w = if touch { 34.0 } else { 0.0 };
                    if touch {
                        let grip = if widgets::rtl() { Rect::from_min_max(row.min, pos2(row.min.x + grip_w, row.max.y)) } else { Rect::from_min_max(pos2(row.max.x - grip_w, row.min.y), row.max) };
                        let g = ui.interact(grip, egui::Id::new(("camada_alca", id)), Sense::drag());
                        let c = grip.center();
                        let col = if g.dragged() { p.accent } else { p.muted };
                        for dy in [-5.0, 0.0, 5.0] {
                            ui.painter().line_segment([pos2(c.x - 7.0, c.y + dy), pos2(c.x + 7.0, c.y + dy)], Stroke::new(1.5f32, col));
                        }
                        if g.drag_started() {
                            start_drag = Some(id);
                        }
                    }
                    // a que está sendo arrastada fica apagada no lugar antigo (a cópia segue o dedo)
                    if dragging == Some(id) {
                        ui.painter().rect_filled(row, 4, p.bg.gamma_multiply(0.6));
                    }
                    let indent = if group.is_some() { 16.0 } else { 4.0 };
                    let (lead, tail) = if widgets::rtl() { (4.0 + grip_w, indent) } else { (indent, 4.0 + grip_w) };
                    let inner_row = Rect::from_min_max(row.min + vec2(lead, 3.0), row.max - vec2(tail, 3.0));
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner_row).layout(widgets::fwd(Align::Center)));
                    // o mesmo olho nos dois estados (escondida: apagado e riscado), para sempre dar para clicar de volta
                    let eye = child
                        .add(egui::Button::image(crate::ico::img_c('\u{E7B3}', 15.0, if l.visible { p.text } else { p.muted })).small().frame(false))
                        .on_hover_text(tr(if l.visible { "Esconder" } else { "Mostrar" }));
                    if !l.visible {
                        let r = eye.rect.shrink(3.0);
                        child.painter().line_segment([r.left_bottom(), r.right_top()], Stroke::new(1.5f32, p.muted));
                    }
                    if eye.clicked() {
                        // Alt-clique: só esta camada (de novo, volta como estava)
                        if alt {
                            solo_click = Some(id);
                        } else {
                            l.visible = !l.visible;
                        }
                    }
                    let lock = if l.locked { '\u{E72E}' } else { '\u{E785}' };
                    if child.add(egui::Button::image(crate::ico::img_c(lock, 15.0, if l.locked { p.text } else { p.muted })).small().frame(false)).on_hover_text(tr("Travar")).clicked() {
                        l.locked = !l.locked;
                    }
                    if l.lock_alpha && l.is_image() {
                        let (r, _) = child.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                        widgets::checkerboard(child.painter(), r);
                        child.painter().rect_stroke(r, 1, Stroke::new(1.0f32, p.text), StrokeKind::Outside);
                        child.interact(r, egui::Id::new(("alfa_travado", id)), Sense::hover()).on_hover_text(tr("Transparência travada"));
                    }
                    if l.clip {
                        child.label(RichText::new("↳").color(p.muted)).on_hover_text(tr("Máscara de recorte"));
                    }
                    // miniatura: o que a camada tem, sobre o xadrez da transparência
                    let (tr_rect, thumb) = child.allocate_exact_size(THUMB, Sense::hover());
                    thumb.on_hover_text(tr("Ctrl+clique: selecionar o contorno da camada"));
                    widgets::checkerboard(child.painter(), tr_rect);
                    if p.dark {
                        child.painter().rect_filled(tr_rect, 0, Color32::from_black_alpha(150));
                    }
                    if let Some((_, tex)) = self.thumbs.get(&id) {
                        let size = widgets::fit((tex.size()[0] as f32, tex.size()[1] as f32), THUMB);
                        child.painter().image(tex.id(), Rect::from_center_size(tr_rect.center(), size), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    let editing_mask = self.edit_mask && selected && l.mask.is_some();
                    child.painter().rect_stroke(tr_rect, 2, Stroke::new(if selected && !editing_mask { 1.5f32 } else { 1.0f32 }, if selected && !editing_mask { p.accent } else { p.border }), StrokeKind::Outside);
                    // máscara: miniatura cinza (branco mostra, preto esconde); clicar liga e desliga a pintura nela
                    if let Some(m) = l.mask {
                        let (mr, mresp) = child.allocate_exact_size(vec2(THUMB.y, THUMB.y), Sense::click());
                        child.painter().rect_filled(mr, 0, Color32::BLACK);
                        if let Some((_, tex)) = self.thumbs.get(&(m | MASK_BIT)) {
                            child.painter().image(tex.id(), mr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        }
                        child.painter().rect_stroke(mr, 2, Stroke::new(if editing_mask { 1.5f32 } else { 1.0f32 }, if editing_mask { p.accent } else { p.border }), StrokeKind::Outside);
                        if mresp.on_hover_text(tr("Pintar na máscara")).clicked() {
                            toggle_mask_edit = Some(id);
                        }
                    }
                    match &mut self.renaming {
                        Some((rid, name)) if *rid == id => {
                            let r = child.add(egui::TextEdit::singleline(name).desired_width(child.available_width()));
                            if std::mem::take(&mut self.rename_focus) {
                                r.request_focus();
                            }
                            // Enter ou clicar fora salva; Esc desiste
                            if r.lost_focus() {
                                if !child.input(|i| i.key_pressed(egui::Key::Escape)) && !name.trim().is_empty() {
                                    l.name = name.trim().to_string();
                                }
                                rename_done = true;
                            }
                        }
                        _ => {
                            child.add(egui::Label::new(RichText::new(&l.name).color(if l.visible { p.text } else { p.muted })).truncate().selectable(false));
                        }
                    }
                    let on_thumb = resp.interact_pointer_pos().is_some_and(|q| tr_rect.contains(q));
                    if resp.double_clicked() {
                        self.renaming = Some((id, l.name.clone()));
                        self.rename_focus = true;
                    } else if resp.clicked() && cmd && on_thumb {
                        pixels = Some((id, shift_k));
                    } else if resp.clicked() {
                        select = Some(vec![id]);
                    }
                    // clique direito: escolhe a camada (se não estava) e abre o menu dela
                    if resp.secondary_clicked() && !selected {
                        select = Some(vec![id]);
                    }
                    let (locked, alpha) = (l.locked, l.is_image().then_some(l.lock_alpha));
                    resp.context_menu(|ui| {
                        let n = if selected { n_sel } else { 1 };
                        if let Some(a) = layer_menu(ui, n, locked, alpha, grouped_sel && selected) {
                            menu_act = Some(a);
                        }
                    });
                }
                // o fundo, sempre embaixo
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
                let sw = Rect::from_min_size(row.min + vec2(8.0, 5.0), vec2(16.0, 16.0));
                widgets::checkerboard(ui.painter(), sw);
                if let Some(bg) = doc.background {
                    ui.painter().rect_filled(sw, 2, c32(bg));
                }
                ui.painter().text(row.min + vec2(34.0, 13.0), Align2::LEFT_CENTER, tr(if doc.background.is_some() { "Fundo" } else { "Fundo transparente" }), FontId::proportional(13.0), p.muted);
                // camada sendo arrastada: linha onde ela vai entrar e uma cópia da linha no dedo (ou no mouse)
                if let Some(did) = self.layer_drag {
                    if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                        drop_at = Some(pos.y);
                        if let (Some(l), Some((_, _, r0))) = (doc.layer(did), rows.iter().find(|(x, _, _)| *x == Some(did))) {
                            let ghost = Rect::from_center_size(pos2(r0.center().x, pos.y), r0.size());
                            let gp = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("camada_fantasma")));
                            gp.rect_filled(ghost.translate(vec2(0.0, 3.0)), 6, Color32::from_black_alpha(50));
                            gp.rect_filled(ghost, 6, p.card);
                            gp.rect_stroke(ghost, 6, Stroke::new(1.5f32, p.accent), StrokeKind::Inside);
                            let th = Rect::from_min_size(ghost.min + vec2(10.0, (ghost.height() - THUMB.y) / 2.0), THUMB);
                            widgets::checkerboard(&gp, th);
                            if let Some((_, tex)) = self.thumbs.get(&did) {
                                let size = widgets::fit((tex.size()[0] as f32, tex.size()[1] as f32), THUMB);
                                gp.image(tex.id(), Rect::from_center_size(th.center(), size), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                            }
                            gp.text(pos2(th.max.x + 10.0, ghost.center().y), Align2::LEFT_CENTER, &l.name, FontId::proportional(13.5), p.text);
                        }
                        if let Some(y) = rows.iter().map(|(_, _, r)| if pos.y < r.center().y { r.min.y } else { r.max.y }).min_by(|a, b| (a - pos.y).abs().total_cmp(&(b - pos.y).abs())) {
                            let x = rows.first().map(|r| r.2.x_range()).unwrap_or(ui.max_rect().x_range());
                            ui.painter().line_segment([pos2(x.min, y), pos2(x.max, y)], Stroke::new(2.0f32, p.accent));
                        }
                    }
                }
            });
            if let Some(id) = start_drag {
                self.layer_drag = Some(id);
            }
            if self.layer_drag.is_some() && !ui.input(|i| i.pointer.any_down()) {
                if let (Some(id), Some(y)) = (self.layer_drag.take(), drop_at) {
                    self.drop_layer(id, y, &rows);
                }
                self.layer_drag = None;
            }
            if let Some(id) = toggle_mask_edit {
                self.selection = vec![id];
                self.edit_mask = !self.edit_mask;
                if self.edit_mask && !matches!(self.tool, Tool::Brush | Tool::Eraser) {
                    self.set_tool(Tool::Brush);
                }
            }
            if rename_done {
                self.renaming = None;
            }
            if let Some(id) = solo_click {
                self.toggle_solo(id);
            }
            if let Some((id, add)) = pixels {
                self.select_layer_pixels(id, add);
            }
            if let Some(ids) = select {
                if ctrl && menu_act.is_none() {
                    for id in ids {
                        if let Some(i) = self.selection.iter().position(|s| *s == id) {
                            self.selection.remove(i);
                        } else {
                            self.selection.push(id);
                        }
                    }
                } else {
                    if ids != self.selection {
                        self.edit_mask = false;
                    }
                    self.selection = ids;
                }
            }
            if let Some(a) = menu_act {
                self.layer_act(a);
            }
        });
    }

    fn layer_act(&mut self, a: LayerAct) {
        let sel = self.selection.clone();
        match a {
            LayerAct::Rename => {
                if let Some(id) = sel.first() {
                    self.start_rename(*id);
                }
            }
            LayerAct::Duplicate => self.duplicate(),
            LayerAct::Merge(m) => self.merge(m),
            LayerAct::Group => self.group_selected(),
            LayerAct::Ungroup => self.ungroup_selected(),
            LayerAct::Lock | LayerAct::LockAlpha => {
                if let Some(d) = self.doc.as_mut() {
                    let all = sel.iter().filter_map(|id| d.layer(*id)).all(|l| if a == LayerAct::Lock { l.locked } else { l.lock_alpha });
                    for id in &sel {
                        if let Some(l) = d.layer_mut(*id) {
                            if a == LayerAct::Lock {
                                l.locked = !all;
                            } else if l.is_image() {
                                l.lock_alpha = !all;
                            }
                        }
                    }
                }
                self.commit();
            }
            LayerAct::Trim => {
                let mut any = false;
                if let Some(d) = self.doc.as_mut() {
                    for id in &sel {
                        if let Some(l) = d.layer_mut(*id).filter(|l| !l.locked) {
                            any |= photo::trim_layer(l, &mut self.assets);
                        }
                    }
                }
                if any {
                    self.commit();
                } else {
                    *self.status.lock().unwrap() = Status::Failed("Não há sobra transparente para aparar.".into());
                }
            }
            LayerAct::Pixels => {
                if let Some(id) = sel.first() {
                    self.select_layer_pixels(*id, false);
                }
            }
            LayerAct::Delete => self.delete_selected(),
        }
    }

    /// Junta camadas numa só (os pixels como aparecem: texto, formas, máscara e efeitos viram imagem).
    fn merge(&mut self, how: Merge) {
        let Some(d) = self.doc.as_ref() else { return };
        let ids: Vec<u64> = match how {
            Merge::Selected => self.selection.clone(),
            Merge::Down | Merge::Up => {
                let Some(id) = self.selection.first().copied() else { return };
                let Some(i) = d.index_of(id) else { return };
                // a vizinha que aparece (pula as escondidas)
                let other = if how == Merge::Down { d.layers[..i].iter().rev().find(|l| d.shown(l)) } else { d.layers[i + 1..].iter().find(|l| d.shown(l)) };
                match other {
                    Some(o) => vec![id, o.id],
                    None => {
                        let msg = if how == Merge::Down { "Não há camada visível embaixo desta para juntar." } else { "Não há camada visível em cima desta para juntar." };
                        *self.status.lock().unwrap() = Status::Failed(msg.into());
                        return;
                    }
                }
            }
        };
        if ids.iter().filter_map(|id| d.layer(*id)).any(|l| !d.editable(l)) {
            *self.status.lock().unwrap() = Status::Failed("Destrave as camadas antes de juntar.".into());
            return;
        }
        let Some(d) = self.doc.as_mut() else { return };
        match photo::merge_layers(d, &mut self.assets, &ids) {
            Some(n) => {
                self.selection = vec![n];
                self.edit_mask = false;
                self.solo = None;
                self.commit();
            }
            None => *self.status.lock().unwrap() = Status::Failed("Escolha duas ou mais camadas visíveis para juntar.".into()),
        }
    }

    fn toggle_solo(&mut self, id: u64) {
        let Some(d) = self.doc.as_mut() else { return };
        match self.solo.take() {
            Some((s, before)) if s == id => {
                for (lid, v) in before {
                    if let Some(l) = d.layer_mut(lid) {
                        l.visible = v;
                    }
                }
            }
            _ => {
                let before = d.layers.iter().map(|l| (l.id, l.visible)).collect();
                for l in &mut d.layers {
                    l.visible = l.id == id;
                }
                self.solo = Some((id, before));
            }
        }
    }

    /// Ctrl+clique na miniatura: a seleção vira o contorno da camada (com Shift, soma).
    fn select_layer_pixels(&mut self, id: u64, add: bool) {
        let Some(d) = &self.doc else { return };
        let Some(l) = d.layer(id) else { return };
        let found = photo::layer_selection(l, &self.assets, d.width, d.height);
        let m = match (&self.marquee, add) {
            (Some(old), true) => {
                let mut m = old.clone();
                m.combine(&found, photo::SelOp::Add);
                m
            }
            _ => found,
        };
        self.set_marquee((!m.is_empty()).then_some(m));
    }

    /// Ctrl+C (e Ctrl+X): as camadas escolhidas, ou só a área da seleção na camada de imagem. Vai também uma imagem
    /// para a área de transferência do Windows, para colar em outros programas.
    fn copy(&mut self, cut: bool) {
        let Some(d) = &self.doc else { return };
        let used = |l: &Layer| {
            let mut v: Vec<u64> = l.mask.into_iter().collect();
            if let Content::Image { asset } = l.content {
                v.push(asset);
            }
            v
        };
        let mut assets = Assets::new();
        let layers: Vec<Layer> = if self.marquee.is_some() {
            let Some((l, _, a, w)) = self.selected_image() else {
                *self.status.lock().unwrap() = Status::Failed("Escolha em Camadas a camada de imagem de onde copiar.".into());
                return;
            };
            let aid = photo::add_asset(&mut assets, photo::keep_selected(&a, &w, true));
            let mut n = l.clone();
            n.content = Content::Image { asset: aid };
            n.mask = None;
            n.group = None;
            vec![n]
        } else {
            let v: Vec<Layer> = d.layers.iter().filter(|l| self.selection.contains(&l.id)).cloned().map(|mut l| {
                l.group = None;
                l
            }).collect();
            for l in &v {
                for id in used(l) {
                    if let Some(a) = self.assets.get(&id) {
                        assets.insert(id, a.clone());
                    }
                }
            }
            v
        };
        if layers.is_empty() {
            return;
        }
        let mut tmp = Doc::new(d.width, d.height, None);
        tmp.layers = layers.iter().cloned().map(|mut l| {
            l.visible = true;
            l
        }).collect();
        let ids: Vec<u64> = tmp.layers.iter().map(|l| l.id).collect();
        if let Some((pm, _, _)) = photo::render_subset(&tmp, &assets, &ids, false) {
            let img = photo::rgba_from_pixmap(&pm);
            // sem a sobra transparente em volta
            let (mut x0, mut y0, mut x1, mut y1) = (img.width(), img.height(), 0, 0);
            for (x, y, px) in img.enumerate_pixels() {
                if px[3] > 0 {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                }
            }
            if x1 > x0 && y1 > y0 {
                let img = image::imageops::crop_imm(&img, x0, y0, x1 - x0, y1 - y0).to_image();
                if let Ok(mut cb) = arboard::Clipboard::new() {
                    let _ = cb.set_image(arboard::ImageData { width: img.width() as usize, height: img.height() as usize, bytes: std::borrow::Cow::Owned(img.into_raw()) });
                }
            }
        }
        let n = layers.len();
        *CLIP.lock().unwrap() = Some(Clip { layers, assets, seq: clipboard_seq() });
        *self.status.lock().unwrap() = Status::Done(format!("✔ {} camada(s) copiada(s)", n), None);
        if cut {
            if self.marquee.is_some() {
                self.clear_selected_area();
            } else {
                self.delete_selected();
            }
        }
    }

    /// Ctrl+V: cola as camadas copiadas, se nada mais foi copiado depois. Falso = colar o que está na área de
    /// transferência (imagem, arquivos) como sempre.
    pub fn paste_layers(&mut self) -> bool {
        let guard = CLIP.lock().unwrap();
        let Some(c) = guard.as_ref() else { return false };
        if self.doc.is_none() || c.seq != clipboard_seq() {
            return false;
        }
        for (id, a) in &c.assets {
            self.assets.entry(*id).or_insert_with(|| a.clone());
        }
        let sel = self.selection.clone();
        let Some(d) = self.doc.as_mut() else { return false };
        let mut at = sel.iter().filter_map(|id| d.index_of(*id)).max().map(|i| i + 1).unwrap_or(d.layers.len());
        let mut new = Vec::new();
        for l in &c.layers {
            let mut n = l.clone();
            n.id = d.new_id();
            // veio de uma imagem maior e ficaria fora da tela: vai para o centro
            let b = n.bounds();
            if b[2] < 0.0 || b[3] < 0.0 || b[0] > d.width as f32 || b[1] > d.height as f32 {
                n.cx = d.width as f32 / 2.0;
                n.cy = d.height as f32 / 2.0;
            }
            new.push(n.id);
            d.layers.insert(at.min(d.layers.len()), n);
            at += 1;
        }
        d.normalize_groups();
        drop(guard);
        self.selection = new;
        self.set_tool(Tool::Move);
        self.commit();
        true
    }

    // ------------------------------------------------------------- escrever direto no texto

    /// Começa a escrever no texto `id`: cursor onde clicou (`at`, ponto da tela), a palavra clicada (`word`) ou tudo
    /// escolhido (`all`, o que digitar substitui).
    fn start_inline(&mut self, id: u64, at: Option<[f32; 2]>, word: bool, all: bool) {
        // texto do destaque antigo (*asteriscos*): vira cores por trecho
        if let Some(l) = self.doc.as_mut().and_then(|d| d.layer_mut(id)) {
            photo::normalize_colors(&mut l.content);
        }
        let Some(l) = self.doc.as_ref().and_then(|d| d.layer(id)).cloned() else { return };
        let Content::Text { text, font, size, bold, align, spacing, spans, .. } = &l.content else { return };
        let cs = letters(&l.content);
        let lay = photo::text_layout(text, font, *size, *bold, l.w, *align, *spacing);
        let mut cursor = at.and_then(|c| l.to_local(c)).map(|p| lay.hit(p)).unwrap_or(cs.len());
        let mut anchor = cursor;
        if all {
            (anchor, cursor) = (0, cs.len());
        } else if word {
            (anchor, cursor) = word_at(&cs, cursor);
        }
        // a caixa acompanha o texto se ele cabe nela sem quebrar
        let auto_w = photo::text_natural_width(text, font, *size, *bold) <= l.w + 2.0;
        self.selection = vec![id];
        self.text_edit = Some(id);
        self.edit_mask = false;
        self.inline = Some(Inline { id, cursor, anchor, since: self.now, auto_w, start: (text.clone(), spans.clone()), eol: false });
    }

    /// Para de escrever; um texto que ficou vazio some.
    fn end_inline(&mut self) {
        let Some(st) = self.inline.take() else { return };
        self.text_edit = None;
        if let Some(d) = self.doc.as_mut() {
            let empty = d.layer(st.id).is_some_and(|l| matches!(&l.content, Content::Text { text, .. } if text.trim().is_empty()));
            if empty {
                d.layers.retain(|l| l.id != st.id);
                d.normalize_groups();
                self.selection.clear();
            }
        }
    }

    /// O editor de texto na imagem: mouse (clicar, arrastar, dois cliques), teclado, cursor piscando, seleção e a
    /// barrinha de cores: com letras escolhidas, pinta só elas; sem, o texto todo.
    fn inline_ui(&mut self, ui: &mut Ui, p: &Palette, view: View) {
        let Some(st) = &self.inline else { return };
        let id = st.id;
        let wid = egui::Id::new("editor_texto_na_imagem");
        // cores da barrinha: a principal da caixa de cores e as prontas
        let mut swatches = vec![self.primary];
        swatches.extend(ACCENTS.iter().copied().filter(|c| *c != self.primary));
        let tool_ids: Vec<egui::Id> = (0..=swatches.len()).map(|k| wid.with(k)).collect();
        let layer = self.doc.as_ref().and_then(|d| d.layer(id)).filter(|l| d_editable(self.doc.as_ref(), l)).cloned();
        // a camada sumiu (desfazer, apagar), outra foi escolhida ou outro campo pegou o teclado: para
        let other_focus = ui.memory(|m| m.focused()).is_some_and(|f| f != wid && !tool_ids.contains(&f));
        let Some(l) = layer.filter(|_| self.selection == [id] && !other_focus) else {
            self.end_inline();
            return;
        };
        let Content::Text { text, font, size, bold, align, spacing, .. } = &l.content else {
            self.end_inline();
            return;
        };
        let mut cs = letters(&l.content);
        let lay = photo::text_layout(text, font, *size, *bold, l.w, *align, *spacing);
        let corners = l.corners().map(|q| view.to_screen(q));
        let rect = Rect::from_points(&corners).expand(6.0);
        let resp = ui.interact(rect, wid, Sense::click_and_drag());
        ui.memory_mut(|m| {
            m.request_focus(wid);
            m.set_focus_lock_filter(wid, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true });
        });
        let Some(st) = self.inline.as_mut() else { return };
        let (mut cursor, mut anchor) = (st.cursor.min(cs.len()), st.anchor.min(cs.len()));
        let mut eol = st.eol;
        let start = st.start.clone();
        let mut changed = false;
        let mut finish = false;
        let mut moved = false;
        let mut new_fill: Option<[u8; 4]> = None;
        // mouse: clicar põe o cursor, arrastar escolhe, dois cliques escolhem a palavra
        if self.drag.is_none() {
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::Text);
            }
            let local = |pos: Pos2| l.to_local(view.to_canvas(pos)).map(|q| lay.hit_eol(q));
            let shift = ui.input(|i| i.modifiers.shift);
            if resp.double_clicked() {
                if let Some((i, _)) = resp.interact_pointer_pos().and_then(local) {
                    (anchor, cursor) = word_at(&cs, i);
                    eol = false;
                    moved = true;
                }
            } else if ui.input(|i| i.pointer.primary_pressed()) && resp.hovered() {
                if let Some((i, e)) = resp.hover_pos().and_then(local) {
                    (cursor, eol) = (i, e);
                    if !shift {
                        anchor = i;
                    }
                    moved = true;
                }
            } else if resp.dragged() {
                if let Some((i, e)) = resp.interact_pointer_pos().and_then(local) {
                    (cursor, eol) = (i, e);
                    moved = true;
                }
            }
        }
        // teclado
        let events = ui.input(|i| i.events.clone());
        let sel = |a: usize, b: usize| (a.min(b), a.max(b));
        let insert = |cs: &mut Vec<(char, Option<[u8; 4]>)>, cursor: &mut usize, anchor: &mut usize, s: &str| {
            let (a, b) = sel(*cursor, *anchor);
            // o que digitar fica com a cor da letra de antes (ou da primeira escolhida)
            let color = if b > a { cs[a].1 } else if a > 0 { cs[a - 1].1 } else { cs.first().and_then(|c| c.1) };
            cs.drain(a..b);
            let new: Vec<(char, Option<[u8; 4]>)> = s.chars().filter(|c| *c == '\n' || !c.is_control()).map(|c| (c, color)).collect();
            let n = new.len();
            cs.splice(a..a, new);
            *cursor = a + n;
            *anchor = *cursor;
        };
        for e in &events {
            match e {
                egui::Event::Text(t) | egui::Event::Paste(t) => {
                    insert(&mut cs, &mut cursor, &mut anchor, t);
                    changed = true;
                }
                egui::Event::Copy | egui::Event::Cut => {
                    let (a, b) = sel(cursor, anchor);
                    if b > a {
                        ui.ctx().copy_text(cs[a..b].iter().map(|c| c.0).collect());
                        if matches!(e, egui::Event::Cut) {
                            insert(&mut cs, &mut cursor, &mut anchor, "");
                            changed = true;
                        }
                    }
                }
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    use egui::Key;
                    let (a, b) = sel(cursor, anchor);
                    let word_left = |i: usize| {
                        let mut j = i;
                        while j > 0 && !is_word(cs[j - 1].0) {
                            j -= 1;
                        }
                        while j > 0 && is_word(cs[j - 1].0) {
                            j -= 1;
                        }
                        j
                    };
                    let word_right = |i: usize| {
                        let mut j = i;
                        while j < cs.len() && !is_word(cs[j].0) {
                            j += 1;
                        }
                        while j < cs.len() && is_word(cs[j].0) {
                            j += 1;
                        }
                        j
                    };
                    let mut to: Option<usize> = None;
                    match key {
                        Key::Escape => finish = true,
                        Key::Enter => {
                            insert(&mut cs, &mut cursor, &mut anchor, "\n");
                            changed = true;
                        }
                        Key::Backspace | Key::Delete => {
                            if b == a {
                                let back = *key == Key::Backspace;
                                anchor = match (back, modifiers.command) {
                                    (true, true) => word_left(a),
                                    (true, false) => a.saturating_sub(1),
                                    (false, true) => word_right(a),
                                    (false, false) => (a + 1).min(cs.len()),
                                };
                            }
                            insert(&mut cs, &mut cursor, &mut anchor, "");
                            changed = true;
                        }
                        Key::A if modifiers.command => {
                            anchor = 0;
                            cursor = cs.len();
                            moved = true;
                        }
                        Key::Z if modifiers.command => {
                            // volta ao texto (e às cores) de quando começou
                            let mut c = l.content.clone();
                            if let Content::Text { text, spans, accent, .. } = &mut c {
                                (*text, *spans, *accent) = (start.0.clone(), start.1.clone(), None);
                            }
                            cs = letters(&c);
                            cursor = cs.len();
                            anchor = cursor;
                            changed = true;
                        }
                        Key::ArrowLeft => {
                            to = Some(if b > a && !modifiers.shift { a } else if modifiers.command { word_left(cursor) } else { cursor.saturating_sub(1) });
                        }
                        Key::ArrowRight => {
                            to = Some(if b > a && !modifiers.shift { b } else if modifiers.command { word_right(cursor) } else { (cursor + 1).min(cs.len()) });
                        }
                        Key::ArrowUp | Key::ArrowDown => {
                            let (line, x) = lay.caret_at(cursor, eol);
                            let target = if *key == Key::ArrowUp { line.checked_sub(1) } else { Some(line + 1).filter(|l| *l < lay.tops.len()) };
                            let (i, e) = match target {
                                Some(t) => lay.hit_eol([x, lay.tops[t] + lay.line_h / 2.0]),
                                None if *key == Key::ArrowUp => (0, false),
                                None => (cs.len(), false),
                            };
                            to = Some(i);
                            eol = e;
                        }
                        Key::Home | Key::End => {
                            // começo ou fim da linha onde o cursor está (o fim de uma linha quebrada também)
                            let (line, _) = lay.caret_at(cursor, eol);
                            let y = lay.tops.get(line).copied().unwrap_or(0.0) + lay.line_h / 2.0;
                            let (i, e) = lay.hit_eol([if *key == Key::Home { f32::MIN / 4.0 } else { f32::MAX / 4.0 }, y]);
                            to = Some(i);
                            eol = e;
                        }
                        _ => {}
                    }
                    if let Some(t) = to {
                        cursor = t;
                        if !modifiers.shift {
                            anchor = t;
                        }
                        moved = true;
                    }
                    // setas para os lados e o que mexe no texto: o cursor volta ao lugar normal
                    if !matches!(key, Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End) {
                        eol = false;
                    }
                }
                _ => {}
            }
        }
        // barrinha de cores, em cima do texto
        let (a, b) = sel(cursor, anchor);
        let has_sel = b > a;
        let bar_w = 26.0 * (swatches.len() + 1) as f32 + 12.0;
        let bar = Rect::from_min_size(pos2(rect.center().x - bar_w / 2.0, rect.min.y - 40.0), vec2(bar_w, 32.0));
        // sem espaço em cima (texto no alto da tela): vai para baixo do texto
        let bar = if bar.min.y < ui.clip_rect().min.y + 4.0 { bar.translate(vec2(0.0, rect.height() + 48.0)) } else { bar };
        ui.painter().rect_filled(bar, 8, p.card);
        ui.painter().rect_stroke(bar, 8, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
        // a cor que as letras escolhidas (ou o texto, sem escolha) têm agora
        let fill_color = match &l.content {
            Content::Text { fill, .. } => fill.main_color(),
            _ => [255; 4],
        };
        let current: Option<[u8; 4]> = if has_sel {
            let first = cs[a].1.unwrap_or(fill_color);
            cs[a..b].iter().all(|c| c.1.unwrap_or(fill_color) == first).then_some(first)
        } else {
            Some(fill_color)
        };
        let mut paint: Option<Option<[u8; 4]>> = None;
        for (k, c) in swatches.iter().enumerate() {
            let r = Rect::from_center_size(pos2(bar.min.x + 6.0 + 13.0 + k as f32 * 26.0, bar.center().y), vec2(20.0, 20.0));
            let br = ui.interact(r, tool_ids[k], Sense::click());
            widgets::checkerboard(ui.painter(), r);
            ui.painter().rect_filled(r, 4, c32(*c));
            let on = current == Some(*c);
            ui.painter().rect_stroke(r, 4, Stroke::new(if on || br.hovered() { 2.0f32 } else { 1.0f32 }, if on { p.action } else { p.border }), StrokeKind::Outside);
            let tip = match (k == 0, has_sel) {
                (true, true) => tr("Pintar as letras escolhidas com a cor principal"),
                (true, false) => tr("Pintar o texto todo com a cor principal"),
                (false, true) => tr("Pintar as letras escolhidas com esta cor"),
                (false, false) => tr("Pintar o texto todo com esta cor (para pintar só algumas letras, escolha-as antes)"),
            };
            if br.on_hover_text(tip).clicked() {
                paint = Some(Some(*c));
            }
        }
        let r = Rect::from_center_size(pos2(bar.max.x - 6.0 - 13.0, bar.center().y), vec2(22.0, 22.0));
        let br = ui.interact(r, tool_ids[swatches.len()], Sense::click());
        if br.hovered() {
            ui.painter().rect_filled(r, 4, p.input);
        }
        crate::ico::text(ui.painter(), r.center(), Align2::CENTER_CENTER, '\u{E894}', 13.0, p.text);
        let tip = if has_sel { tr("As letras escolhidas voltam para a cor do texto") } else { tr("Todas as letras voltam para a cor do texto") };
        if br.on_hover_text(tip).clicked() {
            paint = Some(None);
        }
        if let Some(c) = paint {
            if has_sel {
                for ch in &mut cs[a..b] {
                    ch.1 = c;
                }
                // a escolha some para a cor nova aparecer (o cursor fica no fim do trecho)
                (cursor, anchor) = (b, b);
                moved = true;
            } else {
                // sem letras escolhidas: o texto todo
                for ch in &mut cs {
                    ch.1 = None;
                }
                new_fill = c;
            }
            if let Some(c) = c {
                remember(&mut self.recent_colors, c);
            }
            changed = true;
        }
        // grava no texto da camada (e o nome acompanha, enquanto for o automático)
        if changed {
            let auto_w = self.inline.as_ref().is_some_and(|s| s.auto_w);
            if let Some(m) = self.doc.as_mut().and_then(|d| d.layer_mut(id)) {
                let old_name_auto = m.name == auto_name(text) || m.name == tr("Texto");
                let old_w = m.w;
                set_letters(&mut m.content, &cs);
                if let Content::Text { text: t, fill, font, size, bold, align, .. } = &mut m.content {
                    if let Some(c) = new_fill {
                        *fill = Fill::Solid(c);
                    }
                    if auto_w {
                        let nw = photo::text_natural_width(t, font, *size, *bold).max(*size * 0.6);
                        // cresce para o lado do alinhamento: a borda do outro lado fica parada
                        let k = match align {
                            TextAlign::Left => 0.5,
                            TextAlign::Center => 0.0,
                            TextAlign::Right => -0.5,
                        };
                        m.w = nw;
                        let d = (nw - old_w) * k * if m.flip_h { -1.0 } else { 1.0 };
                        let ang = m.angle.to_radians();
                        m.cx += ang.cos() * d;
                        m.cy += ang.sin() * d;
                    }
                    if old_name_auto && !t.trim().is_empty() {
                        m.name = auto_name(t);
                    }
                }
            }
        }
        if let Some(st) = self.inline.as_mut() {
            if changed || moved {
                st.since = self.now;
            }
            st.cursor = cursor.min(cs.len());
            st.anchor = anchor.min(cs.len());
            st.eol = eol && !changed;
        }
        if finish {
            self.end_inline();
            return;
        }
        // seleção e cursor, desenhados com o texto como está agora
        let Some(m) = self.doc.as_ref().and_then(|d| d.layer(id)).cloned() else { return };
        let Content::Text { text, font, size, bold, align, spacing, .. } = &m.content else { return };
        let lay = photo::text_layout(text, font, *size, *bold, m.w, *align, *spacing);
        let tr_m = m.transform();
        let to_screen = |q: [f32; 2]| {
            let mut pt = [tiny_skia::Point::from_xy(q[0], q[1])];
            tr_m.map_points(&mut pt);
            view.to_screen([pt[0].x, pt[0].y])
        };
        let painter = ui.painter_at(ui.clip_rect());
        let n = text.chars().count();
        let (a, b) = sel(cursor.min(n), anchor.min(n));
        if b > a {
            // um retângulo claro por linha, com borda: as cores das letras continuam aparecendo
            let mut spans: Vec<(usize, f32, f32)> = Vec::new();
            for i in a..b {
                let (line, x0, x1) = lay.chars.get(i).copied().unwrap_or((lay.end.0, lay.end.1, lay.end.1));
                match spans.iter_mut().find(|s| s.0 == line) {
                    Some(s) => {
                        s.1 = s.1.min(x0);
                        s.2 = s.2.max(x1);
                    }
                    None => spans.push((line, x0, x1.max(x0 + 4.0))),
                }
            }
            for (line, x0, x1) in spans {
                let (t, h) = (lay.tops.get(line).copied().unwrap_or(0.0), lay.line_h);
                let quad = vec![to_screen([x0, t]), to_screen([x1, t]), to_screen([x1, t + h]), to_screen([x0, t + h])];
                painter.add(egui::Shape::convex_polygon(quad.clone(), Color32::from_rgba_unmultiplied(0, 120, 255, 26), Stroke::NONE));
                painter.add(egui::Shape::closed_line(quad, Stroke::new(1.5f32, Color32::from_rgb(0, 120, 255))));
            }
        }
        let blink = ((self.now - self.inline.as_ref().map(|s| s.since).unwrap_or(0.0)) * 1.8) as i64 % 2 == 0;
        if blink {
            let (line, x) = lay.caret_at(cursor.min(n), eol && !changed);
            let t = lay.tops.get(line).copied().unwrap_or(0.0);
            let (top, bottom) = (to_screen([x, t]), to_screen([x, t + lay.line_h]));
            painter.line_segment([top, bottom], Stroke::new(3.0f32, Color32::from_black_alpha(170)));
            painter.line_segment([top, bottom], Stroke::new(1.5f32, Color32::WHITE));
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(280));
    }

    /// Solta a camada arrastada na altura `y` da lista: entra no grupo de quem está ali.
    fn drop_layer(&mut self, id: u64, y: f32, rows: &[(Option<u64>, Option<u64>, Rect)]) {
        let Some(d) = self.doc.as_mut() else { return };
        // a linha onde soltou: entra acima dela (ou abaixo da última)
        let slot = rows.iter().position(|(_, _, r)| y < r.center().y);
        let Some(i) = d.index_of(id) else { return };
        let mut l = d.layers.remove(i);
        match slot.map(|k| rows[k]) {
            Some((Some(target), group, _)) if target != id => {
                let at = d.index_of(target).map(|t| t + 1).unwrap_or(d.layers.len());
                l.group = group;
                d.layers.insert(at, l);
            }
            Some((None, Some(g), _)) => {
                // em cima do cabeçalho de um grupo: fica fora dele, logo acima
                let top = d.layers.iter().rposition(|x| x.group == Some(g)).map(|t| t + 1).unwrap_or(d.layers.len());
                l.group = None;
                d.layers.insert(top, l);
            }
            Some(_) => d.layers.insert(i, l),
            None => {
                // abaixo de tudo
                l.group = rows.last().and_then(|r| r.1);
                let at = rows.last().and_then(|r| r.0).and_then(|t| d.index_of(t)).unwrap_or(0);
                d.layers.insert(at, l);
            }
        }
        d.normalize_groups();
        self.commit();
    }

    fn delete_selected(&mut self) {
        let sel = std::mem::take(&mut self.selection);
        if let Some(d) = self.doc.as_mut() {
            let keep: Vec<u64> = d.layers.iter().filter(|l| !d.editable(l)).map(|l| l.id).collect();
            d.layers.retain(|l| !sel.contains(&l.id) || keep.contains(&l.id));
            d.normalize_groups();
        }
        self.commit();
    }

    fn duplicate(&mut self) {
        let sel = self.selection.clone();
        let Some(d) = self.doc.as_mut() else { return };
        let mut new = Vec::new();
        for id in sel {
            if let Some(i) = d.index_of(id) {
                let mut l = d.layers[i].clone();
                l.id = d.new_id();
                l.name = format!("{} 2", l.name);
                l.cx += 20.0;
                l.cy += 20.0;
                new.push(l.id);
                d.layers.insert(i + 1, l);
            }
        }
        d.normalize_groups();
        self.selection = new;
        self.commit();
    }

    fn move_layer(&mut self, up: bool) {
        self.shift_layer(up);
        self.commit();
    }

    /// Uma posição acima ou abaixo, sem guardar no histórico.
    fn shift_layer(&mut self, up: bool) {
        let sel = self.selection.clone();
        let Some(d) = self.doc.as_mut() else { return };
        let mut idx: Vec<usize> = sel.iter().filter_map(|id| d.index_of(*id)).collect();
        idx.sort();
        if up {
            for i in idx.into_iter().rev() {
                if i + 1 < d.layers.len() {
                    d.layers.swap(i, i + 1);
                }
            }
        } else {
            for i in idx {
                if i > 0 {
                    d.layers.swap(i, i - 1);
                }
            }
        }
        // sair do grupo ao passar da ponta dele
        let ids: Vec<u64> = sel.clone();
        for id in ids {
            if let Some(i) = d.index_of(id) {
                let g = d.layers[i].group;
                let above = d.layers.get(i + 1).and_then(|x| x.group);
                let below = if i > 0 { d.layers.get(i - 1).and_then(|x| x.group) } else { None };
                if g.is_some() && above != g && below != g {
                    d.layers[i].group = above.or(below).filter(|x| Some(*x) == above && Some(*x) == below);
                }
            }
        }
        d.normalize_groups();
    }

    // ------------------------------------------------------------- salvar

    fn save_project(&mut self, ask: bool) {
        match (&self.project_path, ask) {
            (Some(p), false) => self.save_project_to(p.clone()),
            _ => {
                let stem = self.source_path.as_ref().and_then(|s| s.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| tr("imagem"));
                crate::picker::Dialog::new("foto_salvar_projeto")
                    .filter("Projeto do Conver", &["conver"])
                    .name(format!("{stem}.conver"))
                    .dir(self.source_path.as_ref().and_then(|s| s.parent()))
                    .save_file();
            }
        }
    }

    fn save_project_to(&mut self, path: PathBuf) {
        self.commit();
        let Some(doc) = self.doc.clone() else { return };
        match photo::save_project(&doc, &self.assets, &path) {
            Ok(()) => {
                clear_recovery();
                self.autosaved = Some(doc.clone());
                self.saved = Some(doc);
                *self.status.lock().unwrap() = Status::Done(format!("✔ Projeto salvo: {}", crate::tools::file_name(&path)), Some(path.clone()));
                self.project_path = Some(path);
            }
            Err(e) => *self.status.lock().unwrap() = Status::Failed(e),
        }
    }

    fn export_dialog(&mut self) {
        self.commit();
        let Some(doc) = self.doc.clone() else { return };
        let ext = if doc.background.is_none() { "png" } else { "jpg" };
        let base = self.source_path.clone().or_else(|| self.project_path.clone());
        let start = base.as_ref().map(|s| photo::output_path(s, "_editada", ext));
        let mut dlg = crate::picker::Dialog::new("foto_exportar");
        dlg = if doc.background.is_some() {
            dlg.filter("JPG", &["jpg", "jpeg"]).filter("PNG", &["png"]).filter("WEBP", &["webp"])
        } else {
            dlg.filter("PNG", &["png"]).filter("JPG", &["jpg", "jpeg"]).filter("WEBP", &["webp"])
        };
        match &start {
            Some(s) => dlg = dlg.dir(s.parent()).name(crate::tools::file_name(s)),
            None => dlg = dlg.name(format!("{}.{ext}", tr("imagem"))),
        }
        dlg.save_file();
    }

    fn export_to(&mut self, out: PathBuf) {
        self.commit();
        let Some(doc) = self.doc.clone() else { return };
        let base = self.source_path.clone().or_else(|| self.project_path.clone());
        let assets: Assets = doc.assets_used().into_iter().filter_map(|id| self.assets.get(&id).map(|a| (id, a.clone()))).collect();
        let slot = self.status.clone();
        *slot.lock().unwrap() = Status::Busy("Exportando…".into());
        let src = base.map(|b| b.display().to_string()).unwrap_or_default();
        let limit = self.limit_on.then(|| (self.limit_mb as f64 * 1024.0 * 1024.0) as u64);
        std::thread::spawn(move || {
            *slot.lock().unwrap() = match photo::export_limited(&doc, &assets, &out, limit) {
                Ok(note) => {
                    let size = crate::tools::human_size(crate::tools::file_size(&out));
                    crate::history::record("Editor de imagens", &src, &out, &size);
                    let extra = note.map(|n| format!(" ({n})")).unwrap_or_default();
                    Status::Done(format!("✔ Exportada: {}   {}{}", crate::tools::file_name(&out), size, extra), Some(out))
                }
                Err(e) => Status::Failed(e),
            };
        });
    }
}

/// Botões e campos que cabem numa barra de 24 px (o estilo do app deixa todos com 30).
fn compact(ui: &mut Ui) {
    let s = ui.spacing_mut();
    s.interact_size.y = 22.0;
    s.button_padding = vec2(6.0, 1.0);
}

/// Botão de ícone de tamanho fixo (os botões do estilo do app não cabem em fila no painel de camadas).
fn icon_button(ui: &mut Ui, p: &Palette, glyph: char, tip: &str, on: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(30.0, 28.0), if on { Sense::click() } else { Sense::hover() });
    if on && resp.hovered() {
        ui.painter().rect_filled(r, 5, p.input);
        ui.painter().rect_stroke(r, 5, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
    }
    crate::ico::text(ui.painter(), r.center(), Align2::CENTER_CENTER, glyph, 15.0, if on { p.text } else { p.muted });
    let resp = resp.on_hover_text(tr(tip));
    if on {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// Linha de seleção: preta por baixo e tracejado branco por cima, que aparece em fundo claro e escuro.
fn ants(painter: &egui::Painter, pts: &[Pos2]) {
    if pts.len() < 2 {
        return;
    }
    painter.add(egui::Shape::line(pts.to_vec(), Stroke::new(1.0f32, Color32::BLACK)));
    // o tracejado começa conforme a posição na tela: os trechos de um contorno ficam com o mesmo ritmo
    let offset = (pts[0].x + pts[0].y).rem_euclid(8.0);
    painter.extend(egui::Shape::dashed_line_with_offset(pts, Stroke::new(1.0f32, Color32::WHITE), &[4.0], &[4.0], offset));
}

// i18n: fora
fn styles_file() -> PathBuf {
    crate::tools::app_dir().join("editor").join("estilos_texto.json")
}
// i18n: dentro

fn load_styles() -> Vec<photo::TextStyle> {
    std::fs::read_to_string(styles_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_styles(styles: &[photo::TextStyle]) {
    let f = styles_file();
    if let Some(dir) = f.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(s) = serde_json::to_string_pretty(styles) {
        let _ = std::fs::write(f, s);
    }
}

/// "Exportar com no máximo N MB" (thumbnail do YouTube: até 2 MB).
fn limit_row(ui: &mut Ui, on: &mut bool, mb: &mut f32) {
    ui.horizontal(|ui| {
        widgets::check(ui, on, tr("Exportar com no máximo"));
        ui.add_enabled(*on, egui::DragValue::new(mb).range(0.1..=100.0).speed(0.05).max_decimals(1).suffix(" MB"));
    })
    .response
    .on_hover_text(tr("JPG e WEBP baixam a qualidade e, se não bastar, a imagem diminui; PNG só diminui. A thumbnail do YouTube aceita até 2 MB."));
}

fn hardness_slider(ui: &mut Ui, h: &mut f32) {
    ui.horizontal(|ui| {
        ui.label(tr("Dureza"));
        let mut v = *h * 100.0;
        ui.add(crate::widgets::Slider::new(&mut v, 0.0..=100.0).show_value(false));
        ui.label(format!("{v:.0}%"));
        *h = v / 100.0;
    });
}

/// Menu de uma camada (clique direito ou ⋯). `n` = quantas camadas escolhidas; `alpha` = transparência travada, se
/// for camada de imagem.
fn layer_menu(ui: &mut Ui, n: usize, locked: bool, alpha: Option<bool>, grouped: bool) -> Option<LayerAct> {
    let mut act = None;
    let mut item = |ui: &mut Ui, text: &str, a: LayerAct, on: bool| {
        if ui.add_enabled(on, egui::Button::new(tr(text))).clicked() {
            act = Some(a);
            ui.close_menu();
        }
    };
    item(ui, "Renomear (F2)", LayerAct::Rename, n == 1);
    item(ui, "Duplicar (Ctrl+J)", LayerAct::Duplicate, n > 0);
    ui.separator();
    item(ui, "Mesclar com a de baixo (Ctrl+E)", LayerAct::Merge(Merge::Down), n == 1);
    item(ui, "Mesclar com a de cima", LayerAct::Merge(Merge::Up), n == 1);
    item(ui, "Mesclar as escolhidas (Ctrl+E)", LayerAct::Merge(Merge::Selected), n > 1);
    ui.separator();
    if grouped {
        item(ui, "Desagrupar (Ctrl+Shift+G)", LayerAct::Ungroup, true);
    } else {
        item(ui, "Agrupar (Ctrl+G)", LayerAct::Group, n > 0);
    }
    item(ui, if locked { "Destravar" } else { "Travar" }, LayerAct::Lock, n > 0);
    if let Some(on) = alpha {
        item(ui, if on { "Destravar a transparência" } else { "Travar a transparência" }, LayerAct::LockAlpha, true);
    }
    item(ui, "Selecionar o contorno", LayerAct::Pixels, n == 1);
    if alpha.is_some() {
        item(ui, "Aparar a sobra transparente", LayerAct::Trim, n > 0);
    }
    ui.separator();
    item(ui, "Apagar camada (Delete)", LayerAct::Delete, n > 0);
    act
}

fn doc_side(d: &Doc) -> f32 {
    d.width.min(d.height) as f32
}

fn section(ui: &mut Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(tr(text)).family(bold()).size(13.5).color(p.text));
}

fn num(ui: &mut Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>, suffix: &str) {
    ui.horizontal(|ui| {
        ui.label(tr(label));
        ui.add(egui::DragValue::new(v).range(range).speed(0.5).suffix(suffix).max_decimals(1));
    });
}

/// Todas as fontes do PC, com busca.
fn font_combo(ui: &mut Ui, id: &str, font: &mut String) {
    let search_id = egui::Id::new((id, "busca"));
    egui::ComboBox::from_id_salt(id).wrap_mode(egui::TextWrapMode::Truncate).selected_text(font.as_str()).width(150.0f32.min(ui.available_width() - 4.0)).height(340.0).show_ui(ui, |ui| {
        let mut q: String = ui.data(|d| d.get_temp(search_id)).unwrap_or_default();
        let r = ui.add(egui::TextEdit::singleline(&mut q).hint_text(tr("Buscar fonte…")).desired_width(200.0));
        if r.changed() {
            ui.data_mut(|d| d.insert_temp(search_id, q.clone()));
        }
        // no toque, o teclado só abre se a pessoa tocar na busca (ela quase sempre só rola a lista)
        if !widgets::touch() {
            r.request_focus();
        }
        let q = q.to_lowercase();
        let all = photo::families();
        ui.label(RichText::new(tr(&format!("{} fontes", all.len()))).size(11.5).weak());
        let list: Vec<&photo::Family> = all.iter().filter(|f| q.is_empty() || f.name.to_lowercase().contains(&q)).collect();
        let row = ui.text_style_height(&egui::TextStyle::Button) + ui.spacing().item_spacing.y + 2.0;
        egui::ScrollArea::vertical().id_salt((id, "lista")).max_height(300.0).show_rows(ui, row, list.len(), |ui, range| {
            for f in &list[range] {
                if ui.selectable_label(f.name.eq_ignore_ascii_case(font), &f.name).clicked() {
                    *font = f.name.clone();
                    ui.close_menu();
                }
            }
        });
    });
}

/// Cor sólida ou degradê (duas cores).
fn fill_editor(ui: &mut Ui, fill: &mut Fill) {
    ui.horizontal(|ui| {
        ui.label(tr("Cor"));
        let mut grad = matches!(fill, Fill::Linear { .. });
        match fill {
            Fill::Solid(c) => {
                let mut col = c32(*c);
                egui::color_picker::color_edit_button_srgba(ui, &mut col, egui::color_picker::Alpha::OnlyBlend);
                *c = arr(col);
            }
            Fill::Linear { from, to, .. } => {
                for c in [from, to] {
                    let mut col = c32(*c);
                    egui::color_picker::color_edit_button_srgba(ui, &mut col, egui::color_picker::Alpha::OnlyBlend);
                    *c = arr(col);
                }
            }
        }
        if widgets::check(ui, &mut grad, tr("Degradê")).changed() {
            *fill = if grad {
                let c = fill.main_color();
                Fill::Linear { a: [0.0, 0.0], b: [0.0, 1.0], from: c, to: [255, 255, 255, 255] }
            } else {
                Fill::Solid(fill.main_color())
            };
        }
    });
}

fn adjust_editor(ui: &mut Ui, p: &Palette, a: &mut Adjust) {
    for (label, v, min) in [
        ("Exposição", &mut a.exposure, -1.0),
        ("Brilho", &mut a.brightness, -1.0),
        ("Contraste", &mut a.contrast, -1.0),
        ("Realces", &mut a.highlights, -1.0),
        ("Sombras", &mut a.shadows, -1.0),
        ("Saturação", &mut a.saturation, -1.0),
        ("Vibração", &mut a.vibrance, -1.0),
        ("Temperatura", &mut a.temperature, -1.0),
        ("Matiz", &mut a.tint, -1.0),
        ("Nitidez", &mut a.sharpness, 0.0),
        ("Vinheta", &mut a.vignette, -1.0),
    ] {
        slider(ui, p, label, v, min);
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Curva de tons")).size(13.0));
        if !a.curve.is_empty() && ui.small_button(tr("Restaurar")).clicked() {
            a.curve.clear();
        }
    });
    curve_editor(ui, p, &mut a.curve);
    if ui.add_enabled(*a != Adjust::default(), egui::Button::new(tr("Restaurar luz e cor"))).clicked() {
        *a = Adjust::default();
    }
}

/// Controle de −100 a 100 (ou 0 a 100 quando `min` = 0); dois cliques voltam ao zero.
fn slider(ui: &mut Ui, p: &Palette, label: &str, v: &mut f32, min: f32) {
    ui.horizontal(|ui| {
        let (lr, _) = ui.allocate_exact_size(vec2(84.0, 18.0), Sense::hover());
        let (pos, al) = if widgets::rtl() { (lr.right_center(), Align2::RIGHT_CENTER) } else { (lr.left_center(), Align2::LEFT_CENTER) };
        ui.painter().text(pos, al, tr(label), FontId::proportional(12.5), p.text);
        let mut x = *v * 100.0;
        ui.spacing_mut().slider_width = (ui.available_width() - 40.0).max(60.0);
        ui.visuals_mut().widgets.inactive.bg_fill = p.border;
        ui.visuals_mut().widgets.inactive.weak_bg_fill = p.border;
        let r = ui.add(crate::widgets::Slider::new(&mut x, (min * 100.0)..=100.0).show_value(false).trailing_fill(min == 0.0));
        if r.double_clicked() {
            x = 0.0;
        }
        *v = (x / 100.0).clamp(min, 1.0);
        let shown = (*v * 100.0).round() as i32;
        ui.label(RichText::new(if shown > 0 && min < 0.0 { format!("+{shown}") } else { shown.to_string() }).size(12.0).color(if shown == 0 { p.muted } else { p.text }));
    });
}

/// Curva de tons num quadrado: arrastar pontos, clicar para pôr, botão direito para tirar.
fn curve_editor(ui: &mut Ui, p: &Palette, curve: &mut Vec<[f32; 2]>) {
    let side = ui.available_width().min(220.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4, p.input);
    painter.rect_stroke(rect, 4, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
    for k in 1..4 {
        let t = k as f32 / 4.0;
        painter.line_segment([pos2(rect.min.x + rect.width() * t, rect.min.y), pos2(rect.min.x + rect.width() * t, rect.max.y)], Stroke::new(1.0f32, p.border));
        painter.line_segment([pos2(rect.min.x, rect.min.y + rect.height() * t), pos2(rect.max.x, rect.min.y + rect.height() * t)], Stroke::new(1.0f32, p.border));
    }
    let to_s = |q: [f32; 2]| pos2(rect.min.x + q[0] * rect.width(), rect.max.y - q[1] * rect.height());
    let to_q = |s: Pos2| [((s.x - rect.min.x) / rect.width()).clamp(0.0, 1.0), ((rect.max.y - s.y) / rect.height()).clamp(0.0, 1.0)];
    if curve.len() < 2 {
        *curve = vec![[0.0, 0.0], [1.0, 1.0]];
    }
    let lut = photo::curve_lut(curve);
    let pts: Vec<Pos2> = (0..64).map(|i| {
        let x = i as f32 / 63.0;
        to_s([x, lut[(x * 255.0) as usize]])
    }).collect();
    painter.add(egui::Shape::line(pts, Stroke::new(2.0f32, p.accent)));
    let id = ui.id().with("curva_ponto");
    let mut dragging: Option<usize> = ui.data(|d| d.get_temp(id));
    if resp.drag_started() {
        if let Some(pos) = resp.interact_pointer_pos() {
            dragging = curve.iter().position(|q| to_s(*q).distance(pos) < 10.0).or_else(|| {
                let q = to_q(pos);
                curve.push(q);
                curve.sort_by(|a, b| a[0].total_cmp(&b[0]));
                curve.iter().position(|c| *c == q)
            });
        }
    }
    if resp.dragged() {
        if let (Some(i), Some(pos)) = (dragging, resp.interact_pointer_pos()) {
            let mut q = to_q(pos);
            let n = curve.len();
            if i == 0 {
                q[0] = 0.0;
            } else if i == n - 1 {
                q[0] = 1.0;
            } else {
                // vão estreito demais entre os vizinhos: fica no meio (clamp com mínimo maior que o máximo derrubaria o app)
                let (lo, hi) = (curve[i - 1][0] + 0.02, curve[i + 1][0] - 0.02);
                q[0] = if lo <= hi { q[0].clamp(lo, hi) } else { (curve[i - 1][0] + curve[i + 1][0]) / 2.0 };
            }
            curve[i] = q;
        }
    }
    if resp.drag_stopped() {
        dragging = None;
    }
    if resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            if !curve.iter().any(|q| to_s(*q).distance(pos) < 10.0) {
                let q = to_q(pos);
                curve.push([q[0], lut[(q[0] * 255.0) as usize]]);
                curve.sort_by(|a, b| a[0].total_cmp(&b[0]));
            }
        }
    }
    if resp.secondary_clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            if let Some(i) = curve.iter().position(|q| to_s(*q).distance(pos) < 10.0) {
                if i != 0 && i != curve.len() - 1 {
                    curve.remove(i);
                }
            }
        }
    }
    ui.data_mut(|d| match dragging {
        Some(i) => d.insert_temp(id, i),
        None => d.remove::<usize>(id),
    });
    for q in curve.iter() {
        painter.circle_filled(to_s(*q), 5.0, p.card);
        painter.circle_stroke(to_s(*q), 5.0, Stroke::new(2.0f32, p.accent));
    }
    if curve.len() == 2 && curve[0] == [0.0, 0.0] && curve[1] == [1.0, 1.0] {
        curve.clear();
    }
}

/// Mantém a proporção `r` ao arrastar um canto do recorte, ancorado no canto oposto e dentro da imagem.
fn fix_ratio(c: [f32; 4], r: f32, handle: u8, maxw: f32, maxh: f32) -> [f32; 4] {
    let (mut w, mut h) = (c[2] - c[0], c[3] - c[1]);
    if w / h > r {
        w = h * r;
    } else {
        h = w / r;
    }
    let (ax, ay, sx, sy) = match handle {
        0 => (c[2], c[3], -1.0, -1.0),
        1 => (c[0], c[3], 1.0, -1.0),
        2 => (c[0], c[1], 1.0, 1.0),
        _ => (c[2], c[1], -1.0, 1.0),
    };
    let max_w = if sx > 0.0 { maxw - ax } else { ax };
    let max_h = if sy > 0.0 { maxh - ay } else { ay };
    let k = (max_w / w).min(max_h / h).min(1.0);
    let (w, h) = (w * k, h * k);
    let (x0, x1) = if sx > 0.0 { (ax, ax + w) } else { (ax - w, ax) };
    let (y0, y1) = if sy > 0.0 { (ay, ay + h) } else { (ay - h, ay) };
    [x0, y0, x1, y1]
}

// ------------------------------------------------------------------ ícones das ferramentas

fn tool_icon(painter: &egui::Painter, t: Tool, c: Pos2, col: Color32) {
    let name = match t {
        Tool::Move => "mover",
        Tool::Select => "selecao",
        Tool::Retouch => "retoque",
        Tool::Text => "texto",
        Tool::Shape => "formas",
        Tool::Brush => "colorir",
        Tool::Eraser => "borracha",
        Tool::Bucket => "balde",
        Tool::Gradient => "degrade",
        Tool::Picker => "conta_gotas",
        Tool::Crop => "recortar",
    };
    crate::ico::text(painter, c, Align2::CENTER_CENTER, name, 20.0, col);
}

fn image_icon(painter: &egui::Painter, c: Pos2, col: Color32) {
    crate::ico::text(painter, c, Align2::CENTER_CENTER, "adicionar_imagem", 20.0, col);
}

/// Ícone de alinhar: uma linha-guia e duas barras encostadas nela.
fn align_icon(painter: &egui::Painter, a: photo::Align, c: Pos2, col: Color32) {
    let st = Stroke::new(1.4f32, col);
    let bar = |r: Rect| painter.rect_filled(r, 1, col);
    match a {
        photo::Align::Left | photo::Align::CenterH | photo::Align::Right => {
            let x = match a {
                photo::Align::Left => c.x - 8.0,
                photo::Align::Right => c.x + 8.0,
                _ => c.x,
            };
            painter.line_segment([pos2(x, c.y - 9.0), pos2(x, c.y + 9.0)], st);
            for (y, w) in [(c.y - 4.0, 12.0), (c.y + 4.0, 7.0)] {
                let x0 = match a {
                    photo::Align::Left => x + 2.0,
                    photo::Align::Right => x - 2.0 - w,
                    _ => x - w / 2.0,
                };
                bar(Rect::from_min_size(pos2(x0, y - 2.0), vec2(w, 4.0)));
            }
        }
        _ => {
            let y = match a {
                photo::Align::Top => c.y - 8.0,
                photo::Align::Bottom => c.y + 8.0,
                _ => c.y,
            };
            painter.line_segment([pos2(c.x - 9.0, y), pos2(c.x + 9.0, y)], st);
            for (x, h) in [(c.x - 4.0, 12.0), (c.x + 4.0, 7.0)] {
                let y0 = match a {
                    photo::Align::Top => y + 2.0,
                    photo::Align::Bottom => y - 2.0 - h,
                    _ => y - h / 2.0,
                };
                bar(Rect::from_min_size(pos2(x - 2.0, y0), vec2(4.0, h)));
            }
        }
    }
}

/// Nome de uma camada de texto: a primeira linha, curta.
/// A palavra em volta da letra `i` (início, fim); fora de palavra, só o ponto.
pub(crate) fn word_at<T>(cs: &[(char, T)], i: usize) -> (usize, usize) {
    let i = i.min(cs.len());
    let on = |j: usize| cs.get(j).is_some_and(|c| is_word(c.0));
    let k = if on(i) { i } else if i > 0 && on(i - 1) { i - 1 } else { return (i, i) };
    let (mut a, mut b) = (k, k + 1);
    while a > 0 && on(a - 1) {
        a -= 1;
    }
    while on(b) {
        b += 1;
    }
    (a, b)
}

fn d_editable(doc: Option<&Doc>, l: &Layer) -> bool {
    doc.is_some_and(|d| d.editable(l))
}

fn auto_name(text: &str) -> String {
    let text = text.replace('*', "");
    let first = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if first.is_empty() {
        return tr("Texto");
    }
    let mut out: String = first.chars().take(28).collect();
    if first.chars().count() > 28 {
        out.push('…');
    }
    out
}

impl PhotoPage {
    fn set_marquee(&mut self, m: Option<photo::Selection>) {
        self.marquee = m.filter(|m| !m.is_empty());
        self.marquee_ver += 1;
    }

    fn invert_marquee(&mut self) {
        let Some(d) = &self.doc else { return };
        let mut m = self.marquee.clone().unwrap_or_else(|| photo::Selection::empty(d.width, d.height));
        m.invert();
        self.set_marquee(Some(m));
    }

    /// A linha tracejada em volta da seleção (refeita só quando ela muda).
    fn draw_marquee(&mut self, ui: &Ui, view: View) {
        self.draw_poly(ui, view);
        let Some(m) = &self.marquee else {
            self.marquee_tex = None;
            self.draw_obj_points(ui, view);
            return;
        };
        let s = self.preview_scale.min(1.0).max(0.05);
        // escurecer o que está fora: uma imagem por cima (perder uma linha de pixel aqui não aparece)
        if self.dim_outside {
            if self.marquee_tex.as_ref().is_none_or(|t| t.0 != self.marquee_ver) {
                let (w, h) = (((m.w as f32 * s).round() as u32).max(1), ((m.h as f32 * s).round() as u32).max(1));
                let mut px = vec![0u8; (w * h * 4) as usize];
                for y in 0..h {
                    for x in 0..w {
                        let v = m.mask[((y as f32 + 0.5) / s).min(m.h as f32 - 1.0) as usize * m.w as usize + ((x as f32 + 0.5) / s).min(m.w as f32 - 1.0) as usize];
                        px[((y * w + x) * 4 + 3) as usize] = ((255 - v) as f32 * 0.62) as u8;
                    }
                }
                let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px);
                self.marquee_tex = Some((self.marquee_ver, ui.ctx().load_texture("editor_selecao", ci, egui::TextureOptions::LINEAR)));
            }
            if let Some((_, t)) = &self.marquee_tex {
                ui.painter().image(t.id(), view.rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
        }
        // o contorno: linhas na tela, 1 pixel em qualquer zoom
        if self.marquee_lines.as_ref().is_none_or(|l| l.0 != self.marquee_ver) {
            self.marquee_lines = Some((self.marquee_ver, m.outline(s)));
        }
        if let Some((_, lines)) = &self.marquee_lines {
            let painter = ui.painter_at(ui.clip_rect().intersect(view.rect.expand(2.0)));
            let clip = painter.clip_rect();
            for l in lines {
                let (a, b) = (view.to_screen([l[0], l[1]]), view.to_screen([l[2], l[3]]));
                if Rect::from_two_pos(a, b).expand(1.0).intersects(clip) {
                    // meio pixel para a linha cair inteira num pixel da tela
                    let (a, b) = (pos2(a.x.round() + 0.5, a.y.round() + 0.5), pos2(b.x.round() + 0.5, b.y.round() + 0.5));
                    ants(&painter, &[a, b]);
                }
            }
        }
        self.draw_obj_points(ui, view);
        // seleção sendo desenhada
        // seleção sendo desenhada: o mesmo tracejado preto e branco (só branco sumia num fundo claro)
        if let Some(Drag::Select { start, points, .. }) = &self.drag {
            let last = points.last().copied().unwrap_or(*start);
            let r = Rect::from_two_pos(view.to_screen(*start), view.to_screen(last));
            let pts: Vec<Pos2> = match self.sel_kind {
                SelKind::Lasso => points.iter().map(|q| view.to_screen(*q)).collect(),
                SelKind::Ellipse => {
                    let n = ((r.width() + r.height()) / 4.0).clamp(24.0, 360.0) as usize;
                    (0..=n).map(|i| {
                        let t = i as f32 / n as f32 * std::f32::consts::TAU;
                        r.center() + vec2(t.cos() * r.width() / 2.0, t.sin() * r.height() / 2.0)
                    }).collect()
                }
                _ => vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()],
            };
            ants(ui.painter(), &pts);
        }
    }

    /// Camada de imagem escolhida e o quanto cada pixel dela está na seleção.
    fn selected_image(&self) -> Option<(Layer, u64, Arc<tiny_skia::Pixmap>, Vec<u8>)> {
        let d = self.doc.as_ref()?;
        let m = self.marquee.as_ref()?;
        let l = self.selection.first().and_then(|id| d.layer(*id)).filter(|l| l.is_image())?.clone();
        let Content::Image { asset } = l.content else { return None };
        let a = self.assets.get(&asset)?.clone();
        let w = photo::selection_in_layer(m, &l, a.width(), a.height());
        Some((l, asset, a, w))
    }

    /// Ctrl+J com seleção: a parte escolhida vira uma camada nova, no mesmo lugar.
    fn selection_to_layer(&mut self) {
        let Some((l, _, a, w)) = self.selected_image() else {
            *self.status.lock().unwrap() = Status::Failed("Escolha em Camadas a camada de imagem de onde copiar.".into());
            return;
        };
        let part = photo::keep_selected(&a, &w, true);
        let asset = photo::add_asset(&mut self.assets, part);
        let name = format!("{} ({})", l.name, tr("cópia"));
        let Some(d) = self.doc.as_mut() else { return };
        let mut n = l.clone();
        n.id = d.new_id();
        n.name = name;
        n.content = Content::Image { asset };
        n.mask = None;
        let at = d.index_of(l.id).map(|i| i + 1).unwrap_or(d.layers.len());
        d.layers.insert(at, n.clone());
        d.normalize_groups();
        self.selection = vec![n.id];
        self.commit();
    }

    /// Delete com seleção: apaga só a área na camada de imagem escolhida.
    fn clear_selected_area(&mut self) {
        let Some((l, _, a, w)) = self.selected_image() else {
            *self.status.lock().unwrap() = Status::Failed("Escolha em Camadas a camada de imagem onde apagar.".into());
            return;
        };
        let rest = photo::keep_selected(&a, &w, false);
        let asset = photo::add_asset(&mut self.assets, rest);
        if let Some(m) = self.doc.as_mut().and_then(|d| d.layer_mut(l.id)) {
            m.content = Content::Image { asset };
        }
        self.cache.clear();
        self.commit();
    }

    fn add_mask(&mut self, id: u64, sel: Option<&photo::Selection>) {
        let Some(l) = self.doc.as_ref().and_then(|d| d.layer(id)).cloned() else { return };
        let m = photo::new_mask(&l, &self.assets, sel);
        let mid = photo::add_asset(&mut self.assets, m);
        if let Some(l) = self.doc.as_mut().and_then(|d| d.layer_mut(id)) {
            l.mask = Some(mid);
        }
        self.commit();
    }

    fn mask_from_marquee(&mut self) {
        let Some(id) = self.selection.first().copied() else {
            *self.status.lock().unwrap() = Status::Failed("Escolha em Camadas a camada que vai ganhar a máscara.".into());
            return;
        };
        let m = self.marquee.clone();
        self.add_mask(id, m.as_ref());
        self.set_marquee(None);
    }

    fn invert_mask(&mut self, id: u64) {
        let Some(mid) = self.doc.as_ref().and_then(|d| d.layer(id)).and_then(|l| l.mask) else { return };
        let Some(a) = self.assets.get(&mid) else { return };
        let mut pm = (**a).clone();
        for px in pm.pixels_mut() {
            *px = tiny_skia::ColorU8::from_rgba(255, 255, 255, 255 - px.alpha()).premultiply();
        }
        let new = photo::add_asset(&mut self.assets, pm);
        if let Some(l) = self.doc.as_mut().and_then(|d| d.layer_mut(id)) {
            l.mask = Some(new);
        }
        self.commit();
    }

    fn selected_group(&self) -> Option<u64> {
        let d = self.doc.as_ref()?;
        let g = d.layer(*self.selection.first()?)?.group?;
        self.selection.iter().all(|id| d.layer(*id).is_some_and(|l| l.group == Some(g))).then_some(g)
    }

    fn group_selected(&mut self) {
        let sel = self.selection.clone();
        let name = tr("Grupo");
        if let Some(d) = self.doc.as_mut() {
            let n = d.groups.len() + 1;
            d.group_layers(&sel, &format!("{name} {n}"));
        }
        self.commit();
    }

    fn ungroup_selected(&mut self) {
        let Some(g) = self.selected_group() else { return };
        if let Some(d) = self.doc.as_mut() {
            d.ungroup(g);
        }
        self.commit();
    }

    // ------------------------------------------------------------- IA

    fn run_ai(&mut self, id: u64, kind: AiKind) {
        if self.ai_busy.is_some() {
            return;
        }
        let Some(l) = self.doc.as_ref().and_then(|d| d.layer(id)).cloned() else { return };
        let Content::Image { asset } = l.content else { return };
        let Some(a) = self.assets.get(&asset).cloned() else { return };
        self.ai_busy = Some(
            match kind {
                AiKind::RemoveBg => "Tirando o fundo…",
                AiKind::RemoveBgDetailed => "Tirando o fundo (detalhado, demora mais)…",
                AiKind::Upscale => "Ampliando…",
                AiKind::Restore => "Restaurando os rostos…",
                AiKind::Colorize => "Colorindo…",
            }
            .into(),
        );
        let slot = self.ai.clone();
        std::thread::spawn(move || {
            let img = photo::rgba_from_pixmap(&a);
            let alpha: Vec<u8> = img.pixels().map(|p| p.0[3]).collect();
            let (w, h) = img.dimensions();
            let dynimg = image::DynamicImage::ImageRgba8(img);
            let no = |_: f32| {};
            let never = || false;
            // devolve a transparência original (redimensionada se a imagem cresceu)
            let with_alpha = |rgb: image::RgbImage| -> image::RgbaImage {
                let (nw, nh) = rgb.dimensions();
                let a = image::GrayImage::from_raw(w, h, alpha.clone()).unwrap_or_else(|| image::GrayImage::from_pixel(w, h, image::Luma([255])));
                let a = if (nw, nh) != (w, h) { image::imageops::resize(&a, nw, nh, image::imageops::FilterType::Triangle) } else { a };
                image::RgbaImage::from_fn(nw, nh, |x, y| {
                    let c = rgb.get_pixel(x, y).0;
                    image::Rgba([c[0], c[1], c[2], a.get_pixel(x, y).0[0]])
                })
            };
            let r: Result<image::RgbaImage, String> = match kind {
                AiKind::RemoveBg | AiKind::RemoveBgDetailed => crate::bgremove::cut(&dynimg.to_rgb8(), &crate::bgremove::Refine { detailed: kind == AiKind::RemoveBgDetailed, ..Default::default() }, &crate::bgremove::Strokes::default()).map(|(rgb, m)| {
                    let mut out = with_alpha(rgb);
                    for (p, v) in out.pixels_mut().zip(m.pixels()) {
                        p.0[3] = p.0[3].min(v.0[0]);
                    }
                    out
                }),
                AiKind::Upscale => crate::upscale::upscale(&dynimg, 2, &no, &never).map(|i| with_alpha(i.to_rgb8())),
                AiKind::Restore => crate::restore::restore(&dynimg, crate::restore::RestoreOpts { upscale: false, ..Default::default() }, &no, &never).map(|(rgb, _)| with_alpha(rgb)),
                AiKind::Colorize => crate::restore::colorize(&dynimg, &no, &never).map(with_alpha),
            };
            *slot.lock().unwrap() = Some(match r {
                Ok(img) => AiDone::Pixels(id, photo::pixmap_from_rgba(&img)),
                Err(e) => AiDone::Failed(e),
            });
        });
    }

    fn receive_ai(&mut self) {
        let done = self.ai.lock().unwrap().take();
        let Some(done) = done else { return };
        self.ai_busy = None;
        match done {
            AiDone::Pixels(id, pm) => {
                let asset = photo::add_asset(&mut self.assets, pm);
                if let Some(l) = self.doc.as_mut().and_then(|d| d.layer_mut(id)) {
                    l.content = Content::Image { asset };
                }
                self.cache.clear();
                self.commit();
                *self.status.lock().unwrap() = Status::Done("✔ Pronto.".into(), None);
            }
            AiDone::Object(id, mask, mw, mh, count) => {
                let Some(d) = &self.doc else { return };
                let Some(l) = d.layer(id) else { return };
                let Some(o) = self.obj.as_mut().filter(|o| o.layer == id) else { return };
                o.sent = count;
                let found = photo::selection_from_layer(l, &mask, mw, mh, d.width, d.height);
                let mut m = o.base.clone().unwrap_or_else(|| photo::Selection::empty(d.width, d.height));
                m.combine(&found, if o.op == photo::SelOp::Subtract { photo::SelOp::Subtract } else { photo::SelOp::Add });
                self.set_marquee(Some(m));
            }
            AiDone::Failed(e) => *self.status.lock().unwrap() = Status::Failed(e),
        }
    }

    // ------------------------------------------------------------- vários tamanhos

    fn sizes_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.sizes_open || self.doc.is_none() {
            return;
        }
        let mut close = false;
        let mut go = false;
        egui::Modal::new(egui::Id::new("editor_tamanhos")).show(ctx, |ui| {
            ui.set_width(widgets::modal_width(ui.ctx(), 380.0));
            ui.label(RichText::new(tr("Exportar em vários tamanhos")).family(bold()).size(16.0).color(p.text));
            widgets::hint(ui, p, "Um arquivo por tamanho marcado, na mesma pasta, com o tamanho no nome.");
            ui.add_space(6.0);
            for (w, h, on) in &mut self.sizes {
                let name = match (*w, *h) {
                    (1920, 1080) => tr("Full HD"),
                    (1280, 720) => tr("Thumbnail do YouTube"),
                    (1080, 1080) => tr("Quadrado (Instagram)"),
                    (1080, 1350) => tr("Retrato (feed)"),
                    (1080, 1920) => tr("Vertical (Stories, Reels, TikTok)"),
                    _ => String::new(),
                };
                widgets::check(ui, on, format!("{w} × {h}   {name}"));
            }
            ui.horizontal(|ui| {
                if ui.button(tr("+ Outro tamanho")).clicked() {
                    self.sizes.push((800, 800, true));
                }
                let custom = self.sizes.len() > 5;
                if let Some(last) = self.sizes.last_mut().filter(|_| custom) {
                    ui.add(egui::DragValue::new(&mut last.0).range(1..=12000).suffix(" px"));
                    ui.label("×");
                    ui.add(egui::DragValue::new(&mut last.1).range(1..=12000).suffix(" px"));
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(tr("Encaixe"));
                widgets::segmented(ui, p, &mut self.sizes_fill, &[(true, "Preencher (corta)"), (false, "Inteira (com bordas)")]);
            });
            ui.horizontal(|ui| {
                ui.label(tr("Formato"));
                widgets::segmented(ui, p, &mut self.sizes_ext, &[("png", "PNG"), ("jpg", "JPG"), ("webp", "WEBP")]);
            });
            limit_row(ui, &mut self.limit_on, &mut self.limit_mb);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if widgets::primary(ui, p, "Escolher a pasta e exportar", self.sizes.iter().any(|s| s.2)) {
                    go = true;
                }
                if widgets::secondary(ui, p, "Fechar", true) {
                    close = true;
                }
            });
        });
        if close {
            self.sizes_open = false;
        }
        if go {
            crate::picker::Dialog::new("foto_tamanhos").dir(self.source_path.as_ref().or(self.project_path.as_ref()).and_then(|s| s.parent())).pick_folder();
        }
    }

    fn sizes_to(&mut self, dir: PathBuf) {
        {
            self.commit();
            self.sizes_open = false;
            let Some(doc) = self.doc.clone() else { return };
            let assets: Assets = doc.assets_used().into_iter().filter_map(|id| self.assets.get(&id).map(|a| (id, a.clone()))).collect();
            let stem = self.source_path.as_ref().or(self.project_path.as_ref()).and_then(|s| s.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| tr("imagem"));
            let sizes: Vec<(u32, u32)> = self.sizes.iter().filter(|s| s.2).map(|s| (s.0, s.1)).collect();
            let (fill, ext) = (self.sizes_fill, self.sizes_ext);
            let limit = self.limit_on.then(|| (self.limit_mb as f64 * 1024.0 * 1024.0) as u64);
            let slot = self.status.clone();
            *slot.lock().unwrap() = Status::Busy("Exportando…".into());
            std::thread::spawn(move || {
                let full = photo::flatten(&doc, &assets);
                let bg = if ext == "jpg" { Some(doc.background.unwrap_or([255, 255, 255, 255])) } else { doc.background };
                let mut n = 0;
                for (w, h) in &sizes {
                    let img = photo::fit_to(&full, *w, *h, fill, bg);
                    let out = dir.join(format!("{stem}_{w}x{h}.{ext}"));
                    let fmt = crate::imaging::Fmt::from_path(&out);
                    let r = photo::encode_limited(img, fmt, limit).and_then(|(b, _)| std::fs::write(&out, b).map_err(|e| e.to_string()));
                    if let Err(e) = r {
                        *slot.lock().unwrap() = Status::Failed(e);
                        return;
                    }
                    n += 1;
                }
                *slot.lock().unwrap() = Status::Done(format!("✔ {} imagens exportadas", n), Some(dir));
            });
        }
    }
}

impl PhotoPage {
    // ------------------------------------------------------------- laço poligonal e magnético

    fn poly_ui(&mut self, ui: &Ui, resp: &egui::Response, view: View, shift: bool, ctrl: bool) {
        let magnetic = self.lasso_kind == LassoKind::Magnetic;
        let hover = resp.hover_pos();
        // o trecho que segue o mouse
        if let (Some(pl), Some(h)) = (self.poly.as_mut(), hover) {
            let mut c = view.to_canvas(h);
            if let Some(e) = &pl.edges {
                c = e.snap(c, 10.0 / view.zoom);
            }
            if (c[0] - pl.hover[0]).hypot(c[1] - pl.hover[1]) > 0.5 / view.zoom.max(0.01) {
                pl.hover = c;
                let last = *pl.points.last().unwrap_or(&c);
                pl.live = match &pl.edges {
                    Some(e) => e.path(last, c),
                    None => vec![c],
                };
                // magnético: um ponto fixo sozinho a cada trecho longo
                if magnetic && pl.live.len() > 70 {
                    let cut = pl.live.len() * 2 / 3;
                    let fixed: Vec<[f32; 2]> = pl.live.drain(..cut).collect();
                    pl.points.extend(fixed);
                }
            }
        }
        if resp.double_clicked() {
            self.close_poly();
            return;
        }
        if !resp.clicked() {
            return;
        }
        let Some(pos) = resp.interact_pointer_pos() else { return };
        let mut c = view.to_canvas(pos);
        match self.poly.as_mut() {
            None => {
                let op = if ctrl { photo::SelOp::Subtract } else if shift { photo::SelOp::Add } else { photo::SelOp::Replace };
                let edges = if magnetic {
                    self.doc.as_ref().map(|d| {
                        let k = (1000.0 / d.width.max(d.height) as f32).min(1.0);
                        Arc::new(photo::EdgeMap::new(&photo::render(d, &self.assets, k, &mut RenderCache::default()), k))
                    })
                } else {
                    None
                };
                if let Some(e) = &edges {
                    c = e.snap(c, 10.0 / view.zoom);
                }
                self.poly = Some(Poly { points: vec![c], live: Vec::new(), op, edges, hover: c });
                let _ = ui;
            }
            Some(pl) => {
                let first = pl.points[0];
                let near_first = view.to_screen(first).distance(pos) < 10.0;
                if near_first && pl.points.len() >= 3 {
                    self.close_poly();
                    return;
                }
                if pl.edges.is_some() {
                    let live = std::mem::take(&mut pl.live);
                    pl.points.extend(live);
                } else {
                    pl.points.push(c);
                }
            }
        }
    }

    fn close_poly(&mut self) {
        let Some(mut pl) = self.poly.take() else { return };
        pl.points.extend(std::mem::take(&mut pl.live));
        let Some(d) = &self.doc else { return };
        if pl.points.len() < 3 {
            return;
        }
        let found = photo::Selection::lasso(d.width, d.height, &pl.points);
        let mut m = match (&self.marquee, pl.op) {
            (Some(old), photo::SelOp::Add | photo::SelOp::Subtract) => old.clone(),
            _ => photo::Selection::empty(d.width, d.height),
        };
        m.combine(&found, if pl.op == photo::SelOp::Replace { photo::SelOp::Add } else { pl.op });
        self.set_marquee(Some(m));
    }

    fn draw_poly(&self, ui: &Ui, view: View) {
        let Some(pl) = &self.poly else { return };
        let mut pts: Vec<Pos2> = pl.points.iter().map(|q| view.to_screen(*q)).collect();
        pts.extend(pl.live.iter().map(|q| view.to_screen(*q)));
        if pts.len() >= 2 {
            ui.painter().add(egui::Shape::line(pts.clone(), Stroke::new(2.5f32, Color32::from_black_alpha(160))));
            ui.painter().add(egui::Shape::line(pts, Stroke::new(1.2f32, Color32::WHITE)));
        }
        if let Some(f) = pl.points.first() {
            let c = view.to_screen(*f);
            ui.painter().circle_filled(c, 5.0, Color32::WHITE);
            ui.painter().circle_stroke(c, 5.0, Stroke::new(1.5f32, Color32::BLACK));
        }
        if pl.edges.is_none() {
            for q in pl.points.iter().skip(1) {
                ui.painter().circle_filled(view.to_screen(*q), 3.0, Color32::WHITE);
            }
        }
    }

    // ------------------------------------------------------------- objeto com IA

    /// Manda os cliques novos do objeto para a IA (um pedido por vez).
    fn run_object(&mut self) {
        if self.ai_busy.is_some() {
            return;
        }
        let Some(o) = &self.obj else { return };
        let count = o.pos.len() + o.neg.len();
        if count == o.sent || o.pos.is_empty() {
            return;
        }
        let Some(l) = self.doc.as_ref().and_then(|d| d.layer(o.layer)) else { return };
        let Content::Image { asset } = l.content else { return };
        let Some(a) = self.assets.get(&asset).cloned() else { return };
        let (pos, neg, lid) = (o.pos.clone(), o.neg.clone(), o.layer);
        let slot = self.ai.clone();
        self.ai_busy = Some("Reconhecendo o objeto…".into());
        std::thread::spawn(move || {
            let rgb = image::DynamicImage::ImageRgba8(photo::rgba_from_pixmap(&a)).to_rgb8();
            let (w, h) = rgb.dimensions();
            let p: Vec<(f32, f32)> = pos.iter().map(|q| (q[0], q[1])).collect();
            let n: Vec<(f32, f32)> = neg.iter().map(|q| (q[0], q[1])).collect();
            let r = crate::segment::object_points(&rgb, &p, &n);
            *slot.lock().unwrap() = Some(match r {
                Ok(m) => AiDone::Object(lid, m.into_raw(), w, h, count),
                Err(e) => AiDone::Failed(e),
            });
        });
    }

    /// Os cliques do objeto: verdes somam, vermelhos tiram.
    fn draw_obj_points(&self, ui: &Ui, view: View) {
        let Some(o) = &self.obj else { return };
        let Some(l) = self.doc.as_ref().and_then(|d| d.layer(o.layer)) else { return };
        let Content::Image { asset } = l.content else { return };
        let Some(a) = self.assets.get(&asset) else { return };
        let (kx, ky) = (l.w / a.width() as f32, l.height() / a.height() as f32);
        let t = l.transform();
        for (pts, col, sign) in [(&o.pos, Color32::from_rgb(52, 199, 89), "+"), (&o.neg, Color32::from_rgb(241, 48, 48), "−")] {
            for q in pts.iter() {
                let mut pt = [tiny_skia::Point::from_xy(q[0] * kx, q[1] * ky)];
                t.map_points(&mut pt);
                let c = view.to_screen([pt[0].x, pt[0].y]);
                ui.painter().circle_filled(c, 7.0, col);
                ui.painter().circle_stroke(c, 7.0, Stroke::new(1.5f32, Color32::WHITE));
                ui.painter().text(c, Align2::CENTER_CENTER, sign, FontId::new(12.0, bold()), Color32::WHITE);
            }
        }
    }

    // ------------------------------------------------------------- barra de ações da seleção

    fn selection_bar(&mut self, ui: &mut Ui, p: &Palette, view: View, area: Rect) {
        if self.marquee.is_none() || self.drag.is_some() || self.poly.is_some() {
            return;
        }
        let ver = self.marquee_ver;
        if self.marquee_bounds.as_ref().is_none_or(|b| b.0 != ver) {
            let b = self.marquee.as_ref().and_then(|m| m.bounds());
            self.marquee_bounds = Some((ver, b));
        }
        let Some((_, Some(b))) = self.marquee_bounds else { return };
        let r = Rect::from_min_max(view.to_screen([b[0] as f32, b[1] as f32]), view.to_screen([b[2] as f32, b[3] as f32]));
        let bar_w = 500.0f32.min(area.width() - 20.0);
        // estreito (celular): duas linhas em vez de cortar os nomes
        let two = bar_w < 480.0;
        let bar_h = if two { 72.0 } else { 34.0 };
        let x = (r.center().x - bar_w / 2.0).clamp(area.min.x + 10.0, area.max.x - bar_w - 10.0);
        let y = if r.max.y + 10.0 + bar_h < area.max.y - 50.0 { r.max.y + 10.0 } else { (r.min.y - bar_h - 10.0).max(area.min.y + 10.0) };
        let bar = Rect::from_min_size(pos2(x, y), vec2(bar_w, bar_h));
        ui.painter().rect_filled(bar.expand(2.0), 8, Color32::from_black_alpha(60));
        ui.painter().rect_filled(bar, 8, p.card);
        ui.painter().rect_stroke(bar, 8, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
        let mut act = 0u8;
        let items = [
            (1, "Copiar", "Copia a área para uma camada nova (Ctrl+J)"),
            (2, "Recortar", "Tira a área da camada e põe numa camada nova"),
            (3, "Apagar", "Apaga a área na camada escolhida (Delete)"),
            (4, "Preencher", "Pinta a área com a cor principal"),
            (5, "Máscara", "A área vira a máscara da camada escolhida"),
            (6, "Cortar aqui", "Corta a imagem inteira na caixa da seleção"),
            (7, "Inverter", "Escolhe o contrário (Ctrl+Shift+I)"),
            (8, "", "Desmarcar (Ctrl+D)"),
        ];
        let size = if widgets::touch() { 14.0 } else { 12.5 };
        let inner = bar.shrink2(vec2(6.0, 4.0));
        let mut button = |ui: &mut Ui, k: u8, label: &str, tip: &str, at: Option<Rect>| {
            let b = if k == 8 {
                egui::Button::image(crate::ico::img("fechar", 14.0)).frame(false)
            } else {
                egui::Button::new(RichText::new(tr(label)).size(size).color(p.text)).frame(false)
            };
            let r = match at {
                Some(rect) => ui.put(rect, b),
                None => ui.add(b),
            };
            if r.on_hover_text(tr(tip)).clicked() {
                act = k;
            }
        };
        if two {
            // duas linhas de quatro, do mesmo tamanho: mexer na camada | a seleção
            let w = ((inner.width() - 3.0 * 4.0) / 4.0).floor();
            for (i, (k, label, tip)) in items.iter().enumerate() {
                let (row, col) = ((i / 4) as f32, (i % 4) as f32);
                let rect = Rect::from_min_size(pos2(inner.min.x + col * (w + 4.0), inner.min.y + 1.0 + row * 32.0), vec2(w, 30.0));
                button(ui, *k, label, tip, Some(widgets::mirror(rect, inner)));
            }
        } else {
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(Align::Center)), |ui| {
                ui.spacing_mut().item_spacing.x = 13.0;
                for (k, label, tip) in items {
                    if matches!(k, 4 | 7) {
                        // separa os grupos: mexer na camada | a seleção
                        ui.add(egui::Separator::default().vertical().spacing(0.0));
                    }
                    button(ui, k, label, tip, None);
                }
            });
        }
        match act {
            1 => self.selection_to_layer(),
            2 => self.cut_to_layer(),
            3 => self.clear_selected_area(),
            4 => self.fill_selection(),
            5 => self.mask_from_marquee(),
            6 => self.crop_to_selection(),
            7 => self.invert_marquee(),
            8 => self.set_marquee(None),
            _ => {}
        }
    }

    /// Recortar: a área sai da camada e vai para uma camada nova.
    fn cut_to_layer(&mut self) {
        let Some((l, _, a, w)) = self.selected_image() else {
            *self.status.lock().unwrap() = Status::Failed("Escolha em Camadas a camada de imagem de onde recortar.".into());
            return;
        };
        let rest = photo::keep_selected(&a, &w, false);
        let rest_id = photo::add_asset(&mut self.assets, rest);
        self.selection_to_layer();
        if let Some(m) = self.doc.as_mut().and_then(|d| d.layer_mut(l.id)) {
            m.content = Content::Image { asset: rest_id };
        }
        self.cache.clear();
        self.commit();
    }

    /// Preencher: na camada de imagem escolhida, ou numa camada de pintura nova.
    fn fill_selection(&mut self) {
        let Some(m) = self.marquee.clone() else { return };
        let target = self.selection.first().and_then(|id| self.doc.as_ref()?.layer(*id)).filter(|l| l.is_image()).map(|l| l.id);
        let id = match target {
            Some(id) => id,
            None => {
                let above = self.selection.first().copied();
                let name = tr("Preenchimento");
                let Some(d) = self.doc.as_mut() else { return };
                let id = d.new_paint_layer(&name, &mut self.assets, above);
                self.selection = vec![id];
                id
            }
        };
        let Some(l) = self.doc.as_ref().and_then(|d| d.layer(id)).cloned() else { return };
        let Content::Image { asset } = l.content else { return };
        let Some(base) = self.assets.get(&asset).cloned() else { return };
        let mut solid = (*base).clone();
        solid.fill(tiny_skia::Color::from_rgba8(self.primary[0], self.primary[1], self.primary[2], self.primary[3]));
        let w = photo::selection_in_layer(&m, &l, base.width(), base.height());
        let out = photo::blend_masked(&base, &solid, &w);
        let new = photo::add_asset(&mut self.assets, out);
        if let Some(l) = self.doc.as_mut().and_then(|d| d.layer_mut(id)) {
            l.content = Content::Image { asset: new };
        }
        self.cache.clear();
        self.commit();
    }

    /// Corta a imagem na caixa da seleção.
    fn crop_to_selection(&mut self) {
        let Some(b) = self.marquee.as_ref().and_then(|m| m.bounds()) else { return };
        if let Some(d) = self.doc.as_mut() {
            d.crop([b[0] as f32, b[1] as f32, b[2] as f32, b[3] as f32]);
        }
        self.set_marquee(None);
        self.fit = true;
        self.commit();
    }
}
