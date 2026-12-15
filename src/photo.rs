//! Editor de imagens por camadas. Um documento (`Doc`) é uma tela (tamanho e fundo) com camadas empilhadas: imagens
//! (fotos, PNGs e camadas de pintura), caixas de texto e formas. Cada camada tem posição, tamanho, giro, opacidade,
//! modo de mesclagem, sombra, contorno e ajustes de luz e cor. Os pixels das imagens ficam em `Assets`, fora do
//! documento: o documento é leve e o histórico guarda cópias dele (desfazer), e cada pincelada vira um asset novo.
//!
//! A composição é do tiny-skia (transformações, opacidade e modos de mesclagem); a prévia renderiza menor e guarda
//! cada camada pronta em `RenderCache`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use image::RgbaImage;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use tiny_skia::{Pixmap, Transform};

// ------------------------------------------------------------------ o documento

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Adjust {
    /// Todos de −1 a 1 (0 = sem mudança), menos nitidez (0 a 1).
    pub exposure: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub temperature: f32,
    pub tint: f32,
    pub sharpness: f32,
    pub vignette: f32,
    /// Curva de tons: pontos (entrada, saída) de 0 a 1, em ordem; vazia = reta.
    pub curve: Vec<[f32; 2]>,
}

impl Default for Adjust {
    fn default() -> Self {
        Adjust {
            exposure: 0.0,
            brightness: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            saturation: 0.0,
            vibrance: 0.0,
            temperature: 0.0,
            tint: 0.0,
            sharpness: 0.0,
            vignette: 0.0,
            curve: Vec::new(),
        }
    }
}

impl Adjust {
    pub fn is_identity(&self) -> bool {
        let curve_flat = self.curve.iter().all(|p| (p[0] - p[1]).abs() < 1e-4);
        *self == Adjust { curve: self.curve.clone(), ..Adjust::default() } && curve_flat
    }
}

// i18n: fora
/// Fonte de quem não escolheu outra.
pub const DEFAULT_FONT: &str = if cfg!(target_os = "android") { "Roboto" } else { "Segoe UI" };
/// Para letras que a fonte escolhida não tem (chinês, japonês, coreano, árabe…).
#[cfg(windows)]
const FALLBACK_FONTS: &[(&str, u32)] = &[("segoeui.ttf", 0), ("msyh.ttc", 0), ("YuGothM.ttc", 0), ("malgun.ttf", 0), ("arial.ttf", 0), ("seguisym.ttf", 0)];
const PROJECT_MAGIC: &[u8] = b"CONVER-PROJETO-1\n";
#[cfg(windows)]
const FONTS_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts";
// i18n: dentro

/// Cor sólida ou degradê linear (pontas em fração da caixa da camada).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Fill {
    Solid([u8; 4]),
    Linear { a: [f32; 2], b: [f32; 2], from: [u8; 4], to: [u8; 4] },
}

impl Fill {
    pub fn main_color(&self) -> [u8; 4] {
        match self {
            Fill::Solid(c) => *c,
            Fill::Linear { from, .. } => *from,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
}

pub const BLENDS: &[(Blend, &str)] = &[
    (Blend::Normal, "Normal"),
    (Blend::Multiply, "Multiplicar"),
    (Blend::Screen, "Tela"),
    (Blend::Overlay, "Sobrepor"),
    (Blend::Darken, "Escurecer"),
    (Blend::Lighten, "Clarear"),
];

impl Blend {
    fn skia(self) -> tiny_skia::BlendMode {
        match self {
            Blend::Normal => tiny_skia::BlendMode::SourceOver,
            Blend::Multiply => tiny_skia::BlendMode::Multiply,
            Blend::Screen => tiny_skia::BlendMode::Screen,
            Blend::Overlay => tiny_skia::BlendMode::Overlay,
            Blend::Darken => tiny_skia::BlendMode::Darken,
            Blend::Lighten => tiny_skia::BlendMode::Lighten,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShapeKind {
    Rect,
    Ellipse,
    Line,
    Arrow,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shadow {
    pub color: [u8; 4],
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outline {
    pub color: [u8; 4],
    pub width: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Content {
    /// Pixels (foto, PNG, camada de pintura) desenhados na caixa da camada.
    Image { asset: u64 },
    /// Caixa de texto: quebra as linhas na largura da caixa; a altura acompanha o texto.
    /// Com `accent`, as palavras entre *asteriscos* saem nessa cor (e os asteriscos não aparecem).
    Text {
        text: String,
        font: String,
        size: f32,
        bold: bool,
        fill: Fill,
        align: TextAlign,
        spacing: f32,
        #[serde(default)]
        accent: Option<[u8; 4]>,
        /// Trechos com cor própria (índices de letra no texto); o resto usa `fill`.
        #[serde(default)]
        spans: Vec<Span>,
    },
    /// Forma na caixa da camada (linha e seta vão da esquerda para a direita, no meio da altura).
    Shape { kind: ShapeKind, fill: Option<Fill>, stroke: Option<([u8; 4], f32)>, radius: f32 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub id: u64,
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f32,
    pub blend: Blend,
    /// Centro, tamanho (pixels da tela) e giro em graus.
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    pub angle: f32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub content: Content,
    pub adjust: Adjust,
    pub shadow: Option<Shadow>,
    pub outline: Option<Outline>,
    /// Máscara de camada (no espaço da imagem/caixa da camada): o alfa dela mostra (255) ou esconde (0).
    #[serde(default)]
    pub mask: Option<u64>,
    /// Máscara de recorte: só aparece onde a camada de baixo tem pixels.
    #[serde(default)]
    pub clip: bool,
    /// Desfoque da camada inteira, em pixels.
    #[serde(default)]
    pub blur: f32,
    /// Brilho externo.
    #[serde(default)]
    pub glow: Option<Glow>,
    /// Grupo (pasta) a que a camada pertence.
    #[serde(default)]
    pub group: Option<u64>,
    /// Transparência travada: pincel, balde e degradê só mudam a cor onde a camada já tem pixel.
    #[serde(default)]
    pub lock_alpha: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Glow {
    pub color: [u8; 4],
    pub size: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: u64,
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub collapsed: bool,
}

impl Layer {
    pub fn new(id: u64, name: impl Into<String>, content: Content, cx: f32, cy: f32, w: f32, h: f32) -> Self {
        Layer {
            id,
            name: name.into(),
            visible: true,
            locked: false,
            opacity: 1.0,
            blend: Blend::Normal,
            cx,
            cy,
            w,
            h,
            angle: 0.0,
            flip_h: false,
            flip_v: false,
            content,
            adjust: Adjust::default(),
            shadow: None,
            outline: None,
            mask: None,
            clip: false,
            blur: 0.0,
            glow: None,
            group: None,
            lock_alpha: false,
        }
    }

    pub fn is_image(&self) -> bool {
        matches!(self.content, Content::Image { .. })
    }

    /// Altura de verdade: a do texto acompanha as linhas.
    pub fn height(&self) -> f32 {
        match &self.content {
            Content::Text { text, font, size, bold, spacing, accent, .. } => text_height(&markup(text, *accent).0, font, *size, *bold, self.w, *spacing),
            _ => self.h,
        }
    }

    /// Da caixa da camada (0..w, 0..h) para a tela.
    pub fn transform(&self) -> Transform {
        let h = self.height();
        Transform::from_translate(self.cx, self.cy)
            .pre_rotate(self.angle)
            .pre_scale(if self.flip_h { -1.0 } else { 1.0 }, if self.flip_v { -1.0 } else { 1.0 })
            .pre_translate(-self.w / 2.0, -h / 2.0)
    }

    /// Ponto da tela → ponto na caixa da camada (pixels, 0..w, 0..h).
    pub fn to_local(&self, p: [f32; 2]) -> Option<[f32; 2]> {
        let inv = self.transform().invert()?;
        let mut pt = [tiny_skia::Point::from_xy(p[0], p[1])];
        inv.map_points(&mut pt);
        Some([pt[0].x, pt[0].y])
    }

    pub fn contains(&self, p: [f32; 2]) -> bool {
        let h = self.height();
        // linhas finas: uma folga para conseguir clicar
        let pad = if matches!(self.content, Content::Shape { kind: ShapeKind::Line | ShapeKind::Arrow, .. }) { 8.0 } else { 0.0 };
        self.to_local(p).is_some_and(|l| l[0] >= -pad && l[1] >= -pad && l[0] <= self.w + pad && l[1] <= h + pad)
    }

    /// Os quatro cantos na tela (sup. esq., sup. dir., inf. dir., inf. esq.).
    pub fn corners(&self) -> [[f32; 2]; 4] {
        let h = self.height();
        let t = self.transform();
        let mut pts = [tiny_skia::Point::from_xy(0.0, 0.0), tiny_skia::Point::from_xy(self.w, 0.0), tiny_skia::Point::from_xy(self.w, h), tiny_skia::Point::from_xy(0.0, h)];
        t.map_points(&mut pts);
        pts.map(|p| [p.x, p.y])
    }

    /// Caixa alinhada aos eixos que contém a camada (x0, y0, x1, y1).
    pub fn bounds(&self) -> [f32; 4] {
        let c = self.corners();
        let xs = c.map(|p| p[0]);
        let ys = c.map(|p| p[1]);
        [xs.iter().copied().fold(f32::MAX, f32::min), ys.iter().copied().fold(f32::MAX, f32::min), xs.iter().copied().fold(f32::MIN, f32::max), ys.iter().copied().fold(f32::MIN, f32::max)]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Doc {
    pub width: u32,
    pub height: u32,
    /// `None` = transparente.
    pub background: Option<[u8; 4]>,
    /// De baixo para cima.
    pub layers: Vec<Layer>,
    pub next_id: u64,
    #[serde(default)]
    pub groups: Vec<Group>,
}

pub type Assets = HashMap<u64, Arc<Pixmap>>;

static NEXT_ASSET: AtomicU64 = AtomicU64::new(1);

/// Guarda pixels novos e devolve o id.
pub fn add_asset(assets: &mut Assets, pm: Pixmap) -> u64 {
    let id = NEXT_ASSET.fetch_add(1, Ordering::Relaxed);
    assets.insert(id, Arc::new(pm));
    id
}

impl Doc {
    pub fn new(width: u32, height: u32, background: Option<[u8; 4]>) -> Doc {
        Doc { width: width.max(1), height: height.max(1), background, layers: Vec::new(), next_id: 1, groups: Vec::new() }
    }

    pub fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    pub fn layer(&self, id: u64) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_mut(&mut self, id: u64) -> Option<&mut Layer> {
        self.layers.iter_mut().find(|l| l.id == id)
    }

    /// Documento com a foto como primeira camada, do tamanho dela.
    pub fn from_image(img: &RgbaImage, name: &str, assets: &mut Assets) -> Doc {
        let mut d = Doc::new(img.width(), img.height(), None);
        let asset = add_asset(assets, pixmap_from_rgba(img));
        let id = d.new_id();
        d.layers.push(Layer::new(id, name, Content::Image { asset }, img.width() as f32 / 2.0, img.height() as f32 / 2.0, img.width() as f32, img.height() as f32));
        d
    }

    /// Põe uma imagem como camada nova por cima, no centro, cabendo em 80% da tela.
    pub fn insert_image(&mut self, img: &RgbaImage, name: &str, assets: &mut Assets) -> u64 {
        let asset = add_asset(assets, pixmap_from_rgba(img));
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let k = (self.width as f32 * 0.8 / iw).min(self.height as f32 * 0.8 / ih).min(1.0);
        let id = self.new_id();
        self.layers.push(Layer::new(id, name, Content::Image { asset }, self.width as f32 / 2.0, self.height as f32 / 2.0, iw * k, ih * k));
        id
    }

    /// Camada de pintura transparente do tamanho da tela, logo acima de `above` (ou no topo).
    pub fn new_paint_layer(&mut self, name: &str, assets: &mut Assets, above: Option<u64>) -> u64 {
        let pm = Pixmap::new(self.width, self.height).expect("tamanho da tela");
        let asset = add_asset(assets, pm);
        let id = self.new_id();
        let l = Layer::new(id, name, Content::Image { asset }, self.width as f32 / 2.0, self.height as f32 / 2.0, self.width as f32, self.height as f32);
        let at = above.and_then(|a| self.index_of(a)).map(|i| i + 1).unwrap_or(self.layers.len());
        self.layers.insert(at, l);
        id
    }

    /// Recorta a tela no retângulo (pixels da tela): as camadas ficam onde estavam na imagem.
    pub fn crop(&mut self, r: [f32; 4]) {
        let x0 = r[0].min(r[2]).round();
        let y0 = r[1].min(r[3]).round();
        let w = (r[0] - r[2]).abs().round().max(1.0);
        let h = (r[1] - r[3]).abs().round().max(1.0);
        for l in &mut self.layers {
            l.cx -= x0;
            l.cy -= y0;
        }
        self.width = w as u32;
        self.height = h as u32;
    }

    /// Muda o tamanho da tela mantendo o conteúdo no centro.
    pub fn resize_canvas(&mut self, w: u32, h: u32) {
        let dx = (w as f32 - self.width as f32) / 2.0;
        let dy = (h as f32 - self.height as f32) / 2.0;
        for l in &mut self.layers {
            l.cx += dx;
            l.cy += dy;
        }
        self.width = w.max(1);
        self.height = h.max(1);
    }

    /// Assets usados pelo documento.
    pub fn assets_used(&self) -> Vec<u64> {
        let mut v: Vec<u64> = self.layers.iter().filter_map(|l| if let Content::Image { asset } = l.content { Some(asset) } else { None }).collect();
        v.extend(self.layers.iter().filter_map(|l| l.mask));
        v
    }

    pub fn group(&self, id: u64) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    /// A camada aparece? (ela e o grupo dela visíveis)
    pub fn shown(&self, l: &Layer) -> bool {
        l.visible && l.group.and_then(|g| self.group(g)).is_none_or(|g| g.visible)
    }

    /// A camada pode ser mexida? (ela e o grupo dela destravados)
    pub fn editable(&self, l: &Layer) -> bool {
        !l.locked && l.group.and_then(|g| self.group(g)).is_none_or(|g| !g.locked)
    }

    /// Junta as camadas num grupo novo, no lugar da de cima delas.
    pub fn group_layers(&mut self, ids: &[u64], name: &str) -> Option<u64> {
        if ids.is_empty() {
            return None;
        }
        let gid = self.new_id();
        self.groups.push(Group { id: gid, name: name.to_string(), visible: true, locked: false, collapsed: false });
        for l in self.layers.iter_mut().filter(|l| ids.contains(&l.id)) {
            l.group = Some(gid);
        }
        self.normalize_groups();
        Some(gid)
    }

    /// Desfaz o grupo: as camadas ficam onde estão.
    pub fn ungroup(&mut self, gid: u64) {
        for l in self.layers.iter_mut().filter(|l| l.group == Some(gid)) {
            l.group = None;
        }
        self.groups.retain(|g| g.id != gid);
    }

    /// Camadas de um grupo ficam juntas (na altura da de cima delas) e grupos vazios somem.
    pub fn normalize_groups(&mut self) {
        let valid: Vec<u64> = self.groups.iter().map(|g| g.id).collect();
        for l in &mut self.layers {
            if l.group.is_some_and(|g| !valid.contains(&g)) {
                l.group = None;
            }
        }
        let mut out: Vec<Layer> = Vec::with_capacity(self.layers.len());
        let mut done: Vec<u64> = Vec::new();
        // de cima para baixo: o grupo entra inteiro onde aparece a primeira (mais alta) camada dele
        for l in self.layers.iter().rev() {
            match l.group {
                None => out.push(l.clone()),
                Some(g) if !done.contains(&g) => {
                    done.push(g);
                    out.extend(self.layers.iter().rev().filter(|m| m.group == Some(g)).cloned());
                }
                _ => {}
            }
        }
        out.reverse();
        self.layers = out;
        let used: Vec<u64> = self.layers.iter().filter_map(|l| l.group).collect();
        self.groups.retain(|g| used.contains(&g.id));
    }
}

// ------------------------------------------------------------------ alinhar

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    CenterH,
    Right,
    Top,
    Middle,
    Bottom,
}

/// Alinha as camadas: uma só, em relação à tela; várias, em relação à caixa que junta todas.
pub fn align(doc: &mut Doc, ids: &[u64], how: Align) {
    let boxes: Vec<(u64, [f32; 4])> = ids.iter().filter_map(|id| doc.layer(*id).map(|l| (*id, l.bounds()))).collect();
    if boxes.is_empty() {
        return;
    }
    let target = if boxes.len() == 1 {
        [0.0, 0.0, doc.width as f32, doc.height as f32]
    } else {
        boxes.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |a, (_, b)| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
    };
    for (id, b) in boxes {
        let (dx, dy) = match how {
            Align::Left => (target[0] - b[0], 0.0),
            Align::CenterH => ((target[0] + target[2]) / 2.0 - (b[0] + b[2]) / 2.0, 0.0),
            Align::Right => (target[2] - b[2], 0.0),
            Align::Top => (0.0, target[1] - b[1]),
            Align::Middle => (0.0, (target[1] + target[3]) / 2.0 - (b[1] + b[3]) / 2.0),
            Align::Bottom => (0.0, target[3] - b[3]),
        };
        if let Some(l) = doc.layer_mut(id) {
            l.cx += dx;
            l.cy += dy;
        }
    }
}

/// Distribui 3 ou mais camadas com o mesmo espaço entre elas (na horizontal ou na vertical).
pub fn distribute(doc: &mut Doc, ids: &[u64], horizontal: bool) {
    let mut boxes: Vec<(u64, [f32; 4])> = ids.iter().filter_map(|id| doc.layer(*id).map(|l| (*id, l.bounds()))).collect();
    if boxes.len() < 3 {
        return;
    }
    let (a, b) = if horizontal { (0, 2) } else { (1, 3) };
    boxes.sort_by(|x, y| x.1[a].total_cmp(&y.1[a]));
    let start = boxes[0].1[a];
    let end = boxes.last().unwrap().1[b];
    let total: f32 = boxes.iter().map(|(_, r)| r[b] - r[a]).sum();
    let gap = (end - start - total) / (boxes.len() - 1) as f32;
    let mut pos = start;
    for (id, r) in boxes {
        let d = pos - r[a];
        if let Some(l) = doc.layer_mut(id) {
            if horizontal {
                l.cx += d;
            } else {
                l.cy += d;
            }
        }
        pos += r[b] - r[a] + gap;
    }
}

// ------------------------------------------------------------------ pixels

pub fn pixmap_from_rgba(img: &RgbaImage) -> Pixmap {
    let mut pm = Pixmap::new(img.width().max(1), img.height().max(1)).expect("tamanho");
    for (dst, src) in pm.pixels_mut().iter_mut().zip(img.pixels()) {
        let [r, g, b, a] = src.0;
        *dst = tiny_skia::ColorU8::from_rgba(r, g, b, a).premultiply();
    }
    pm
}

pub fn rgba_from_pixmap(pm: &Pixmap) -> RgbaImage {
    let mut img = RgbaImage::new(pm.width(), pm.height());
    for (dst, src) in img.pixels_mut().zip(pm.pixels()) {
        let c = src.demultiply();
        dst.0 = [c.red(), c.green(), c.blue(), c.alpha()];
    }
    img
}

fn skia_color(c: [u8; 4]) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(c[0], c[1], c[2], c[3])
}

// ------------------------------------------------------------------ luz e cor

/// Curva monotônica (Fritsch–Carlson) pelos pontos, como tabela de 256 valores.
pub fn curve_lut(points: &[[f32; 2]]) -> [f32; 256] {
    let mut lut = [0f32; 256];
    let mut pts: Vec<[f32; 2]> = points.to_vec();
    if pts.len() < 2 {
        for (i, v) in lut.iter_mut().enumerate() {
            *v = i as f32 / 255.0;
        }
        return lut;
    }
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let n = pts.len();
    let mut d = vec![0f32; n - 1];
    for i in 0..n - 1 {
        let dx = (pts[i + 1][0] - pts[i][0]).max(1e-4);
        d[i] = (pts[i + 1][1] - pts[i][1]) / dx;
    }
    let mut m = vec![0f32; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for i in 1..n - 1 {
        m[i] = if d[i - 1] * d[i] <= 0.0 { 0.0 } else { (d[i - 1] + d[i]) / 2.0 };
    }
    for i in 0..n - 1 {
        if d[i].abs() < 1e-6 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let (a, b) = (m[i] / d[i], m[i + 1] / d[i]);
            let s = a * a + b * b;
            if s > 9.0 {
                let t = 3.0 / s.sqrt();
                m[i] = t * a * d[i];
                m[i + 1] = t * b * d[i];
            }
        }
    }
    for (k, v) in lut.iter_mut().enumerate() {
        let x = k as f32 / 255.0;
        *v = if x <= pts[0][0] {
            pts[0][1]
        } else if x >= pts[n - 1][0] {
            pts[n - 1][1]
        } else {
            let i = (0..n - 1).find(|&i| x <= pts[i + 1][0]).unwrap_or(n - 2);
            let h = (pts[i + 1][0] - pts[i][0]).max(1e-4);
            let t = (x - pts[i][0]) / h;
            let (t2, t3) = (t * t, t * t * t);
            (2.0 * t3 - 3.0 * t2 + 1.0) * pts[i][1] + (t3 - 2.0 * t2 + t) * h * m[i] + (-2.0 * t3 + 3.0 * t2) * pts[i + 1][1] + (t3 - t2) * h * m[i + 1]
        }
        .clamp(0.0, 1.0);
    }
    lut
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Luz e cor, nitidez e vinheta (a vinheta segue a imagem inteira).
pub fn adjust(img: &mut RgbaImage, a: &Adjust) {
    if a.is_identity() {
        return;
    }
    let lut = curve_lut(&a.curve);
    let curve = a.curve.len() >= 2;
    let gain = 2f32.powf(a.exposure * 2.0);
    let gamma = 2f32.powf(-a.brightness * 0.8);
    let contrast = if a.contrast >= 0.0 { 1.0 + a.contrast * 1.2 } else { 1.0 + a.contrast * 0.8 };
    let warm = a.temperature * 0.18;
    let tint = a.tint * 0.14;
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    let width = img.width() as usize;
    let (w, h) = (img.width() as f32, img.height() as f32);
    let (vcx, vcy, vrx, vry) = (w / 2.0, h / 2.0, (w / 2.0).max(1.0), (h / 2.0).max(1.0));
    img.par_chunks_mut(width * 4).enumerate().for_each(|(y, row)| {
        for x in 0..width {
            let px = &mut row[x * 4..x * 4 + 4];
            let mut c = [px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0];
            for v in c.iter_mut() {
                *v *= gain;
            }
            c[0] *= 1.0 + warm;
            c[2] *= 1.0 - warm;
            c[1] *= 1.0 - tint;
            if a.brightness != 0.0 {
                for v in c.iter_mut() {
                    *v = v.clamp(0.0, 1.0).powf(gamma);
                }
            }
            let l = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]).clamp(0.0, 1.5);
            if a.shadows != 0.0 || a.highlights != 0.0 {
                let shadow_w = (1.0 - l.min(1.0)).powi(3);
                let high_w = l.min(1.0).powi(3);
                let target = (l + a.shadows * 0.45 * shadow_w + a.highlights * 0.45 * high_w).max(0.0);
                let k = if l > 1e-4 { target / l } else { 1.0 + a.shadows.max(0.0) };
                for v in c.iter_mut() {
                    *v *= k;
                }
            }
            if a.contrast != 0.0 {
                for v in c.iter_mut() {
                    *v = (*v - 0.5) * contrast + 0.5;
                }
            }
            if a.saturation != 0.0 || a.vibrance != 0.0 {
                let l = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
                let mx = c[0].max(c[1]).max(c[2]);
                let mn = c[0].min(c[1]).min(c[2]);
                let sat = if mx > 1e-4 { (mx - mn) / mx } else { 0.0 };
                let s = 1.0 + a.saturation + a.vibrance * (1.0 - sat).powi(2) * 1.2;
                for v in c.iter_mut() {
                    *v = l + (*v - l) * s.max(0.0);
                }
            }
            if curve {
                for v in c.iter_mut() {
                    *v = lut[(v.clamp(0.0, 1.0) * 255.0) as usize];
                }
            }
            if a.vignette != 0.0 {
                let dx = (x as f32 + 0.5 - vcx) / vrx;
                let dy = (y as f32 + 0.5 - vcy) / vry;
                let d = (dx * dx + dy * dy).sqrt() / std::f32::consts::SQRT_2;
                let f = smoothstep(0.35, 1.0, d) * a.vignette.abs();
                for v in c.iter_mut() {
                    *v = if a.vignette > 0.0 { *v * (1.0 - f * 0.85) } else { *v + (1.0 - *v) * f * 0.85 };
                }
            }
            px[0] = to_u8(c[0]);
            px[1] = to_u8(c[1]);
            px[2] = to_u8(c[2]);
        }
    });
    if a.sharpness > 0.0 {
        sharpen(img, a.sharpness);
    }
}

fn sharpen(img: &mut RgbaImage, amount: f32) {
    let src = img.clone();
    let (w, h) = (img.width() as i32, img.height() as i32);
    let k = amount * 1.6;
    let width = w as usize;
    img.par_chunks_mut(width * 4).enumerate().for_each(|(y, row)| {
        let y = y as i32;
        for x in 0..w {
            let mut sum = [0f32; 3];
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let p = src.get_pixel((x + dx).clamp(0, w - 1) as u32, (y + dy).clamp(0, h - 1) as u32).0;
                    for i in 0..3 {
                        sum[i] += p[i] as f32;
                    }
                }
            }
            let px = &mut row[x as usize * 4..x as usize * 4 + 4];
            for i in 0..3 {
                let v = px[i] as f32;
                px[i] = (v + k * (v - sum[i] / 9.0)).clamp(0.0, 255.0) as u8;
            }
        }
    });
}

// ------------------------------------------------------------------ texto

#[cfg(windows)]
fn font_dir() -> PathBuf {
    std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("Fonts")
}

fn load_font(path: &Path, index: u32) -> Option<&'static FontVec> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<&'static FontVec>>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().ok()?;
    *cache.entry(format!("{}#{index}", path.display())).or_insert_with(|| {
        let data = std::fs::read(path).ok()?;
        let font = FontVec::try_from_vec_and_index(data, index).ok()?;
        Some(Box::leak(Box::new(font)))
    })
}

/// Uma família de fontes instalada: o arquivo normal e, se houver, o negrito.
#[derive(Clone, Debug)]
pub struct Family {
    pub name: String,
    regular: PathBuf,
    bold: Option<PathBuf>,
}

/// Separa "Arial Bold Italic" em ("Arial", negrito, itálico).
#[cfg(windows)]
fn split_style(name: &str) -> (String, bool, bool) {
    let mut words: Vec<&str> = name.split_whitespace().collect();
    let (mut bold, mut italic) = (false, false);
    while let Some(last) = words.last() {
        match last.to_ascii_lowercase().as_str() {
            "bold" | "negrito" => bold = true,
            "italic" | "oblique" | "itálico" => italic = true,
            "regular" | "normal" => {}
            _ => break,
        }
        words.pop();
    }
    (words.join(" "), bold, italic)
}

/// Fontes do registro do Windows (as do sistema e as do usuário): (família, negrito, itálico, arquivo).
#[cfg(windows)]
fn installed_faces() -> Vec<(String, bool, bool, PathBuf)> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let mut faces: Vec<(String, bool, bool, PathBuf)> = Vec::new();
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            let Ok(key) = winreg::RegKey::predef(root).open_subkey(FONTS_KEY) else { continue };
            for (name, _) in key.enum_values().flatten() {
                let Ok(file) = key.get_value::<String, _>(&name) else { continue };
                let path = if Path::new(&file).is_absolute() { PathBuf::from(&file) } else { font_dir().join(&file) };
                if !matches!(crate::tools::ext_lower(&path).as_str(), "ttf" | "otf" | "ttc") {
                    continue;
                }
                // "Arial Bold (TrueType)", "Cambria & Cambria Math (TrueType)": o primeiro nome, sem o tipo
                let clean = name.trim_end_matches(" (TrueType)").trim_end_matches(" (OpenType)");
                let first = clean.split(" & ").next().unwrap_or(clean).trim();
                let (family, bold, italic) = split_style(first);
                if !family.is_empty() {
                    faces.push((family, bold, italic, path));
                }
            }
        }
    faces
}

/// Android: não há fontconfig; as fontes ficam em /system/fonts com o nome "Família-Estilo.ttf"
/// ("NotoSerif-BoldItalic.ttf" vira "Noto Serif", negrito, itálico).
#[cfg(target_os = "android")]
fn installed_faces() -> Vec<(String, bool, bool, PathBuf)> {
    let Ok(dir) = std::fs::read_dir("/system/fonts") else { return Vec::new() };
    let mut out = Vec::new();
    for e in dir.flatten() {
        let path = e.path();
        if !matches!(crate::tools::ext_lower(&path).as_str(), "ttf" | "otf") {
            continue;
        }
        let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let (fam, style) = stem.split_once('-').unwrap_or((stem.as_str(), "Regular"));
        // "NotoSansSymbols" → "Noto Sans Symbols"; as subconjuntos ("-Subsetted") e as de emoji ficam de fora
        // i18n: fora
        let skip = stem.contains("Subsetted") || stem.contains("Emoji") || fam.starts_with("Noto") && fam.len() > 16;
        // i18n: dentro
        if fam.is_empty() || skip {
            continue;
        }
        let mut family = String::new();
        for (i, c) in fam.chars().enumerate() {
            if i > 0 && c.is_ascii_uppercase() && !family.ends_with(' ') {
                family.push(' ');
            }
            family.push(c);
        }
        let style = style.to_lowercase();
        let bold = style.contains("bold") || style.contains("black");
        let italic = style.contains("italic");
        let plain = ["regular", "medium", "bold", "italic", "bolditalic"].contains(&style.as_str());
        if plain {
            out.push((family, bold, italic, path));
        }
    }
    out
}

/// Fontes do fontconfig (`fc-list`): (família, negrito, itálico, arquivo).
#[cfg(all(not(windows), not(target_os = "android")))]
fn installed_faces() -> Vec<(String, bool, bool, PathBuf)> {
    let Ok(out) = std::process::Command::new("fc-list").args([":", "file", "family", "style"]).output() else { return Vec::new() };
    // "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf: DejaVu Sans:style=Bold"
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (file, rest) = l.split_once(": ")?;
            let path = PathBuf::from(file);
            if !matches!(crate::tools::ext_lower(&path).as_str(), "ttf" | "otf" | "ttc") {
                return None;
            }
            let (family, style) = rest.split_once(":style=").unwrap_or((rest, "Regular"));
            let family = family.split(',').next()?.trim().to_string();
            let style = style.split(',').next().unwrap_or("").to_lowercase();
            let bold = style.contains("bold") || style.contains("black") || style.contains("heavy");
            let italic = style.contains("italic") || style.contains("oblique");
            // só os pesos comuns: normal e negrito
            let plain = ["regular", "book", "normal", "roman", "medium", "bold", "italic", "bold italic", "oblique", "bold oblique"].contains(&style.as_str());
            (plain && !family.is_empty()).then_some((family, bold, italic, path))
        })
        .collect()
}

/// Todas as fontes instaladas: as do Windows e as do usuário (registro do Windows), agrupadas por família.
pub fn families() -> &'static [Family] {
    static LIST: OnceLock<Vec<Family>> = OnceLock::new();
    LIST.get_or_init(|| {
        let mut faces: Vec<(String, bool, bool, PathBuf)> = installed_faces();
        let mut map: HashMap<String, Family> = HashMap::new();
        // primeiro os não itálicos: o itálico só serve se for o único da família
        faces.sort_by_key(|f| f.2);
        for (family, bold, _, path) in faces {
            let e = map.entry(family.to_lowercase()).or_insert_with(|| Family { name: family.clone(), regular: path.clone(), bold: None });
            if bold {
                if e.bold.is_none() {
                    e.bold = Some(path);
                }
            } else if e.regular == path || e.bold.as_ref() == Some(&e.regular) {
                e.regular = path;
            }
        }
        // família que só tem negrito fica com ele como normal (já é o primeiro caminho que entrou)
        let mut list: Vec<Family> = map.into_values().collect();
        list.sort_by_key(|f| f.name.to_lowercase());
        list
    })
}

impl Family {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn has_bold(&self) -> bool {
        self.bold.as_ref().is_some_and(|b| *b != self.regular)
    }
}

fn family(name: &str) -> Option<&'static Family> {
    let list = families();
    list.iter().find(|f| f.name.eq_ignore_ascii_case(name))
}

fn fonts_for(name: &str, bold: bool) -> Vec<&'static FontVec> {
    let mut list = Vec::new();
    // sem a escolhida (um projeto feito no PC aberto no celular), a padrão; no Android, a Roboto
    // i18n: fora
    let fam = family(name).or_else(|| family(DEFAULT_FONT)).or_else(|| family("Arial")).or_else(|| family("Roboto")).or_else(|| families().first());
    // i18n: dentro
    if let Some(f) = fam {
        let chosen = if bold { f.bold.as_ref().unwrap_or(&f.regular) } else { &f.regular };
        if let Some(font) = load_font(chosen, 0).or_else(|| load_font(&f.regular, 0)) {
            list.push(font);
        }
    }
    list.extend(fallback_fonts().iter().filter_map(|(f, i)| load_font(f, *i)));
    list
}

/// Fontes para as letras que a escolhida não tem (chinês, japonês, coreano, símbolos).
#[cfg(windows)]
fn fallback_fonts() -> Vec<(PathBuf, u32)> {
    FALLBACK_FONTS.iter().map(|(f, i)| (font_dir().join(f), *i)).collect()
}

/// Android: as do sistema para cada escrita (as mesmas da interface).
#[cfg(target_os = "android")]
fn fallback_fonts() -> Vec<(PathBuf, u32)> {
    ["sans-serif", "sans-serif:lang=zh-cn", "sans-serif:lang=ja", "sans-serif:lang=ko", "sans-serif:lang=ar", "symbols"]
        .iter()
        .filter_map(|p| crate::tools::system_font("", p))
        .collect()
}

/// Linux: as que o fontconfig escolhe para cada escrita (Noto, DejaVu…).
#[cfg(all(not(windows), not(target_os = "android")))]
fn fallback_fonts() -> Vec<(PathBuf, u32)> {
    static LIST: OnceLock<Vec<(PathBuf, u32)>> = OnceLock::new();
    LIST.get_or_init(|| {
        let mut list: Vec<(PathBuf, u32)> = Vec::new();
        for pattern in ["sans-serif", "sans-serif:lang=zh-cn", "sans-serif:lang=ja", "sans-serif:lang=ko", "sans-serif:lang=ar", "symbol"] {
            let Ok(out) = std::process::Command::new("fc-match").args(["-f", "%{file}|%{index}", pattern]).output() else { continue };
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let Some((file, index)) = text.split_once('|') else { continue };
            let item = (PathBuf::from(file), index.trim().parse().unwrap_or(0));
            if !file.is_empty() && !list.contains(&item) {
                list.push(item);
            }
        }
        list
    })
    .clone()
}

fn has_rtl(s: &str) -> bool {
    s.chars().any(|c| ('\u{0590}'..='\u{08FF}').contains(&c) || ('\u{FB1D}'..='\u{FEFF}').contains(&c))
}

fn pick_font<'a>(fonts: &[&'a FontVec], c: char) -> &'a FontVec {
    fonts.iter().find(|f| f.glyph_id(c).0 != 0).copied().unwrap_or(fonts[0])
}

fn advance(fonts: &[&'static FontVec], size: f32, s: &str) -> f32 {
    s.chars().map(|c| {
        let f = pick_font(fonts, c);
        f.as_scaled(PxScale::from(size)).h_advance(f.glyph_id(c))
    }).sum()
}

/// Quebra o texto em linhas que cabem em `max_w` (palavra por palavra; palavra maior que a caixa, letra por letra).
fn wrap(text: &str, size: f32, fonts: &[&'static FontVec], max_w: f32) -> Vec<(String, f32)> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split_inclusive(' ') {
            let try_line = format!("{line}{word}");
            if advance(fonts, size, try_line.trim_end()) <= max_w || line.is_empty() {
                line = try_line;
                if advance(fonts, size, line.trim_end()) > max_w {
                    // palavra sozinha maior que a caixa: corta por letra
                    let mut cut = String::new();
                    for c in line.chars() {
                        let t = format!("{cut}{c}");
                        if advance(fonts, size, &t) > max_w && !cut.is_empty() {
                            out.push(cut);
                            cut = c.to_string();
                        } else {
                            cut = t;
                        }
                    }
                    line = cut;
                }
            } else {
                out.push(std::mem::take(&mut line).trim_end().to_string());
                line = word.to_string();
            }
        }
        out.push(line.trim_end().to_string());
    }
    out.into_iter().map(|l| {
        let shown = if has_rtl(&l) { crate::i18n::visual_text(&l) } else { l };
        let w = advance(fonts, size, &shown);
        (shown, w)
    }).collect()
}

fn line_height(fonts: &[&'static FontVec], size: f32, spacing: f32) -> f32 {
    let Some(main) = fonts.first() else { return size };
    let s = main.as_scaled(PxScale::from(size));
    (s.ascent() - s.descent() + s.line_gap()) * spacing.max(0.5)
}

pub fn text_height(text: &str, font: &str, size: f32, bold: bool, width: f32, spacing: f32) -> f32 {
    let fonts = fonts_for(font, bold);
    if fonts.is_empty() {
        return size;
    }
    let lines = wrap(text, size, &fonts, width.max(size));
    line_height(&fonts, size, spacing) * lines.len().max(1) as f32
}

/// Largura natural do texto (a maior linha), para criar a caixa do tamanho certo.
pub fn text_natural_width(text: &str, font: &str, size: f32, bold: bool) -> f32 {
    let fonts = fonts_for(font, bold);
    if fonts.is_empty() {
        return size;
    }
    text.split('\n').map(|l| advance(&fonts, size, l)).fold(0.0, f32::max).ceil() + 2.0
}

/// Trecho de texto com cor própria: letras `from..to`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub from: u32,
    pub to: u32,
    pub color: [u8; 4],
}

/// O texto que aparece (sem os asteriscos do destaque antigo) e a cor de cada letra (`None` = a do texto).
pub fn text_colors(text: &str, accent: Option<[u8; 4]>, spans: &[Span]) -> (String, Vec<Option<[u8; 4]>>) {
    let (plain, hl) = markup(text, accent);
    let n = plain.chars().count();
    let mut colors: Vec<Option<[u8; 4]>> = match (&hl, accent) {
        (Some(h), Some(c)) => h.iter().map(|on| on.then_some(c)).collect(),
        _ => vec![None; n],
    };
    for s in spans {
        for c in colors.iter_mut().take((s.to as usize).min(n)).skip(s.from as usize) {
            *c = Some(s.color);
        }
    }
    (plain, colors)
}

/// Trechos seguidos da mesma cor.
pub fn spans_from(colors: &[Option<[u8; 4]>]) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    for (i, c) in colors.iter().enumerate() {
        let Some(c) = c else { continue };
        match out.last_mut() {
            Some(s) if s.to == i as u32 && s.color == *c => s.to += 1,
            _ => out.push(Span { from: i as u32, to: i as u32 + 1, color: *c }),
        }
    }
    out
}

/// Texto do destaque antigo (*asteriscos* com uma cor só) vira cores por trecho.
pub fn normalize_parts(text: &mut String, accent: &mut Option<[u8; 4]>, spans: &mut Vec<Span>) {
    if accent.is_some() {
        let (plain, colors) = text_colors(text, *accent, spans);
        *text = plain;
        *spans = spans_from(&colors);
        *accent = None;
    }
}

pub fn normalize_colors(c: &mut Content) {
    if let Content::Text { text, accent, spans, .. } = c {
        normalize_parts(text, accent, spans);
    }
}

/// O texto mudou de `old` para `new` (digitado no painel): as cores andam junto com as letras.
pub fn shift_spans(old: &str, new: &str, spans: &mut Vec<Span>) {
    let (a, b): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let mut p = 0;
    while p < a.len() && p < b.len() && a[p] == b[p] {
        p += 1;
    }
    let mut s = 0;
    while s < a.len() - p && s < b.len() - p && a[a.len() - 1 - s] == b[b.len() - 1 - s] {
        s += 1;
    }
    let (old_end, new_end) = (a.len() - s, b.len() - s);
    let map = |i: u32, start: bool| -> u32 {
        let i = i as usize;
        let r = if i <= p {
            i
        } else if i >= old_end {
            i + new_end - old_end
        } else if start {
            p
        } else {
            new_end
        };
        r as u32
    };
    for sp in spans.iter_mut() {
        (sp.from, sp.to) = (map(sp.from, true), map(sp.to, false));
    }
    spans.retain(|s| s.to > s.from);
}

/// Texto com destaque: sem os asteriscos, e quais letras ficam na cor de destaque. Sem `accent`, o texto fica como está.
pub fn markup(text: &str, accent: Option<[u8; 4]>) -> (String, Option<Vec<bool>>) {
    if accent.is_none() || !text.contains('*') {
        return (text.to_string(), None);
    }
    let (mut plain, mut hl, mut on) = (String::new(), Vec::new(), false);
    for c in text.chars() {
        if c == '*' {
            on = !on;
        } else {
            plain.push(c);
            hl.push(on && !c.is_whitespace());
        }
    }
    (plain, Some(hl))
}

/// Onde cada letra do texto fica na caixa: para o cursor e a seleção ao escrever direto na imagem.
#[derive(Clone, Debug, Default)]
pub struct TextLayout {
    /// Topo de cada linha (todas com a mesma altura `line_h`).
    pub tops: Vec<f32>,
    pub line_h: f32,
    /// Para cada letra do texto: (linha, x da esquerda, x da direita). Espaços e quebras que a quebra de linha
    /// engoliu ficam no fim da linha, sem largura.
    pub chars: Vec<(usize, f32, f32)>,
    /// Onde fica o cursor depois da última letra.
    pub end: (usize, f32),
}

impl TextLayout {
    /// Linha e x do cursor antes da letra `i` (ou depois de todas).
    pub fn caret(&self, i: usize) -> (usize, f32) {
        match self.chars.get(i) {
            Some(c) => (c.0, c.1),
            None => self.end,
        }
    }

    /// O lugar do cursor mais perto do ponto (na caixa).
    pub fn hit(&self, p: [f32; 2]) -> usize {
        self.hit_eol(p).0
    }

    /// Como `hit`, e se o cursor fica no fim da linha (`true`) em vez de no começo da seguinte. Numa linha quebrada
    /// pela largura, "depois da última letra" e "antes da primeira da linha de baixo" são o mesmo lugar do texto;
    /// sem isso, clicar ou arrastar até o fim da linha parava antes da última letra.
    pub fn hit_eol(&self, p: [f32; 2]) -> (usize, bool) {
        let line = ((p[1] / self.line_h.max(1.0)).floor().max(0.0) as usize).min(self.tops.len().saturating_sub(1));
        let mut best = (f32::MAX, self.chars.len(), false);
        for i in 0..=self.chars.len() {
            let (l, x) = self.caret(i);
            if l == line && (x - p[0]).abs() < best.0 {
                best = ((x - p[0]).abs(), i, false);
            }
        }
        // o lado direito de cada letra também é lugar de cursor
        for (i, c) in self.chars.iter().enumerate() {
            if c.0 == line && c.2 > c.1 && (c.2 - p[0]).abs() < best.0 {
                let eol = self.chars.get(i + 1).is_some_and(|n| n.0 != line);
                best = ((c.2 - p[0]).abs(), i + 1, eol);
            }
        }
        (best.1, best.2)
    }

    /// Linha e x do cursor; com `eol`, no fim da linha da letra de antes.
    pub fn caret_at(&self, i: usize, eol: bool) -> (usize, f32) {
        match (eol, i.checked_sub(1).and_then(|j| self.chars.get(j))) {
            (true, Some(c)) => (c.0, c.2),
            _ => self.caret(i),
        }
    }
}

/// Posição das letras de `text` (o texto já sem os asteriscos do destaque), como `text_path` as desenha.
pub fn text_layout(text: &str, font: &str, size: f32, bold: bool, width: f32, align: TextAlign, spacing: f32) -> TextLayout {
    let fonts = fonts_for(font, bold);
    let chars: Vec<char> = text.chars().collect();
    let Some(_) = fonts.first() else {
        return TextLayout { tops: vec![0.0], line_h: size, chars: chars.iter().map(|_| (0, 0.0, 0.0)).collect(), end: (0, 0.0) };
    };
    let lh = line_height(&fonts, size, spacing);
    let lines = wrap(text, size, &fonts, width.max(size));
    let start = |lw: f32| match align {
        TextAlign::Left => 0.0,
        TextAlign::Center => (width - lw) / 2.0,
        TextAlign::Right => width - lw,
    };
    // primeiro as letras que aparecem, linha a linha, na ordem do texto
    let mut placed: Vec<Option<(usize, f32, f32)>> = vec![None; chars.len()];
    let mut at = 0usize;
    for (li, (line, lw)) in lines.iter().enumerate() {
        let mut pen = start(*lw);
        let mut prev: Option<(ab_glyph::GlyphId, &FontVec)> = None;
        for c in line.chars() {
            let f = pick_font(&fonts, c);
            let sf = f.as_scaled(PxScale::from(size));
            let id = f.glyph_id(c);
            if let Some((p, pf)) = prev {
                if std::ptr::eq(pf, f) {
                    pen += sf.kern(p, id);
                }
            }
            let adv = sf.h_advance(id);
            while at < chars.len() && chars[at] != c {
                at += 1;
            }
            if at < chars.len() {
                placed[at] = Some((li, pen, pen + adv));
                at += 1;
            }
            pen += adv;
            prev = Some((id, f));
        }
    }
    // depois os que a quebra engoliu: no fim da linha de antes; a quebra de linha passa para a seguinte
    let starts: Vec<f32> = lines.iter().map(|(_, lw)| start(*lw)).collect();
    let mut cur = (0usize, starts.first().copied().unwrap_or(0.0));
    let mut out = Vec::with_capacity(chars.len());
    for (i, c) in chars.iter().enumerate() {
        match placed[i] {
            Some(p) => {
                out.push(p);
                cur = (p.0, p.2);
            }
            None => {
                out.push((cur.0, cur.1, cur.1));
                if *c == '\n' {
                    let next = (cur.0 + 1).min(lines.len().saturating_sub(1));
                    cur = (next, starts.get(next).copied().unwrap_or(0.0));
                }
            }
        }
    }
    TextLayout { tops: (0..lines.len().max(1)).map(|i| i as f32 * lh).collect(), line_h: lh, chars: out, end: cur }
}

/// Contornos das letras na caixa (0..width), alinhados.
/// `colors`: a cor de cada letra (`None` = a do texto); sai um contorno para cada cor.
#[allow(clippy::too_many_arguments)]
fn text_path(text: &str, font: &str, size: f32, bold: bool, width: f32, align: TextAlign, spacing: f32, colors: &[Option<[u8; 4]>]) -> Vec<(Option<[u8; 4]>, tiny_skia::Path)> {
    let fonts = fonts_for(font, bold);
    let Some(main) = fonts.first().copied() else { return Vec::new() };
    let scaled = main.as_scaled(PxScale::from(size));
    let lh = line_height(&fonts, size, spacing);
    let lines = wrap(text, size, &fonts, width.max(size));
    let mut builders: Vec<(Option<[u8; 4]>, tiny_skia::PathBuilder)> = vec![(None, tiny_skia::PathBuilder::new())];
    // as linhas vêm na ordem do texto (sem espaços nas pontas): cada letra é achada andando pelo texto
    let chars: Vec<char> = text.chars().collect();
    let mut at = 0usize;
    for (li, (line, lw)) in lines.iter().enumerate() {
        let rtl = has_rtl(line);
        let mut pen = match align {
            TextAlign::Left => 0.0,
            TextAlign::Center => (width - lw) / 2.0,
            TextAlign::Right => width - lw,
        };
        let base = li as f32 * lh + (lh - (scaled.ascent() - scaled.descent())) / 2.0 + scaled.ascent();
        let mut prev: Option<(ab_glyph::GlyphId, &FontVec)> = None;
        for c in line.chars() {
            let mut color = None;
            if !rtl && colors.iter().any(|c| c.is_some()) {
                while at < chars.len() && chars[at] != c {
                    at += 1;
                }
                color = colors.get(at).copied().flatten();
                at += 1;
            }
            let k = match builders.iter().position(|b| b.0 == color) {
                Some(k) => k,
                None => {
                    builders.push((color, tiny_skia::PathBuilder::new()));
                    builders.len() - 1
                }
            };
            let pb = &mut builders[k].1;
            let f = pick_font(&fonts, c);
            let sf = f.as_scaled(PxScale::from(size));
            let id = f.glyph_id(c);
            if let Some((p, pf)) = prev {
                if std::ptr::eq(pf, f) {
                    pen += sf.kern(p, id);
                }
            }
            if let Some(outline) = f.outline(id) {
                let (hs, vs) = (sf.h_scale_factor(), sf.v_scale_factor());
                let tx = |p: ab_glyph::Point| (pen + p.x * hs, base - p.y * vs);
                let mut last: Option<(f32, f32)> = None;
                for curve in &outline.curves {
                    let (start, end) = match curve {
                        ab_glyph::OutlineCurve::Line(a, b) => (tx(*a), tx(*b)),
                        ab_glyph::OutlineCurve::Quad(a, _, b) => (tx(*a), tx(*b)),
                        ab_glyph::OutlineCurve::Cubic(a, _, _, b) => (tx(*a), tx(*b)),
                    };
                    let joined = last.is_some_and(|l| (l.0 - start.0).abs() < 0.01 && (l.1 - start.1).abs() < 0.01);
                    if !joined {
                        if last.is_some() {
                            pb.close();
                        }
                        pb.move_to(start.0, start.1);
                    }
                    match curve {
                        ab_glyph::OutlineCurve::Line(_, _) => pb.line_to(end.0, end.1),
                        ab_glyph::OutlineCurve::Quad(_, c1, _) => {
                            let c1 = tx(*c1);
                            pb.quad_to(c1.0, c1.1, end.0, end.1)
                        }
                        ab_glyph::OutlineCurve::Cubic(_, c1, c2, _) => {
                            let (c1, c2) = (tx(*c1), tx(*c2));
                            pb.cubic_to(c1.0, c1.1, c2.0, c2.1, end.0, end.1)
                        }
                    }
                    last = Some(end);
                }
                if last.is_some() {
                    pb.close();
                }
            }
            pen += sf.h_advance(id);
            prev = Some((id, f));
        }
    }
    builders.into_iter().filter_map(|(c, b)| b.finish().map(|p| (c, p))).collect()
}

// ------------------------------------------------------------------ desenhar uma camada

fn skia_paint(fill: &Fill, w: f32, h: f32) -> tiny_skia::Paint<'static> {
    let mut p = tiny_skia::Paint { anti_alias: true, ..Default::default() };
    match fill {
        Fill::Solid(c) => p.set_color(skia_color(*c)),
        Fill::Linear { a, b, from, to } => {
            let shader = tiny_skia::LinearGradient::new(
                tiny_skia::Point::from_xy(a[0] * w, a[1] * h),
                tiny_skia::Point::from_xy(b[0] * w, b[1] * h),
                vec![tiny_skia::GradientStop::new(0.0, skia_color(*from)), tiny_skia::GradientStop::new(1.0, skia_color(*to))],
                tiny_skia::SpreadMode::Pad,
                Transform::identity(),
            );
            match shader {
                Some(s) => p.shader = s,
                None => p.set_color(skia_color(*from)),
            }
        }
    }
    p
}

fn shape_path(kind: ShapeKind, w: f32, h: f32, radius: f32, stroke_w: f32) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    match kind {
        ShapeKind::Rect => {
            let r = radius.min(w / 2.0).min(h / 2.0).max(0.0);
            if r < 0.5 {
                return Some(tiny_skia::PathBuilder::from_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, w.max(0.5), h.max(0.5))?));
            }
            let k = 0.5523 * r;
            pb.move_to(r, 0.0);
            pb.line_to(w - r, 0.0);
            pb.cubic_to(w - r + k, 0.0, w, r - k, w, r);
            pb.line_to(w, h - r);
            pb.cubic_to(w, h - r + k, w - r + k, h, w - r, h);
            pb.line_to(r, h);
            pb.cubic_to(r - k, h, 0.0, h - r + k, 0.0, h - r);
            pb.line_to(0.0, r);
            pb.cubic_to(0.0, r - k, r - k, 0.0, r, 0.0);
            pb.close();
        }
        ShapeKind::Ellipse => return tiny_skia::PathBuilder::from_oval(tiny_skia::Rect::from_xywh(0.0, 0.0, w.max(0.5), h.max(0.5))?),
        ShapeKind::Line | ShapeKind::Arrow => {
            let y = h / 2.0;
            let head = (stroke_w * 4.0 + 6.0).min(w * 0.6);
            let end = if kind == ShapeKind::Arrow { w - stroke_w * 0.8 } else { w };
            pb.move_to(0.0, y);
            pb.line_to(end, y);
            if kind == ShapeKind::Arrow {
                pb.move_to(w - head, y - head * 0.58);
                pb.line_to(w, y);
                pb.line_to(w - head, y + head * 0.58);
            }
        }
    }
    pb.finish()
}

fn stroke_style(width: f32) -> tiny_skia::Stroke {
    tiny_skia::Stroke { width: width.max(0.5), line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() }
}

/// Pixels da imagem já com os ajustes e, se a camada aparece bem menor, reduzidos (para não serrilhar).
fn image_source(asset: &Arc<Pixmap>, adj: &Adjust, shown_scale: f32, cache: &mut RenderCache, asset_id: u64) -> Arc<Pixmap> {
    // a prévia não precisa de mais pixels do que mostra (com folga para não perder nitidez)
    let k = (shown_scale * 1.25).clamp(0.02, 1.0);
    let k = (k * 16.0).ceil() / 16.0;
    let key = format!("{asset_id}|{}|{k}", serde_json::to_string(adj).unwrap_or_default());
    if let Some(p) = cache.sources.get(&key) {
        return p.clone();
    }
    // a foto reduzida fica guardada: mexer num ajuste só refaz o ajuste
    let scaled_key = format!("{asset_id}|{k}");
    let scaled = match cache.scaled.get(&scaled_key) {
        Some(img) => img.clone(),
        None => {
            let mut img = rgba_from_pixmap(asset);
            if k < 1.0 {
                img = image::imageops::resize(&img, ((img.width() as f32 * k).round() as u32).max(1), ((img.height() as f32 * k).round() as u32).max(1), image::imageops::FilterType::Triangle);
            }
            let img = Arc::new(img);
            if cache.scaled.len() > 12 {
                cache.scaled.clear();
            }
            cache.scaled.insert(scaled_key, img.clone());
            img
        }
    };
    let src = if adj.is_identity() && k >= 1.0 {
        asset.clone()
    } else {
        let mut img = (*scaled).clone();
        adjust(&mut img, adj);
        Arc::new(pixmap_from_rgba(&img))
    };
    if cache.sources.len() > 24 {
        cache.sources.clear();
    }
    cache.sources.insert(key, src.clone());
    src
}

/// A camada sozinha, só na área que ela ocupa da tela (`cw`×`ch`, escala `s`), já com sombra e contorno.
/// Devolve a área e onde ela fica na tela.
fn render_layer(l: &Layer, assets: &Assets, cw: u32, ch: u32, s: f32, cache: &mut RenderCache) -> Option<(Pixmap, i32, i32)> {
    render_layer_in(l, assets, cw, ch, s, cache, None, false)
}

/// A área da tela (prévia) que a camada ocupa, com os efeitos.
fn layer_area(l: &Layer, s: f32, cw: u32, ch: u32) -> Option<[i32; 4]> {
    let b = l.bounds();
    let m = effect_margin(l);
    let x0 = ((b[0] - m) * s).floor().max(0.0) as i32;
    let y0 = ((b[1] - m) * s).floor().max(0.0) as i32;
    let x1 = ((b[2] + m) * s).ceil().min(cw as f32) as i32;
    let y1 = ((b[3] + m) * s).ceil().min(ch as f32) as i32;
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
}

/// Chave do desenho da camada sem a posição: mover não muda o desenho, só onde ele entra.
fn layer_key(l: &Layer, s: f32, cw: u32, ch: u32) -> String {
    let mut c = l.clone();
    c.cx = 0.0;
    c.cy = 0.0;
    format!("{s}|{cw}x{ch}|{}", serde_json::to_string(&c).unwrap_or_default())
}

/// Como `render_layer`, mas só no pedaço `clip` da tela (x0, y0, x1, y1), para remendar a camada já pronta.
/// Sombra, contorno, brilho e desfoque olham em volta: com eles a camada é refeita inteira.
/// Quanto a camada desenha fora da caixa dela (contorno, sombra, brilho, desfoque, borda das formas).
fn effect_margin(l: &Layer) -> f32 {
    let mut margin = 3.0;
    if let Some(o) = &l.outline {
        margin += o.width;
    }
    if let Some(sh) = &l.shadow {
        margin += sh.blur * 1.5 + sh.dx.abs().max(sh.dy.abs());
    }
    if let Some(g) = &l.glow {
        margin += g.size * 2.0;
    }
    margin += l.blur * 2.5;
    if let Content::Shape { stroke, kind, .. } = &l.content {
        margin += stroke.map(|s| s.1).unwrap_or(if matches!(kind, ShapeKind::Line | ShapeKind::Arrow) { 4.0 } else { 0.0 }) * 2.5;
    }
    margin
}

/// `wide`: desenha também o que passa da tela (até uma tela para cada lado), para poder mover sem redesenhar.
#[allow(clippy::too_many_arguments)]
fn render_layer_in(l: &Layer, assets: &Assets, cw: u32, ch: u32, s: f32, cache: &mut RenderCache, clip: Option<[i32; 4]>, wide: bool) -> Option<(Pixmap, i32, i32)> {
    let b = l.bounds();
    let margin = effect_margin(l);
    let (lo_x, lo_y, hi_x, hi_y) = if wide { (-(cw as f32), -(ch as f32), 2.0 * cw as f32, 2.0 * ch as f32) } else { (0.0, 0.0, cw as f32, ch as f32) };
    let mut x0 = ((b[0] - margin) * s).floor().max(lo_x) as i32;
    let mut y0 = ((b[1] - margin) * s).floor().max(lo_y) as i32;
    let mut x1 = ((b[2] + margin) * s).ceil().min(hi_x) as i32;
    let mut y1 = ((b[3] + margin) * s).ceil().min(hi_y) as i32;
    if let Some(c) = clip {
        (x0, y0, x1, y1) = (x0.max(c[0]), y0.max(c[1]), x1.min(c[2]), y1.min(c[3]));
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (cw, ch) = ((x1 - x0) as u32, (y1 - y0) as u32);
    let mut pm = Pixmap::new(cw, ch)?;
    let t = Transform::from_translate(-x0 as f32, -y0 as f32).pre_scale(s, s).pre_concat(l.transform());
    let h = l.height();
    match &l.content {
        Content::Image { asset } => {
            let a = assets.get(asset)?;
            let shown = s * (l.w / a.width() as f32).max(h / a.height() as f32);
            let src = image_source(a, &l.adjust, shown, cache, *asset);
            let (sx, sy) = (l.w / src.width() as f32, h / src.height() as f32);
            let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
            pm.draw_pixmap(0, 0, src.as_ref().as_ref(), &paint, t.pre_scale(sx, sy), None);
        }
        Content::Text { text, font, size, bold, fill, align, spacing, accent, spans } => {
            let (plain, colors) = text_colors(text, *accent, spans);
            for (c, path) in text_path(&plain, font, *size, *bold, l.w, *align, *spacing, &colors) {
                let paint = match c {
                    Some(c) => skia_paint(&Fill::Solid(c), l.w, h),
                    None => skia_paint(fill, l.w, h),
                };
                pm.fill_path(&path, &paint, tiny_skia::FillRule::Winding, t, None);
            }
        }
        Content::Shape { kind, fill, stroke, radius } => {
            let sw = stroke.map(|s| s.1).unwrap_or(0.0);
            if let Some(path) = shape_path(*kind, l.w, h, *radius, sw.max(1.0)) {
                let line = matches!(kind, ShapeKind::Line | ShapeKind::Arrow);
                if let (Some(f), false) = (fill, line) {
                    pm.fill_path(&path, &skia_paint(f, l.w, h), tiny_skia::FillRule::Winding, t, None);
                }
                if let Some((c, w)) = stroke {
                    let mut p = tiny_skia::Paint { anti_alias: true, ..Default::default() };
                    p.set_color(skia_color(*c));
                    pm.stroke_path(&path, &p, &stroke_style(*w), t, None);
                } else if line {
                    // linha sem borda: usa a cor do preenchimento
                    let c = fill.as_ref().map(Fill::main_color).unwrap_or([0, 0, 0, 255]);
                    let mut p = tiny_skia::Paint { anti_alias: true, ..Default::default() };
                    p.set_color(skia_color(c));
                    pm.stroke_path(&path, &p, &stroke_style(4.0), t, None);
                }
            }
        }
    }
    // máscara de camada: no mesmo espaço do conteúdo
    if let Some(mid) = l.mask {
        if let Some(m) = assets.get(&mid) {
            let mut mp = Pixmap::new(cw, ch)?;
            let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
            mp.draw_pixmap(0, 0, m.as_ref().as_ref(), &paint, t.pre_scale(l.w / m.width() as f32, h / m.height() as f32), None);
            let mask = tiny_skia::Mask::from_pixmap(mp.as_ref(), tiny_skia::MaskType::Alpha);
            pm.apply_mask(&mask);
        }
    }
    if l.blur > 0.0 {
        blur_rgba(&mut pm, (l.blur * s).round() as usize);
    }
    if l.outline.is_none() && l.shadow.is_none() && l.glow.is_none() {
        return Some((pm, x0, y0));
    }
    let alpha: Vec<u8> = pm.pixels().iter().map(|p| p.alpha()).collect();
    let mut out = Pixmap::new(cw.max(1), ch.max(1))?;
    // contorno: distância até a forma, em volta dela
    let mut body = pm;
    if let Some(o) = &l.outline {
        let r = o.width * s;
        if r >= 0.5 {
            let dist = distance_outside(&alpha, cw as usize, ch as usize);
            let mut ring = Pixmap::new(cw, ch)?;
            let c = tiny_skia::ColorU8::from_rgba(o.color[0], o.color[1], o.color[2], o.color[3]);
            for (i, px) in ring.pixels_mut().iter_mut().enumerate() {
                let a = (r + 0.5 - dist[i]).clamp(0.0, 1.0);
                if a > 0.0 {
                    *px = tiny_skia::ColorU8::from_rgba(c.red(), c.green(), c.blue(), (c.alpha() as f32 * a) as u8).premultiply();
                }
            }
            ring.draw_pixmap(0, 0, body.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
            body = ring;
        }
    }
    if let Some(sh) = &l.shadow {
        let src: Vec<u8> = body.pixels().iter().map(|p| p.alpha()).collect();
        let blurred = box_blur(&src, cw as usize, ch as usize, (sh.blur * s / 2.0).round() as usize);
        let mut shadow = Pixmap::new(cw, ch)?;
        let (dx, dy) = ((sh.dx * s).round() as i32, (sh.dy * s).round() as i32);
        let c = sh.color;
        for y in 0..ch as i32 {
            for x in 0..cw as i32 {
                let (sx, sy) = (x - dx, y - dy);
                if sx < 0 || sy < 0 || sx >= cw as i32 || sy >= ch as i32 {
                    continue;
                }
                let a = blurred[(sy as usize) * cw as usize + sx as usize] as f32 / 255.0 * c[3] as f32;
                if a > 0.0 {
                    shadow.pixels_mut()[(y as usize) * cw as usize + x as usize] = tiny_skia::ColorU8::from_rgba(c[0], c[1], c[2], a as u8).premultiply();
                }
            }
        }
        out.draw_pixmap(0, 0, shadow.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
    }
    if let Some(g) = &l.glow {
        // brilho: a forma desfocada em volta dela, reforçada para não sumir
        let src: Vec<u8> = body.pixels().iter().map(|p| p.alpha()).collect();
        let blurred = box_blur(&src, cw as usize, ch as usize, (g.size * s).round().max(1.0) as usize);
        let mut glow = Pixmap::new(cw, ch)?;
        for (i, px) in glow.pixels_mut().iter_mut().enumerate() {
            let a = (blurred[i] as f32 / 255.0 * 1.8).min(1.0) * g.color[3] as f32;
            if a > 0.0 {
                *px = tiny_skia::ColorU8::from_rgba(g.color[0], g.color[1], g.color[2], a as u8).premultiply();
            }
        }
        out.draw_pixmap(0, 0, glow.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
    }
    out.draw_pixmap(0, 0, body.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
    Some((out, x0, y0))
}

/// Desfoque das quatro camadas de cor (pré-multiplicadas).
fn blur_rgba(pm: &mut Pixmap, r: usize) {
    if r == 0 {
        return;
    }
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let data = pm.data_mut();
    for c in 0..4 {
        let ch: Vec<u8> = data.iter().skip(c).step_by(4).copied().collect();
        let b = box_blur(&ch, w, h, r);
        for (i, v) in b.into_iter().enumerate() {
            data[i * 4 + c] = v;
        }
    }
    // pré-multiplicado: a cor nunca passa do alfa
    for px in data.chunks_mut(4) {
        let a = px[3];
        for v in &mut px[..3] {
            *v = (*v).min(a);
        }
    }
}

/// Distância (em pixels, chanfro 3-4) de cada ponto até o pixel opaco mais perto.
fn distance_outside(alpha: &[u8], w: usize, h: usize) -> Vec<f32> {
    const INF: f32 = 1e9;
    let mut d: Vec<f32> = alpha.iter().map(|a| if *a >= 128 { 0.0 } else { INF }).collect();
    let (a, b) = (1.0f32, std::f32::consts::SQRT_2);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mut v = d[i];
            if x > 0 {
                v = v.min(d[i - 1] + a);
            }
            if y > 0 {
                v = v.min(d[i - w] + a);
                if x > 0 {
                    v = v.min(d[i - w - 1] + b);
                }
                if x + 1 < w {
                    v = v.min(d[i - w + 1] + b);
                }
            }
            d[i] = v;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            let mut v = d[i];
            if x + 1 < w {
                v = v.min(d[i + 1] + a);
            }
            if y + 1 < h {
                v = v.min(d[i + w] + a);
                if x + 1 < w {
                    v = v.min(d[i + w + 1] + b);
                }
                if x > 0 {
                    v = v.min(d[i + w - 1] + b);
                }
            }
            d[i] = v;
        }
    }
    // borda suave: pixels meio transparentes contam como meio pixel
    for (i, v) in d.iter_mut().enumerate() {
        if alpha[i] > 0 && alpha[i] < 128 {
            *v = v.min(1.0 - alpha[i] as f32 / 255.0);
        }
    }
    d
}

/// Desfoque de caixa (3 passadas ≈ gaussiano) num canal.
fn box_blur(src: &[u8], w: usize, h: usize, r: usize) -> Vec<u8> {
    if r == 0 {
        return src.to_vec();
    }
    let mut a: Vec<f32> = src.iter().map(|v| *v as f32).collect();
    let mut tmp = vec![0f32; a.len()];
    let r3 = (r / 2).max(1);
    for _ in 0..3 {
        // horizontal
        tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            let line = &a[y * w..y * w + w];
            let mut sum = 0f32;
            for k in 0..=r3.min(w - 1) {
                sum += line[k];
            }
            sum += line[0] * r3 as f32;
            for x in 0..w {
                row[x] = sum / (2 * r3 + 1) as f32;
                let add = line[(x + r3 + 1).min(w - 1)];
                let sub = line[x.saturating_sub(r3)];
                sum += add - sub;
            }
        });
        // vertical
        for x in 0..w {
            let mut sum = 0f32;
            for k in 0..=r3.min(h - 1) {
                sum += tmp[k * w + x];
            }
            sum += tmp[x] * r3 as f32;
            for y in 0..h {
                a[y * w + x] = sum / (2 * r3 + 1) as f32;
                let add = tmp[(y + r3 + 1).min(h - 1) * w + x];
                let sub = tmp[y.saturating_sub(r3) * w + x];
                sum += add - sub;
            }
        }
    }
    a.iter().map(|v| v.round().clamp(0.0, 255.0) as u8).collect()
}

/// Uma camada já desenhada na prévia: onde está (`x`, `y`) e de que posição dela (`cx`, `cy`) é o desenho.
struct CachedLayer {
    key: String,
    pm: Arc<Pixmap>,
    x: i32,
    y: i32,
    cx: f32,
    cy: f32,
}

/// Camadas prontas da última prévia (a camada só é refeita quando muda).
#[derive(Default)]
pub struct RenderCache {
    layers: HashMap<u64, CachedLayer>,
    sources: HashMap<String, Arc<Pixmap>>,
    scaled: HashMap<String, Arc<RgbaImage>>,
    /// Camada → (imagem dela que mudou, área mudada em pixels dessa imagem): a prévia remenda só ali.
    dirty: HashMap<u64, (u64, [u32; 4])>,
}

impl RenderCache {
    pub fn clear(&mut self) {
        self.layers.clear();
        self.sources.clear();
        self.scaled.clear();
        self.dirty.clear();
    }

    /// Solta as cópias que são a própria imagem `asset` (para ela poder ser mexida sem ser copiada).
    pub fn release(&mut self, asset_id: u64, asset: &Arc<Pixmap>) {
        let pre = format!("{asset_id}|");
        self.sources.retain(|k, v| !(k.starts_with(&pre) && Arc::ptr_eq(v, asset)));
    }

    /// As cópias reduzidas de `from` servem para `to` (a cópia de trabalho de uma pincelada começa igual).
    pub fn alias(&mut self, from: u64, to: u64, from_asset: &Arc<Pixmap>) {
        let (pf, pt) = (format!("{from}|"), format!("{to}|"));
        let scaled: Vec<_> = self.scaled.iter().filter_map(|(k, v)| k.strip_prefix(&pf).map(|r| (format!("{pt}{r}"), v.clone()))).collect();
        self.scaled.extend(scaled);
        let sources: Vec<_> = self
            .sources
            .iter()
            .filter(|(_, v)| !Arc::ptr_eq(v, from_asset))
            .filter_map(|(k, v)| k.strip_prefix(&pf).map(|r| (format!("{pt}{r}"), v.clone())))
            .collect();
        self.sources.extend(sources);
    }

    /// `full` (a imagem `asset_id` da camada `layer`) mudou só em `r`: atualiza as cópias reduzidas ali
    /// e refaz a camada na próxima prévia, sem reduzir a foto inteira de novo.
    pub fn patch(&mut self, layer: u64, asset_id: u64, full: &Pixmap, r: [u32; 4]) {
        match self.dirty.get_mut(&layer) {
            Some((a, d)) if *a == asset_id => *d = [d[0].min(r[0]), d[1].min(r[1]), d[2].max(r[2]), d[3].max(r[3])],
            Some(_) => {
                self.layers.remove(&layer);
            }
            None => {
                self.dirty.insert(layer, (asset_id, r));
            }
        }
        let pre = format!("{asset_id}|");
        let mut done: Vec<(String, [u32; 4])> = Vec::new();
        for (key, img) in self.scaled.iter_mut() {
            let Some(k) = key.strip_prefix(&pre) else { continue };
            let area = downscale_region(full, Arc::make_mut(img), r);
            done.push((k.to_string(), area));
        }
        let ident = serde_json::to_string(&Adjust::default()).unwrap_or_default();
        let scaled = &self.scaled;
        self.sources.retain(|key, src| {
            let Some(rest) = key.strip_prefix(&pre) else { return true };
            let Some((adj, k)) = rest.rsplit_once('|') else { return false };
            if adj != ident {
                return false;
            }
            let (Some((_, a)), Some(img)) = (done.iter().find(|(kk, _)| kk == k), scaled.get(&format!("{pre}{k}"))) else { return false };
            let dst = Arc::make_mut(src);
            if dst.width() != img.width() || dst.height() != img.height() {
                return false;
            }
            let w = dst.width();
            let px = dst.pixels_mut();
            for y in a[1]..a[3] {
                for x in a[0]..a[2] {
                    let c = img.get_pixel(x, y).0;
                    px[(y * w + x) as usize] = tiny_skia::ColorU8::from_rgba(c[0], c[1], c[2], c[3]).premultiply();
                }
            }
            true
        });
    }
}

/// Junta tudo na escala `s` (1 = tamanho real).
pub fn render(doc: &Doc, assets: &Assets, s: f32, cache: &mut RenderCache) -> Pixmap {
    let (cw, ch) = (((doc.width as f32 * s).round() as u32).max(1), ((doc.height as f32 * s).round() as u32).max(1));
    let mut canvas = Pixmap::new(cw, ch).expect("tamanho");
    if let Some(bg) = doc.background {
        canvas.fill(skia_color(bg));
    }
    let mut keep = Vec::new();
    // alfa da última camada sem recorte: base das máscaras de recorte acima dela
    let mut base_alpha: Option<Vec<u8>> = None;
    let shown: Vec<&Layer> = doc.layers.iter().filter(|l| doc.shown(l) && l.opacity > 0.0).collect();
    for (li, l) in shown.iter().enumerate() {
        let l = *l;
        let key = layer_key(l, s, cw, ch);
        if let Some((aid, r)) = cache.dirty.remove(&l.id) {
            if !patch_layer(l, assets, cw, ch, s, cache, &key, aid, r) {
                cache.layers.remove(&l.id);
            }
        }
        // o mesmo desenho, talvez em outro lugar: só desloca (se a parte que aparece já estava desenhada)
        let reuse = cache.layers.get(&l.id).filter(|e| e.key == key).and_then(|e| {
            if e.cx == l.cx && e.cy == l.cy {
                return Some((e.pm.clone(), e.x, e.y, e.cx, e.cy));
            }
            let (dx, dy) = (((l.cx - e.cx) * s).round() as i32, ((l.cy - e.cy) * s).round() as i32);
            let (nx, ny) = (e.x + dx, e.y + dy);
            let need = layer_area(l, s, cw, ch)?;
            let inside = need[0] >= nx && need[1] >= ny && need[2] <= nx + e.pm.width() as i32 && need[3] <= ny + e.pm.height() as i32;
            inside.then(|| (e.pm.clone(), nx, ny, e.cx + dx as f32 / s, e.cy + dy as f32 / s))
        });
        let (pm, x, y) = match reuse {
            Some((pm, x, y, cx, cy)) => {
                cache.layers.insert(l.id, CachedLayer { key, pm: pm.clone(), x, y, cx, cy });
                (pm, x, y)
            }
            // texto e formas são desenhados com sobra fora da tela: dá para arrastar sem redesenhar
            None => match render_layer_in(l, assets, cw, ch, s, cache, None, !l.is_image()) {
                Some((pm, x, y)) => {
                    let pm = Arc::new(pm);
                    cache.layers.insert(l.id, CachedLayer { key, pm: pm.clone(), x, y, cx: l.cx, cy: l.cy });
                    (pm, x, y)
                }
                None => continue,
            },
        };
        keep.push(l.id);
        let pm = if l.clip {
            let Some(base) = &base_alpha else { continue };
            let mut clipped = (*pm).clone();
            let (w, h) = (clipped.width() as i32, clipped.height() as i32);
            let mut m = vec![0u8; (w * h) as usize];
            for yy in 0..h {
                for xx in 0..w {
                    let (gx, gy) = (x + xx, y + yy);
                    if gx >= 0 && gy >= 0 && gx < cw as i32 && gy < ch as i32 {
                        m[(yy * w + xx) as usize] = base[(gy as u32 * cw + gx as u32) as usize];
                    }
                }
            }
            if let Some(mask) = tiny_skia::Mask::from_vec(m, tiny_skia::IntSize::from_wh(w as u32, h as u32).expect("tamanho")) {
                clipped.apply_mask(&mask);
            }
            Arc::new(clipped)
        } else if shown.get(li + 1).is_some_and(|n| n.clip) {
            // só quando a camada de cima se recorta nesta
            let mut a = vec![0u8; (cw * ch) as usize];
            let (w, h) = (pm.width() as i32, pm.height() as i32);
            for yy in 0..h {
                for xx in 0..w {
                    let (gx, gy) = (x + xx, y + yy);
                    if gx >= 0 && gy >= 0 && gx < cw as i32 && gy < ch as i32 {
                        a[(gy as u32 * cw + gx as u32) as usize] = pm.pixels()[(yy * w + xx) as usize].alpha();
                    }
                }
            }
            base_alpha = Some(a);
            pm
        } else {
            base_alpha = None;
            pm
        };
        let paint = tiny_skia::PixmapPaint { opacity: l.opacity.clamp(0.0, 1.0), blend_mode: l.blend.skia(), quality: tiny_skia::FilterQuality::Nearest };
        canvas.draw_pixmap(x, y, pm.as_ref().as_ref(), &paint, Transform::identity(), None);
    }
    cache.layers.retain(|id, _| keep.contains(id));
    canvas
}

/// Remenda a camada pronta só onde a imagem `aid` mudou (`r`, em pixels dela). Falso = refazer inteira.
#[allow(clippy::too_many_arguments)]
fn patch_layer(l: &Layer, assets: &Assets, cw: u32, ch: u32, s: f32, cache: &mut RenderCache, key: &str, aid: u64, r: [u32; 4]) -> bool {
    if l.outline.is_some() || l.shadow.is_some() || l.glow.is_some() || l.blur > 0.0 {
        return false;
    }
    let Some(a) = assets.get(&aid) else { return false };
    let Some(e) = cache.layers.remove(&l.id) else { return false };
    if e.key != key || e.cx != l.cx || e.cy != l.cy {
        return false;
    }
    let CachedLayer { key: k, mut pm, x, y, cx, cy } = e;
    // a área da imagem → a área da tela
    let h = l.height();
    let t = Transform::from_scale(s, s).pre_concat(l.transform()).pre_scale(l.w / a.width() as f32, h / a.height() as f32);
    let (mut minx, mut miny, mut maxx, mut maxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (px, py) in [(r[0], r[1]), (r[2], r[1]), (r[0], r[3]), (r[2], r[3])] {
        let mut p = [tiny_skia::Point::from_xy(px as f32, py as f32)];
        t.map_points(&mut p);
        minx = minx.min(p[0].x);
        miny = miny.min(p[0].y);
        maxx = maxx.max(p[0].x);
        maxy = maxy.max(p[0].y);
    }
    let clip = [minx.floor() as i32 - 2, miny.floor() as i32 - 2, maxx.ceil() as i32 + 2, maxy.ceil() as i32 + 2];
    let Some((part, px, py)) = render_layer_in(l, assets, cw, ch, s, cache, Some(clip), false) else {
        // nada visível ali: a camada continua como estava
        cache.layers.insert(l.id, CachedLayer { key: k, pm, x, y, cx, cy });
        return true;
    };
    let dst = Arc::make_mut(&mut pm);
    let (dw, dh) = (dst.width() as i32, dst.height() as i32);
    let (ox, oy) = (px - x, py - y);
    if ox < 0 || oy < 0 || ox + part.width() as i32 > dw || oy + part.height() as i32 > dh {
        return false;
    }
    let pw = part.width() as usize * 4;
    let dwb = dw as usize * 4;
    let (src, out) = (part.data(), dst.data_mut());
    for row in 0..part.height() as usize {
        let d0 = (oy as usize + row) * dwb + ox as usize * 4;
        out[d0..d0 + pw].copy_from_slice(&src[row * pw..row * pw + pw]);
    }
    cache.layers.insert(l.id, CachedLayer { key: k, pm, x, y, cx, cy });
    true
}

/// Miniatura da camada sozinha, enquadrada pela caixa dela, em até `tw`×`th` (para o painel de camadas).
pub fn layer_thumb(l: &Layer, assets: &Assets, tw: f32, th: f32, cache: &mut RenderCache) -> Option<Pixmap> {
    let b = l.bounds();
    let (bw, bh) = ((b[2] - b[0]).max(1.0), (b[3] - b[1]).max(1.0));
    let s = (tw / bw).min(th / bh);
    let (cw, ch) = (((bw * s).round() as u32).max(1), ((bh * s).round() as u32).max(1));
    let mut moved = l.clone();
    moved.cx -= b[0];
    moved.cy -= b[1];
    moved.visible = true;
    let mut pm = Pixmap::new(cw, ch)?;
    if let Some((lp, x, y)) = render_layer(&moved, assets, cw, ch, s, cache) {
        pm.draw_pixmap(x, y, lp.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
    }
    // sem as bordas transparentes: um texto numa caixa larga ocupa a miniatura
    let (w, h) = (pm.width() as usize, pm.height() as usize);
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (i, px) in pm.pixels().iter().enumerate() {
        if px.alpha() > 8 {
            let (x, y) = (i % w, i / w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    if x1 > x0 && y1 > y0 && (x1 - x0 < w || y1 - y0 < h) {
        let rect = tiny_skia::IntRect::from_xywh(x0 as i32, y0 as i32, (x1 - x0) as u32, (y1 - y0) as u32)?;
        return pm.clone_rect(rect);
    }
    Some(pm)
}

/// As camadas `ids` que aparecem, desenhadas juntas como na imagem, numa área que pega todas elas inteiras (até o
/// que passa da tela). Devolve os pixels e onde o canto deles fica na tela. Com `bottom_plain`, a de baixo entra com
/// opacidade cheia e mesclagem normal (a camada juntada fica com as dela).
pub fn render_subset(doc: &Doc, assets: &Assets, ids: &[u64], bottom_plain: bool) -> Option<(Pixmap, f32, f32)> {
    let layers: Vec<&Layer> = doc.layers.iter().filter(|l| ids.contains(&l.id) && doc.shown(l)).collect();
    if layers.is_empty() {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for l in &layers {
        let b = l.bounds();
        let m = effect_margin(l);
        x0 = x0.min(b[0] - m);
        y0 = y0.min(b[1] - m);
        x1 = x1.max(b[2] + m);
        y1 = y1.max(b[3] + m);
    }
    let (x0, y0) = (x0.floor(), y0.floor());
    let (w, h) = (((x1.ceil() - x0).max(1.0)) as u32, ((y1.ceil() - y0).max(1.0)) as u32);
    if w as u64 * h as u64 > 20_000 * 20_000 {
        return None;
    }
    let mut sub = Doc::new(w, h, None);
    for (i, l) in layers.iter().enumerate() {
        let mut c = (*l).clone();
        c.cx -= x0;
        c.cy -= y0;
        c.group = None;
        if i == 0 {
            c.clip = false;
            if bottom_plain {
                c.opacity = 1.0;
                c.blend = Blend::Normal;
            }
        }
        sub.layers.push(c);
    }
    Some((render(&sub, assets, 1.0, &mut RenderCache::default()), x0, y0))
}

/// Junta as camadas `ids` (as que aparecem e não estão travadas) numa camada de imagem, no lugar da mais alta delas.
/// Ela fica com o nome e o recorte da de baixo e com a mesma aparência. Devolve a camada nova.
pub fn merge_layers(doc: &mut Doc, assets: &mut Assets, ids: &[u64]) -> Option<u64> {
    let ids: Vec<u64> = doc.layers.iter().filter(|l| ids.contains(&l.id) && doc.shown(l) && doc.editable(l)).map(|l| l.id).collect();
    if ids.len() < 2 {
        return None;
    }
    let bottom = doc.layer(ids[0])?.clone();
    // a de baixo normal: tudo entra como aparece (opacidade junto); com outra mesclagem, ela continua valendo na
    // camada nova, que fica com a mesclagem e a opacidade dela
    let plain = bottom.blend != Blend::Normal;
    let (pm, x0, y0) = render_subset(doc, assets, &ids, plain)?;
    let (w, h) = (pm.width() as f32, pm.height() as f32);
    let asset = add_asset(assets, pm);
    let top = ids.iter().filter_map(|id| doc.index_of(*id)).max()?;
    let group = doc.layers[top].group;
    let id = doc.new_id();
    let mut l = Layer::new(id, bottom.name.clone(), Content::Image { asset }, x0 + w / 2.0, y0 + h / 2.0, w, h);
    if plain {
        l.opacity = bottom.opacity;
        l.blend = bottom.blend;
    }
    l.clip = bottom.clip;
    l.group = group;
    doc.layers.insert(top + 1, l);
    doc.layers.retain(|x| !ids.contains(&x.id));
    doc.normalize_groups();
    Some(id)
}

/// Seleção do contorno da camada (os pixels dela, sem sombra, contorno nem brilho), no tamanho da tela.
pub fn layer_selection(l: &Layer, assets: &Assets, w: u32, h: u32) -> Selection {
    let mut sel = Selection::empty(w, h);
    let mut c = l.clone();
    c.shadow = None;
    c.outline = None;
    c.glow = None;
    c.visible = true;
    if let Some((pm, x, y)) = render_layer(&c, assets, w, h, 1.0, &mut RenderCache::default()) {
        let pw = pm.width() as i32;
        for (i, px) in pm.pixels().iter().enumerate() {
            let (gx, gy) = (x + i as i32 % pw, y + i as i32 / pw);
            if gx >= 0 && gy >= 0 && (gx as u32) < w && (gy as u32) < h {
                sel.mask[(gy as u32 * w + gx as u32) as usize] = px.alpha();
            }
        }
    }
    sel
}

/// Transparência travada: `new` fica com o alfa de `base` (a cor nova, só onde já havia pixel).
pub fn keep_alpha(base: &Pixmap, new: &mut Pixmap) {
    if base.width() != new.width() || base.height() != new.height() {
        return;
    }
    for (b, n) in base.pixels().iter().zip(new.pixels_mut()) {
        let (ba, na) = (b.alpha(), n.alpha());
        if ba == 0 {
            *n = tiny_skia::PremultipliedColorU8::TRANSPARENT;
        } else if na == 0 {
            *n = *b;
        } else if na != ba {
            let d = n.demultiply();
            *n = tiny_skia::ColorU8::from_rgba(d.red(), d.green(), d.blue(), ba).premultiply();
        }
    }
}

/// A imagem final, em tamanho real.
pub fn flatten(doc: &Doc, assets: &Assets) -> RgbaImage {
    rgba_from_pixmap(&render(doc, assets, 1.0, &mut RenderCache::default()))
}

// ------------------------------------------------------------------ pintar numa camada de imagem

/// Ponto da tela → pixel da imagem da camada.
pub fn to_pixel(l: &Layer, a: &Pixmap, p: [f32; 2]) -> Option<[f32; 2]> {
    let loc = l.to_local(p)?;
    Some([loc[0] * a.width() as f32 / l.w.max(1e-3), loc[1] * a.height() as f32 / l.height().max(1e-3)])
}

/// Quanto 1 pixel da tela vale na imagem da camada.
pub fn pixel_scale(l: &Layer, a: &Pixmap) -> f32 {
    (a.width() as f32 / l.w.max(1e-3) + a.height() as f32 / l.height().max(1e-3)) / 2.0
}

/// Traço de pincel (ou borracha) sobre uma cópia de `base`; pontos já em pixels da imagem.
#[allow(dead_code)] // o traço inteiro de uma vez: os testes comparam a pincelada ao vivo com ele
pub fn brush(base: &Pixmap, points: &[[f32; 2]], color: [u8; 4], width: f32, opacity: f32, erase: bool) -> Pixmap {
    let mut pm = base.clone();
    let mut pb = tiny_skia::PathBuilder::new();
    for (i, p) in points.iter().enumerate() {
        if i == 0 {
            pb.move_to(p[0], p[1]);
        } else {
            pb.line_to(p[0], p[1]);
        }
    }
    if points.len() == 1 {
        pb.line_to(points[0][0] + 0.01, points[0][1]);
    }
    if let Some(path) = pb.finish() {
        // a camada da pincelada é pintada inteira e depois aplicada com a opacidade, sem acumular onde o traço cruza
        let mut stroke = Pixmap::new(pm.width(), pm.height()).expect("tamanho");
        let mut paint = tiny_skia::Paint { anti_alias: true, ..Default::default() };
        paint.set_color(skia_color([color[0], color[1], color[2], 255]));
        stroke.stroke_path(&path, &paint, &stroke_style(width), Transform::identity(), None);
        let blend = if erase { tiny_skia::BlendMode::DestinationOut } else { tiny_skia::BlendMode::SourceOver };
        let pp = tiny_skia::PixmapPaint { opacity: opacity.clamp(0.0, 1.0) * color[3] as f32 / 255.0, blend_mode: blend, quality: tiny_skia::FilterQuality::Nearest };
        pm.draw_pixmap(0, 0, stroke.as_ref(), &pp, Transform::identity(), None);
    }
    pm
}

/// O que a pincelada ao vivo faz onde passa.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LiveMode {
    Paint([u8; 3]),
    Erase,
    /// Mistura com `effect` (desfocar, nitidez, clarear, escurecer).
    Retouch,
}

/// Pincelada em andamento. Cada trecho novo só refaz os pixels em volta dele, e a cobertura guardada
/// não deixa a opacidade acumular onde o traço passa de novo (como o `brush` inteiro).
pub struct LiveStroke {
    pub base: Arc<Pixmap>,
    cov: Vec<u8>,
    last: Option<[f32; 2]>,
    width: f32,
    /// 0..255: opacidade do pincel (vezes o alfa da cor) ou força do retoque.
    amount: u32,
    mode: LiveMode,
    effect: Option<Arc<Pixmap>>,
    sel: Option<Arc<Vec<u8>>>,
    /// 0 (borda bem suave) a 1 (borda firme).
    pub hardness: f32,
    /// Transparência travada: a cor muda, o alfa fica o da imagem.
    pub keep_alpha: bool,
}

impl LiveStroke {
    pub fn new(base: Arc<Pixmap>, mode: LiveMode, width: f32, amount: f32, effect: Option<Arc<Pixmap>>, sel: Option<Arc<Vec<u8>>>) -> LiveStroke {
        let n = (base.width() * base.height()) as usize;
        LiveStroke { base, cov: vec![0; n], last: None, width: width.max(0.5), amount: (amount.clamp(0.0, 1.0) * 255.0).round() as u32, mode, effect, sel, hardness: 1.0, keep_alpha: false }
    }

    /// Leva o traço até `p` (pixels da imagem), mexendo só em `work`. Devolve a área mexida (x0, y0, x1, y1).
    pub fn add(&mut self, work: &mut Pixmap, p: [f32; 2]) -> Option<[u32; 4]> {
        let a = self.last.unwrap_or(p);
        self.last = Some(p);
        let (w, h) = (self.base.width(), self.base.height());
        if work.width() != w || work.height() != h {
            return None;
        }
        let r = self.width / 2.0 + 2.0;
        let x0 = (a[0].min(p[0]) - r).floor().clamp(0.0, w as f32) as u32;
        let y0 = (a[1].min(p[1]) - r).floor().clamp(0.0, h as f32) as u32;
        let x1 = (a[0].max(p[0]) + r).ceil().clamp(0.0, w as f32) as u32;
        let y1 = (a[1].max(p[1]) + r).ceil().clamp(0.0, h as f32) as u32;
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (bw, bh) = (x1 - x0, y1 - y0);
        // cobertura pela distância até o trecho: firme = só a borda suavizada; suave = cai até a borda
        let rad = self.width / 2.0;
        let hard = self.hardness.clamp(0.0, 1.0);
        let inner = rad * hard;
        let (sx, sy) = (p[0] - a[0], p[1] - a[1]);
        let len2 = sx * sx + sy * sy;
        let b = self.base.data();
        let e = self.effect.as_ref().map(|e| e.data()).filter(|e| e.len() == b.len());
        let keep = self.keep_alpha;
        let out = work.data_mut();
        for yy in 0..bh {
            for xx in 0..bw {
                let (qx, qy) = ((x0 + xx) as f32 + 0.5 - a[0], (y0 + yy) as f32 + 0.5 - a[1]);
                let k = if len2 > 0.0 { ((qx * sx + qy * sy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let d = (qx - sx * k).hypot(qy - sy * k);
                let cov = if hard >= 0.999 {
                    (rad + 0.5 - d).clamp(0.0, 1.0)
                } else if d <= inner {
                    1.0
                } else {
                    let t = ((d - inner) / (rad - inner + 0.5)).clamp(0.0, 1.0);
                    1.0 - t * t * (3.0 - 2.0 * t)
                };
                let sa = (cov * 255.0).round() as u8;
                let i = ((y0 + yy) * w + x0 + xx) as usize;
                if sa <= self.cov[i] {
                    continue;
                }
                self.cov[i] = sa;
                let mut t = sa as u32 * self.amount / 255;
                if let Some(s) = &self.sel {
                    t = t * s.get(i).copied().unwrap_or(0) as u32 / 255;
                }
                let bp = &b[i * 4..i * 4 + 4];
                let px = &mut out[i * 4..i * 4 + 4];
                match self.mode {
                    LiveMode::Paint(c) if keep => {
                        let ba = bp[3] as u32;
                        for k in 0..3 {
                            px[k] = ((c[k] as u32 * t * ba / 255 + bp[k] as u32 * (255 - t) + 127) / 255) as u8;
                        }
                        px[3] = bp[3];
                    }
                    LiveMode::Paint(c) => {
                        for k in 0..3 {
                            px[k] = ((c[k] as u32 * t + bp[k] as u32 * (255 - t) + 127) / 255) as u8;
                        }
                        px[3] = ((255 * t + bp[3] as u32 * (255 - t) + 127) / 255) as u8;
                    }
                    LiveMode::Erase => {
                        for k in 0..4 {
                            px[k] = ((bp[k] as u32 * (255 - t) + 127) / 255) as u8;
                        }
                    }
                    LiveMode::Retouch => {
                        let ep = e.map(|e| &e[i * 4..i * 4 + 4]).unwrap_or(bp);
                        for k in 0..4 {
                            px[k] = ((bp[k] as u32 * (255 - t) + ep[k] as u32 * t + 127) / 255) as u8;
                        }
                        if keep {
                            px[3] = bp[3];
                            for k in 0..3 {
                                px[k] = px[k].min(px[3]);
                            }
                        }
                    }
                }
            }
        }
        Some([x0, y0, x1, y1])
    }
}

/// Refaz, numa cópia reduzida (`small`, sem pré-multiplicar), só a parte que corresponde a `r` de `full`.
/// Devolve a área mexida na cópia.
fn downscale_region(full: &Pixmap, small: &mut RgbaImage, r: [u32; 4]) -> [u32; 4] {
    let (fw, fh) = (full.width(), full.height());
    let (sw, sh) = (small.width(), small.height());
    let (kx, ky) = (sw as f32 / fw as f32, sh as f32 / fh as f32);
    let dx0 = (r[0] as f32 * kx).floor() as u32;
    let dy0 = (r[1] as f32 * ky).floor() as u32;
    let dx1 = ((r[2] as f32 * kx).ceil() as u32).min(sw);
    let dy1 = ((r[3] as f32 * ky).ceil() as u32).min(sh);
    let data = full.data();
    for dy in dy0..dy1 {
        let sy0 = ((dy as f32 / ky).floor() as u32).min(fh - 1);
        let sy1 = (((dy + 1) as f32 / ky).ceil() as u32).clamp(sy0 + 1, fh);
        for dx in dx0..dx1 {
            let sx0 = ((dx as f32 / kx).floor() as u32).min(fw - 1);
            let sx1 = (((dx + 1) as f32 / kx).ceil() as u32).clamp(sx0 + 1, fw);
            let mut acc = [0u32; 4];
            for sy in sy0..sy1 {
                let row = (sy * fw) as usize;
                for sx in sx0..sx1 {
                    let i = (row + sx as usize) * 4;
                    for k in 0..4 {
                        acc[k] += data[i + k] as u32;
                    }
                }
            }
            let n = ((sy1 - sy0) * (sx1 - sx0)).max(1);
            let a = acc[3] / n;
            let px = if a == 0 {
                [0, 0, 0, 0]
            } else {
                let un = |v: u32| ((v / n) * 255 / a).min(255) as u8;
                [un(acc[0]), un(acc[1]), un(acc[2]), a as u8]
            };
            small.put_pixel(dx, dy, image::Rgba(px));
        }
    }
    [dx0, dy0, dx1, dy1]
}

/// Balde: pinta a área parecida (tolerância 0..1) em volta do ponto.
pub fn flood_fill(base: &Pixmap, at: [f32; 2], color: [u8; 4], tolerance: f32) -> Pixmap {
    let mut pm = base.clone();
    let (w, h) = (pm.width() as i64, pm.height() as i64);
    let (sx, sy) = (at[0].floor() as i64, at[1].floor() as i64);
    if sx < 0 || sy < 0 || sx >= w || sy >= h {
        return pm;
    }
    let px: Vec<[u8; 4]> = pm.pixels().iter().map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }).collect();
    let seed = px[(sy * w + sx) as usize];
    let tol = (tolerance.clamp(0.0, 1.0) * 255.0 * 2.0) as i32;
    let near = |c: [u8; 4]| {
        // transparentes são todos iguais
        if c[3] < 8 && seed[3] < 8 {
            return true;
        }
        let d: i32 = (0..4).map(|i| (c[i] as i32 - seed[i] as i32).abs()).max().unwrap_or(0);
        d <= tol / 2
    };
    let mut seen = vec![false; px.len()];
    let mut stack = vec![(sx, sy)];
    let fill = tiny_skia::ColorU8::from_rgba(color[0], color[1], color[2], color[3]).premultiply();
    let pixels = pm.pixels_mut();
    while let Some((x, y)) = stack.pop() {
        let i = (y * w + x) as usize;
        if seen[i] || !near(px[i]) {
            continue;
        }
        seen[i] = true;
        pixels[i] = fill;
        if x > 0 {
            stack.push((x - 1, y));
        }
        if x + 1 < w {
            stack.push((x + 1, y));
        }
        if y > 0 {
            stack.push((x, y - 1));
        }
        if y + 1 < h {
            stack.push((x, y + 1));
        }
    }
    pm
}

/// Degradê de `a` até `b` (pixels da imagem) cobrindo a camada inteira.
pub fn gradient_fill(base: &Pixmap, a: [f32; 2], b: [f32; 2], from: [u8; 4], to: [u8; 4]) -> Pixmap {
    let mut pm = base.clone();
    let mut paint = tiny_skia::Paint { anti_alias: false, ..Default::default() };
    if let Some(s) = tiny_skia::LinearGradient::new(
        tiny_skia::Point::from_xy(a[0], a[1]),
        tiny_skia::Point::from_xy(b[0], b[1]),
        vec![tiny_skia::GradientStop::new(0.0, skia_color(from)), tiny_skia::GradientStop::new(1.0, skia_color(to))],
        tiny_skia::SpreadMode::Pad,
        Transform::identity(),
    ) {
        paint.shader = s;
    } else {
        paint.set_color(skia_color(from));
    }
    pm.fill(tiny_skia::Color::TRANSPARENT);
    if let Some(r) = tiny_skia::Rect::from_xywh(0.0, 0.0, pm.width() as f32, pm.height() as f32) {
        pm.fill_rect(r, &paint, Transform::identity(), None);
    }
    pm
}

// ------------------------------------------------------------------ projeto e exportar

/// PNG com compressão rápida: o projeto é salvo muitas vezes (e na cópia de segurança); a compressão máxima
/// levava a maior parte do tempo de salvar.
fn png_fast(img: &RgbaImage) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let mut buf = Vec::new();
    PngEncoder::new_with_quality(&mut buf, CompressionType::Fast, FilterType::Sub)
        .write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Corta a sobra transparente em volta da imagem de uma camada; ela continua no mesmo lugar da tela.
/// Falso = não havia nada para cortar (ou não é camada de imagem).
pub fn trim_layer(l: &mut Layer, assets: &mut Assets) -> bool {
    let Content::Image { asset } = l.content else { return false };
    let Some(a) = assets.get(&asset).cloned() else { return false };
    let (aw, ah) = (a.width(), a.height());
    let (mut x0, mut y0, mut x1, mut y1) = (aw, ah, 0u32, 0u32);
    for (i, p) in a.pixels().iter().enumerate() {
        if p.alpha() > 0 {
            let (x, y) = (i as u32 % aw, i as u32 / aw);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
    }
    if x1 <= x0 || y1 <= y0 || (x0 == 0 && y0 == 0 && x1 == aw && y1 == ah) {
        return false;
    }
    let Some(cropped) = tiny_skia::IntRect::from_xywh(x0 as i32, y0 as i32, x1 - x0, y1 - y0).and_then(|r| a.clone_rect(r)) else { return false };
    let (sx, sy) = (l.w / aw as f32, l.height() / ah as f32);
    // o centro do pedaço que fica, na tela (antes de mudar o tamanho da camada)
    let mut c = [tiny_skia::Point::from_xy((x0 + x1) as f32 / 2.0 * sx, (y0 + y1) as f32 / 2.0 * sy)];
    l.transform().map_points(&mut c);
    // a máscara perde o mesmo pedaço, na proporção dela
    if let Some(m) = l.mask.and_then(|id| assets.get(&id).cloned()) {
        let (kx, ky) = (m.width() as f32 / aw as f32, m.height() as f32 / ah as f32);
        let r = tiny_skia::IntRect::from_xywh((x0 as f32 * kx) as i32, (y0 as f32 * ky) as i32, (((x1 - x0) as f32 * kx).round() as u32).max(1), (((y1 - y0) as f32 * ky).round() as u32).max(1));
        if let Some(part) = r.and_then(|r| m.clone_rect(r)) {
            l.mask = Some(add_asset(assets, part));
        }
    }
    l.content = Content::Image { asset: add_asset(assets, cropped) };
    l.w = (x1 - x0) as f32 * sx;
    l.h = (y1 - y0) as f32 * sy;
    l.cx = c[0].x;
    l.cy = c[0].y;
    true
}

/// O tamanho de letra que faz a linha mais comprida do texto (as quebras dele ficam) ocupar a largura `width`; com
/// `max_h`, também cabendo nessa altura.
pub fn fit_text_size(text: &str, font: &str, bold: bool, width: f32, spacing: f32, max_h: Option<f32>) -> f32 {
    let base = 100.0;
    let widest = text.split('\n').map(|l| text_natural_width(l.trim_end(), font, base, bold) - 2.0).fold(1.0f32, f32::max);
    let mut size = base * (width - 4.0).max(1.0) / widest;
    if let Some(h) = max_h {
        let th = text_height(text, font, size, bold, width, spacing);
        if th > h {
            size *= h / th;
        }
    }
    size.clamp(4.0, 2000.0)
}

/// Projeto: cabeçalho, o documento em JSON e cada imagem em PNG.
pub fn save_project(doc: &Doc, assets: &Assets, path: &Path) -> Result<(), String> {
    let json = serde_json::to_vec(doc).map_err(|e| e.to_string())?;
    let mut out = PROJECT_MAGIC.to_vec();
    out.extend((json.len() as u64).to_le_bytes());
    out.extend(&json);
    let mut used = doc.assets_used();
    used.sort();
    used.dedup();
    for id in used {
        let a = assets.get(&id).ok_or("imagem de camada não encontrada.")?;
        let png = png_fast(&rgba_from_pixmap(a))?;
        out.extend(id.to_le_bytes());
        out.extend((png.len() as u64).to_le_bytes());
        out.extend(png);
    }
    // num arquivo à parte e só no fim por cima: uma falha no meio não estraga o projeto salvo antes
    let tmp = path.with_extension("conver.tmp");
    std::fs::write(&tmp, out).and_then(|_| std::fs::rename(&tmp, path)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("não foi possível gravar o projeto: {}", e)
    })
}

pub fn load_project(path: &Path, assets: &mut Assets) -> Result<Doc, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let bad = || "este arquivo não é um projeto do Conver.".to_string();
    let rest = data.strip_prefix(PROJECT_MAGIC).ok_or_else(bad)?;
    let take = |b: &[u8], at: usize| -> Option<u64> { b.get(at..at + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap())) };
    let n = take(rest, 0).ok_or_else(bad)? as usize;
    let json = rest.get(8..8 + n).ok_or_else(bad)?;
    let mut doc: Doc = serde_json::from_slice(json).map_err(|_| bad())?;
    let mut at = 8 + n;
    let mut remap = HashMap::new();
    while at < rest.len() {
        let id = take(rest, at).ok_or_else(bad)?;
        let len = take(rest, at + 8).ok_or_else(bad)? as usize;
        let png = rest.get(at + 16..at + 16 + len).ok_or_else(bad)?;
        let img = image::load_from_memory(png).map_err(|_| bad())?.to_rgba8();
        remap.insert(id, add_asset(assets, pixmap_from_rgba(&img)));
        at += 16 + len;
    }
    for l in &mut doc.layers {
        if let Content::Image { asset } = &mut l.content {
            *asset = *remap.get(asset).ok_or_else(bad)?;
        }
        if let Some(m) = &mut l.mask {
            *m = *remap.get(m).ok_or_else(bad)?;
        }
    }
    Ok(doc)
}

/// Exporta no formato da extensão. JPG não tem transparência: fica sobre branco.
#[allow(dead_code)] // os testes exportam sem limite
pub fn export(doc: &Doc, assets: &Assets, out: &Path, quality: u8) -> Result<(), String> {
    let mut img = flatten(doc, assets);
    let fmt = crate::imaging::Fmt::from_path(out);
    if matches!(crate::tools::ext_lower(out).as_str(), "jpg" | "jpeg") {
        for p in img.pixels_mut() {
            let a = p.0[3] as f32 / 255.0;
            for c in 0..3 {
                p.0[c] = (p.0[c] as f32 * a + 255.0 * (1.0 - a)).round() as u8;
            }
            p.0[3] = 255;
        }
    }
    let bytes = crate::imaging::encode(&image::DynamicImage::ImageRgba8(img), fmt, Some(quality))?;
    std::fs::write(out, bytes).map_err(|e| format!("não foi possível gravar: {}", e))
}

/// Nome livre ao lado de `src`: `<nome>_editada.<ext>`, `<nome>_editada (2).<ext>`…
/// Exporta cabendo em `max` bytes, se houver: JPG e WEBP baixam a qualidade (até 40) e, se não bastar, a imagem
/// diminui; PNG só diminui. Devolve o que precisou mudar, para avisar.
pub fn export_limited(doc: &Doc, assets: &Assets, out: &Path, max: Option<u64>) -> Result<Option<String>, String> {
    let mut img = flatten(doc, assets);
    if matches!(crate::tools::ext_lower(out).as_str(), "jpg" | "jpeg") {
        let bg = doc.background.unwrap_or([255, 255, 255, 255]);
        for p in img.pixels_mut() {
            let a = p.0[3] as f32 / 255.0;
            for c in 0..3 {
                p.0[c] = (p.0[c] as f32 * a + bg[c] as f32 * (1.0 - a)).round() as u8;
            }
            p.0[3] = 255;
        }
    }
    let fmt = crate::imaging::Fmt::from_path(out);
    let (bytes, note) = encode_limited(img, fmt, max)?;
    std::fs::write(out, bytes).map_err(|e| format!("não foi possível gravar: {}", e))?;
    Ok(note)
}

/// Codifica em até `max` bytes (veja `export_limited`).
pub fn encode_limited(img: RgbaImage, fmt: crate::imaging::Fmt, max: Option<u64>) -> Result<(Vec<u8>, Option<String>), String> {
    use crate::imaging::Fmt;
    let enc = |img: &RgbaImage, q: u8| crate::imaging::encode(&image::DynamicImage::ImageRgba8(img.clone()), fmt, Some(q));
    let first = enc(&img, 92)?;
    let Some(max) = max else { return Ok((first, None)) };
    if first.len() as u64 <= max {
        return Ok((first, None));
    }
    let lossy = matches!(fmt, Fmt::Jpg | Fmt::Webp);
    if lossy {
        // a maior qualidade que cabe
        let (mut lo, mut hi, mut best) = (40u8, 91u8, None);
        while lo <= hi {
            let q = (lo + hi) / 2;
            let b = enc(&img, q)?;
            if b.len() as u64 <= max {
                best = Some((b, q));
                lo = q + 1;
            } else {
                hi = q - 1;
            }
        }
        if let Some((b, q)) = best {
            return Ok((b, Some(format!("qualidade {q}"))));
        }
    }
    // ainda grande: diminui a imagem aos poucos
    let q = if lossy { 80 } else { 92 };
    let mut cur = img;
    for _ in 0..12 {
        let k = 0.85f32;
        let (w, h) = (((cur.width() as f32 * k) as u32).max(1), ((cur.height() as f32 * k) as u32).max(1));
        cur = image::imageops::resize(&cur, w, h, image::imageops::FilterType::Lanczos3);
        let b = enc(&cur, q)?;
        if b.len() as u64 <= max || w < 64 {
            return Ok((b, Some(format!("diminuída para {w} × {h}"))));
        }
    }
    Err("não deu para caber no tamanho pedido.".into())
}

/// Estilo de texto salvo (fonte, cores, contorno, sombra, brilho), para repetir o mesmo visual com um clique.
/// Contorno, sombra e brilho são guardados para o tamanho `size` e crescem junto com a letra.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    pub name: String,
    pub font: String,
    pub bold: bool,
    pub fill: Fill,
    #[serde(default)]
    pub accent: Option<[u8; 4]>,
    pub spacing: f32,
    pub size: f32,
    pub outline: Option<Outline>,
    pub shadow: Option<Shadow>,
    #[serde(default)]
    pub glow: Option<Glow>,
}

impl TextStyle {
    pub fn from_layer(name: &str, l: &Layer) -> Option<TextStyle> {
        let Content::Text { font, bold, fill, accent, spacing, size, .. } = &l.content else { return None };
        Some(TextStyle {
            name: name.to_string(),
            font: font.clone(),
            bold: *bold,
            fill: fill.clone(),
            accent: *accent,
            spacing: *spacing,
            size: *size,
            outline: l.outline.clone(),
            shadow: l.shadow.clone(),
            glow: l.glow.clone(),
        })
    }

    /// Aplica numa camada de texto, mantendo o tamanho da letra dela.
    pub fn apply(&self, l: &mut Layer) {
        let Content::Text { font, bold, fill, accent, spacing, size, .. } = &mut l.content else { return };
        let k = *size / self.size.max(1.0);
        *font = self.font.clone();
        *bold = self.bold;
        *fill = self.fill.clone();
        *spacing = self.spacing;
        // a cor de destaque só muda se o estilo tiver uma (o texto pode já ter palavras marcadas)
        if self.accent.is_some() {
            *accent = self.accent;
        }
        l.outline = self.outline.clone().map(|mut o| {
            o.width *= k;
            o
        });
        l.shadow = self.shadow.clone().map(|mut s| {
            s.dx *= k;
            s.dy *= k;
            s.blur *= k;
            s
        });
        l.glow = self.glow.clone().map(|mut g| {
            g.size *= k;
            g
        });
    }
}

pub fn output_path(src: &Path, suffix: &str, ext: &str) -> PathBuf {
    let dir = src.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = src.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "imagem".into());
    let stem = stem.trim_end_matches(suffix).to_string();
    let mut p = dir.join(format!("{stem}{suffix}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem}{suffix} ({n}).{ext}"));
        n += 1;
    }
    p
}

// ------------------------------------------------------------------ seleção

/// Seleção: quanto cada pixel da tela está escolhido (0 a 255).
#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub w: u32,
    pub h: u32,
    pub mask: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelOp {
    Replace,
    Add,
    Subtract,
}

impl Selection {
    pub fn empty(w: u32, h: u32) -> Self {
        Selection { w, h, mask: vec![0; (w * h) as usize] }
    }

    pub fn all(w: u32, h: u32) -> Self {
        Selection { w, h, mask: vec![255; (w * h) as usize] }
    }

    pub fn is_empty(&self) -> bool {
        self.mask.iter().all(|v| *v == 0)
    }

    pub fn invert(&mut self) {
        for v in &mut self.mask {
            *v = 255 - *v;
        }
    }

    /// Junta outra seleção do mesmo tamanho.
    pub fn combine(&mut self, other: &Selection, op: SelOp) {
        for (a, b) in self.mask.iter_mut().zip(&other.mask) {
            *a = match op {
                SelOp::Replace => *b,
                SelOp::Add => (*a).max(*b),
                SelOp::Subtract => a.saturating_sub(*b),
            };
        }
    }

    /// Seleção de um caminho (retângulo, elipse ou laço), em pixels da tela.
    pub fn from_path(w: u32, h: u32, path: &tiny_skia::Path) -> Self {
        let mut pm = Pixmap::new(w.max(1), h.max(1)).expect("tamanho");
        let mut paint = tiny_skia::Paint { anti_alias: true, ..Default::default() };
        paint.set_color(tiny_skia::Color::WHITE);
        pm.fill_path(path, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
        Selection { w, h, mask: pm.pixels().iter().map(|p| p.alpha()).collect() }
    }

    pub fn rect(w: u32, h: u32, r: [f32; 4]) -> Self {
        let rect = tiny_skia::Rect::from_ltrb(r[0].min(r[2]), r[1].min(r[3]), r[0].max(r[2]).max(r[0].min(r[2]) + 0.5), r[1].max(r[3]).max(r[1].min(r[3]) + 0.5));
        match rect {
            Some(rc) => Self::from_path(w, h, &tiny_skia::PathBuilder::from_rect(rc)),
            None => Self::empty(w, h),
        }
    }

    pub fn ellipse(w: u32, h: u32, r: [f32; 4]) -> Self {
        let rect = tiny_skia::Rect::from_ltrb(r[0].min(r[2]), r[1].min(r[3]), r[0].max(r[2]).max(r[0].min(r[2]) + 0.5), r[1].max(r[3]).max(r[1].min(r[3]) + 0.5));
        match rect.and_then(tiny_skia::PathBuilder::from_oval) {
            Some(p) => Self::from_path(w, h, &p),
            None => Self::empty(w, h),
        }
    }

    pub fn lasso(w: u32, h: u32, pts: &[[f32; 2]]) -> Self {
        let mut pb = tiny_skia::PathBuilder::new();
        for (i, p) in pts.iter().enumerate() {
            if i == 0 {
                pb.move_to(p[0], p[1]);
            } else {
                pb.line_to(p[0], p[1]);
            }
        }
        pb.close();
        match pb.finish() {
            Some(p) if pts.len() >= 3 => Self::from_path(w, h, &p),
            _ => Self::empty(w, h),
        }
    }

    /// Caixa do que está escolhido (x0, y0, x1, y1), se houver.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn bounds(&self) -> Option<[u32; 4]> {
        let (mut x0, mut y0, mut x1, mut y1) = (self.w, self.h, 0, 0);
        for (i, v) in self.mask.iter().enumerate() {
            if *v > 0 {
                let (x, y) = (i as u32 % self.w, i as u32 / self.w);
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
        (x1 > x0).then_some([x0, y0, x1, y1])
    }

    /// Suaviza a borda (desfoque de `r` pixels).
    pub fn feather(&mut self, r: f32) {
        if r >= 0.5 {
            self.mask = box_blur(&self.mask, self.w as usize, self.h as usize, (r * 2.0).round() as usize);
        }
    }

    /// Aumenta (`r` > 0) ou diminui (`r` < 0) a seleção em `r` pixels, em volta, com a borda arredondada.
    pub fn grow(&mut self, r: f32) {
        if r.abs() < 0.5 {
            return;
        }
        let (w, h) = (self.w as usize, self.h as usize);
        if r > 0.0 {
            let d = distance_outside(&self.mask, w, h);
            for (v, dist) in self.mask.iter_mut().zip(d) {
                *v = (*v).max(((r + 0.5 - dist).clamp(0.0, 1.0) * 255.0) as u8);
            }
        } else {
            let inv: Vec<u8> = self.mask.iter().map(|v| 255 - v).collect();
            let d = distance_outside(&inv, w, h);
            for (v, dist) in self.mask.iter_mut().zip(d) {
                *v = (*v).min(((dist - (-r) + 0.5).clamp(0.0, 1.0) * 255.0) as u8);
            }
        }
    }

    fn at(&self, x: f32, y: f32) -> u8 {
        if x < 0.0 || y < 0.0 || x >= self.w as f32 || y >= self.h as f32 {
            return 0;
        }
        self.mask[y as usize * self.w as usize + x as usize]
    }

    /// Contorno da seleção como linhas retas (x0, y0, x1, y1, em pixels da imagem), olhando a seleção na escala `s`:
    /// as bordas entre pixel escolhido e não escolhido, com os trechos seguidos juntados numa linha só. Desenhado na
    /// tela, fica com 1 pixel em qualquer zoom (uma imagem do contorno perdia linhas ao diminuir).
    pub fn outline(&self, s: f32) -> Vec<[f32; 4]> {
        let (w, h) = (((self.w as f32 * s).round() as i64).max(1), ((self.h as f32 * s).round() as i64).max(1));
        let inside: Vec<bool> = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| self.at((x as f32 + 0.5) / s, (y as f32 + 0.5) / s) > 127).collect();
        let at = |x: i64, y: i64| x >= 0 && y >= 0 && x < w && y < h && inside[(y * w + x) as usize];
        let mut out = Vec::new();
        // de lado: entre a linha y-1 e a y
        for y in 0..=h {
            let mut run: Option<i64> = None;
            for x in 0..=w {
                let edge = x < w && at(x, y - 1) != at(x, y);
                match (edge, run) {
                    (true, None) => run = Some(x),
                    (false, Some(x0)) => {
                        out.push([x0 as f32 / s, y as f32 / s, x as f32 / s, y as f32 / s]);
                        run = None;
                    }
                    _ => {}
                }
            }
        }
        // de pé: entre a coluna x-1 e a x
        for x in 0..=w {
            let mut run: Option<i64> = None;
            for y in 0..=h {
                let edge = y < h && at(x - 1, y) != at(x, y);
                match (edge, run) {
                    (true, None) => run = Some(y),
                    (false, Some(y0)) => {
                        out.push([x as f32 / s, y0 as f32 / s, x as f32 / s, y as f32 / s]);
                        run = None;
                    }
                    _ => {}
                }
            }
        }
        out
    }
}

/// Varinha mágica: a área de cor parecida em volta do ponto, na imagem `img` (do tamanho da tela).
pub fn magic_wand(img: &Pixmap, at: [f32; 2], tolerance: f32, contiguous: bool) -> Selection {
    let (w, h) = (img.width(), img.height());
    let mut sel = Selection::empty(w, h);
    let (sx, sy) = (at[0].floor() as i64, at[1].floor() as i64);
    if sx < 0 || sy < 0 || sx >= w as i64 || sy >= h as i64 {
        return sel;
    }
    let px: Vec<[u8; 4]> = img.pixels().iter().map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }).collect();
    let seed = px[(sy * w as i64 + sx) as usize];
    let tol = (tolerance.clamp(0.0, 1.0) * 255.0) as i32;
    let near = |c: [u8; 4]| {
        if c[3] < 8 && seed[3] < 8 {
            return true;
        }
        (0..4).map(|i| (c[i] as i32 - seed[i] as i32).abs()).max().unwrap_or(0) <= tol
    };
    if !contiguous {
        for (i, c) in px.iter().enumerate() {
            if near(*c) {
                sel.mask[i] = 255;
            }
        }
        return sel;
    }
    let mut stack = vec![(sx, sy)];
    while let Some((x, y)) = stack.pop() {
        let i = (y * w as i64 + x) as usize;
        if sel.mask[i] != 0 || !near(px[i]) {
            continue;
        }
        sel.mask[i] = 255;
        if x > 0 {
            stack.push((x - 1, y));
        }
        if x + 1 < w as i64 {
            stack.push((x + 1, y));
        }
        if y > 0 {
            stack.push((x, y - 1));
        }
        if y + 1 < h as i64 {
            stack.push((x, y + 1));
        }
    }
    sel
}

/// Quanto cada pixel da imagem da camada (`aw`×`ah`) está dentro da seleção.
pub fn selection_in_layer(sel: &Selection, l: &Layer, aw: u32, ah: u32) -> Vec<u8> {
    let h = l.height();
    let t = l.transform().pre_scale(l.w / aw as f32, h / ah as f32);
    let mut out = vec![0u8; (aw * ah) as usize];
    out.par_chunks_mut(aw as usize).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            let mut p = [tiny_skia::Point::from_xy(x as f32 + 0.5, y as f32 + 0.5)];
            t.map_points(&mut p);
            *v = sel.at(p[0].x, p[0].y);
        }
    });
    out
}

/// Seleção da tela a partir de uma máscara no espaço da imagem da camada (`mw`×`mh`, 0 a 255).
pub fn selection_from_layer(l: &Layer, mask: &[u8], mw: u32, mh: u32, w: u32, h: u32) -> Selection {
    let mut sel = Selection::empty(w, h);
    let lh = l.height();
    let Some(inv) = l.transform().invert() else { return sel };
    let (kx, ky) = (mw as f32 / l.w.max(1e-3), mh as f32 / lh.max(1e-3));
    sel.mask.par_chunks_mut(w as usize).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            let mut p = [tiny_skia::Point::from_xy(x as f32 + 0.5, y as f32 + 0.5)];
            inv.map_points(&mut p);
            let (px, py) = (p[0].x * kx, p[0].y * ky);
            if px >= 0.0 && py >= 0.0 && px < mw as f32 && py < mh as f32 {
                *v = mask[py as usize * mw as usize + px as usize];
            }
        }
    });
    sel
}

/// Mistura `edited` sobre `base` só onde `weights` deixa (0 = fica a base, 255 = fica a editada).
pub fn blend_masked(base: &Pixmap, edited: &Pixmap, weights: &[u8]) -> Pixmap {
    let mut out = base.clone();
    let (b, e) = (base.data(), edited.data());
    out.data_mut().par_chunks_mut(4).enumerate().for_each(|(i, px)| {
        let k = weights.get(i).copied().unwrap_or(0) as u32;
        if k == 0 {
            return;
        }
        for c in 0..4 {
            px[c] = ((b[i * 4 + c] as u32 * (255 - k) + e[i * 4 + c] as u32 * k + 127) / 255) as u8;
        }
    });
    out
}

/// Só a parte escolhida (para copiar para outra camada) ou tudo menos ela (apagar).
pub fn keep_selected(base: &Pixmap, weights: &[u8], keep: bool) -> Pixmap {
    let mut out = base.clone();
    out.data_mut().par_chunks_mut(4).enumerate().for_each(|(i, px)| {
        let k = weights.get(i).copied().unwrap_or(0) as u32;
        let k = if keep { k } else { 255 - k };
        for v in px.iter_mut() {
            *v = ((*v as u32 * k + 127) / 255) as u8;
        }
    });
    out
}

/// Máscara de camada nova: toda branca (mostra tudo) ou a partir da seleção.
pub fn new_mask(l: &Layer, assets: &Assets, sel: Option<&Selection>) -> Pixmap {
    let (mw, mh) = match &l.content {
        Content::Image { asset } => assets.get(asset).map(|a| (a.width(), a.height())).unwrap_or((l.w as u32, l.height() as u32)),
        _ => ((l.w.ceil() as u32).max(1), (l.height().ceil() as u32).max(1)),
    };
    let mut pm = Pixmap::new(mw.max(1), mh.max(1)).expect("tamanho");
    match sel {
        None => pm.fill(tiny_skia::Color::WHITE),
        Some(s) => {
            let w = selection_in_layer(s, l, mw, mh);
            for (px, v) in pm.pixels_mut().iter_mut().zip(w) {
                *px = tiny_skia::ColorU8::from_rgba(255, 255, 255, v).premultiply();
            }
        }
    }
    pm
}

// ------------------------------------------------------------------ retoque

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retouch {
    Blur,
    Sharpen,
    Dodge,
    Burn,
}

/// A camada inteira com o efeito no máximo; o pincel decide onde ele entra.
pub fn retouch_effect(base: &Pixmap, mode: Retouch, radius: f32) -> Pixmap {
    match mode {
        Retouch::Blur => {
            let mut p = base.clone();
            blur_rgba(&mut p, radius.max(1.0).round() as usize);
            p
        }
        Retouch::Sharpen | Retouch::Dodge | Retouch::Burn => {
            let mut img = rgba_from_pixmap(base);
            let a = match mode {
                Retouch::Sharpen => Adjust { sharpness: 1.0, ..Adjust::default() },
                Retouch::Dodge => Adjust { exposure: 0.3, ..Adjust::default() },
                _ => Adjust { exposure: -0.3, ..Adjust::default() },
            };
            adjust(&mut img, &a);
            pixmap_from_rgba(&img)
        }
    }
}

/// Onde o traço passou (0 a 255), em pixels da imagem.
#[allow(dead_code)]
pub fn stroke_weights(w: u32, h: u32, points: &[[f32; 2]], width: f32, strength: f32) -> Vec<u8> {
    let mut pm = Pixmap::new(w.max(1), h.max(1)).expect("tamanho");
    let mut pb = tiny_skia::PathBuilder::new();
    for (i, p) in points.iter().enumerate() {
        if i == 0 {
            pb.move_to(p[0], p[1]);
        } else {
            pb.line_to(p[0], p[1]);
        }
    }
    if points.len() == 1 {
        pb.line_to(points[0][0] + 0.01, points[0][1]);
    }
    if let Some(path) = pb.finish() {
        let mut paint = tiny_skia::Paint { anti_alias: true, ..Default::default() };
        paint.set_color(tiny_skia::Color::WHITE);
        pm.stroke_path(&path, &paint, &stroke_style(width), Transform::identity(), None);
    }
    let k = strength.clamp(0.0, 1.0);
    pm.pixels().iter().map(|p| (p.alpha() as f32 * k) as u8).collect()
}

// ------------------------------------------------------------------ exportar em vários tamanhos

/// A imagem em `w`×`h`: inteira com bordas (`fill` = false) ou preenchendo e cortando o que sobra.
pub fn fit_to(img: &RgbaImage, w: u32, h: u32, fill: bool, background: Option<[u8; 4]>) -> RgbaImage {
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    let k = if fill { (w as f32 / iw).max(h as f32 / ih) } else { (w as f32 / iw).min(h as f32 / ih) };
    let (nw, nh) = (((iw * k).round() as u32).max(1), ((ih * k).round() as u32).max(1));
    let scaled = image::imageops::resize(img, nw, nh, image::imageops::FilterType::Lanczos3);
    let mut out = RgbaImage::from_pixel(w, h, image::Rgba(background.unwrap_or([0, 0, 0, 0])));
    let (dx, dy) = ((w as i64 - nw as i64) / 2, (h as i64 - nh as i64) / 2);
    image::imageops::overlay(&mut out, &scaled, dx, dy);
    out
}

// ------------------------------------------------------------------ laço magnético

/// Mapa das bordas da imagem (força do contraste), numa cópia menor, para o laço magnético grudar nelas.
pub struct EdgeMap {
    w: usize,
    h: usize,
    /// Pixels do mapa por pixel da tela.
    scale: f32,
    edge: Vec<f32>,
}

impl EdgeMap {
    /// `k`: pixels de `img` por pixel da tela.
    pub fn new(img: &Pixmap, k: f32) -> EdgeMap {
        let scale_img = (1000.0 / img.width().max(img.height()) as f32).min(1.0);
        let (w, h) = (((img.width() as f32 * scale_img).round() as usize).max(3), ((img.height() as f32 * scale_img).round() as usize).max(3));
        let scale = scale_img * k;
        let small = image::imageops::resize(&rgba_from_pixmap(img), w as u32, h as u32, image::imageops::FilterType::Triangle);
        // luminância sobre fundo cinza (o transparente também vira borda)
        let lum: Vec<f32> = small
            .pixels()
            .map(|p| {
                let a = p.0[3] as f32 / 255.0;
                let l = 0.299 * p.0[0] as f32 + 0.587 * p.0[1] as f32 + 0.114 * p.0[2] as f32;
                l * a + 128.0 * (1.0 - a)
            })
            .collect();
        let at = |x: usize, y: usize| lum[y.min(h - 1) * w + x.min(w - 1)];
        let mut edge = vec![0f32; w * h];
        let mut max = 1f32;
        for y in 0..h {
            for x in 0..w {
                let (xm, ym) = (x.saturating_sub(1), y.saturating_sub(1));
                let gx = at(x + 1, ym) + 2.0 * at(x + 1, y) + at(x + 1, y + 1) - at(xm, ym) - 2.0 * at(xm, y) - at(xm, y + 1);
                let gy = at(xm, y + 1) + 2.0 * at(x, y + 1) + at(x + 1, y + 1) - at(xm, ym) - 2.0 * at(x, ym) - at(x + 1, ym);
                let g = (gx * gx + gy * gy).sqrt();
                edge[y * w + x] = g;
                max = max.max(g);
            }
        }
        for v in &mut edge {
            *v /= max;
        }
        EdgeMap { w, h, scale, edge }
    }

    fn to_map(&self, p: [f32; 2]) -> (usize, usize) {
        (((p[0] * self.scale).round().max(0.0) as usize).min(self.w - 1), ((p[1] * self.scale).round().max(0.0) as usize).min(self.h - 1))
    }

    fn to_canvas(&self, x: usize, y: usize) -> [f32; 2] {
        [(x as f32 + 0.5) / self.scale, (y as f32 + 0.5) / self.scale]
    }

    /// O ponto de borda mais forte perto de `p` (raio em pixels da tela).
    pub fn snap(&self, p: [f32; 2], radius: f32) -> [f32; 2] {
        let (cx, cy) = self.to_map(p);
        let r = (radius * self.scale).ceil().max(1.0) as i64;
        let mut best = (cx, cy, -1f32);
        for dy in -r..=r {
            for dx in -r..=r {
                let (x, y) = (cx as i64 + dx, cy as i64 + dy);
                if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 || dx * dx + dy * dy > r * r {
                    continue;
                }
                // a borda vale mais que a distância
                let v = self.edge[y as usize * self.w + x as usize] - (dx * dx + dy * dy) as f32 / (r * r) as f32 * 0.15;
                if v > best.2 {
                    best = (x as usize, y as usize, v);
                }
            }
        }
        if best.2 < 0.12 {
            return p;
        }
        self.to_canvas(best.0, best.1)
    }

    /// Caminho de `a` até `b` pelas bordas mais fortes (Dijkstra numa janela em volta dos dois pontos).
    pub fn path(&self, a: [f32; 2], b: [f32; 2]) -> Vec<[f32; 2]> {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        let (ax, ay) = self.to_map(a);
        let (bx, by) = self.to_map(b);
        if (ax, ay) == (bx, by) {
            return vec![b];
        }
        let m = 12;
        let (x0, y0) = (ax.min(bx).saturating_sub(m), ay.min(by).saturating_sub(m));
        let (x1, y1) = ((ax.max(bx) + m).min(self.w - 1), (ay.max(by) + m).min(self.h - 1));
        let (ww, hh) = (x1 - x0 + 1, y1 - y0 + 1);
        let idx = |x: usize, y: usize| (y - y0) * ww + (x - x0);
        let mut dist = vec![f32::MAX; ww * hh];
        let mut prev = vec![usize::MAX; ww * hh];
        let mut heap = BinaryHeap::new();
        let start = idx(ax, ay);
        dist[start] = 0.0;
        heap.push(Reverse(((0.0f32).to_bits(), start)));
        let goal = idx(bx, by);
        while let Some(Reverse((dbits, i))) = heap.pop() {
            let d = f32::from_bits(dbits);
            if d > dist[i] {
                continue;
            }
            if i == goal {
                break;
            }
            let (x, y) = (i % ww + x0, i / ww + y0);
            for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx < x0 as i64 || ny < y0 as i64 || nx > x1 as i64 || ny > y1 as i64 {
                    continue;
                }
                let (nx, ny) = (nx as usize, ny as usize);
                let step = if dx != 0 && dy != 0 { std::f32::consts::SQRT_2 } else { 1.0 };
                // andar pela borda é barato; fora dela, caro
                let e = self.edge[ny * self.w + nx];
                let cost = step * (0.08 + (1.0 - e).powi(3));
                let j = idx(nx, ny);
                let nd = d + cost;
                if nd < dist[j] {
                    dist[j] = nd;
                    prev[j] = i;
                    heap.push(Reverse((nd.to_bits(), j)));
                }
            }
        }
        let mut out = Vec::new();
        let mut i = goal;
        while i != usize::MAX && i != start {
            out.push(self.to_canvas(i % ww + x0, i / ww + y0));
            i = prev[i];
        }
        out.reverse();
        if out.is_empty() {
            out.push(b);
        }
        out
    }
}
