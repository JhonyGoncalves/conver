//! Editor de vídeo: o projeto. Uma faixa principal magnética (os clipes vêm um atrás do outro, sem buracos; uma
//! transição sobrepõe o fim de um clipe ao começo do seguinte), camadas por cima (textos, imagens e vídeos com
//! começo e duração), faixas de áudio e marcadores. Tudo em segundos da linha do tempo.
//!
//! O projeto é leve (só caminhos e números) e o desfazer guarda cópias dele. A prévia (`vplay`) e a exportação
//! (`vexport`) leem as mesmas funções de tempo e de enquadramento daqui, para mostrarem a mesma coisa.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::vfx::Effect;
use crate::photo;

pub const EXT: &str = "cvid";

// ------------------------------------------------------------------ mídia

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MediaKind {
    #[default]
    Video,
    Audio,
    Image,
}

/// Um arquivo do projeto (biblioteca de mídia).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Media {
    pub id: u64,
    pub path: PathBuf,
    #[serde(default)]
    pub kind: MediaKind,
    /// Duração em segundos (imagens: 0).
    #[serde(default)]
    pub dur: f64,
    #[serde(default)]
    pub w: u32,
    #[serde(default)]
    pub h: u32,
    #[serde(default)]
    pub fps: f32,
    #[serde(default)]
    pub audio: bool,
}

impl Media {
    pub fn name(&self) -> String {
        crate::tools::file_name(&self.path)
    }
}

// ------------------------------------------------------------------ enquadramento e cor

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Ease {
    Linear,
    #[default]
    Suave,
    /// Fica parado até o próximo ponto e pula.
    Salto,
}

/// Quadro-chave de enquadramento: zoom (1 = o quadro inteiro preenchendo a tela) e centro (0 a 1 do quadro de
/// origem) no tempo `t`, contado do começo do clipe na linha do tempo.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    pub t: f64,
    pub zoom: f32,
    pub x: f32,
    pub y: f32,
    #[serde(default)]
    pub ease: Ease,
}

/// Enquadramento num instante.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f32,
    pub x: f32,
    pub y: f32,
}

impl Default for View {
    fn default() -> Self {
        View { zoom: 1.0, x: 0.5, y: 0.5 }
    }
}

fn smooth(u: f64) -> f64 {
    u * u * (3.0 - 2.0 * u)
}

/// O enquadramento em `t` (tempo do clipe), entre os quadros-chave.
pub fn view_at(keys: &[Key], t: f64) -> View {
    let Some(first) = keys.first() else { return View::default() };
    if t <= first.t || keys.len() == 1 {
        return View { zoom: first.zoom, x: first.x, y: first.y };
    }
    for w in keys.windows(2) {
        let (a, b) = (w[0], w[1]);
        if t <= b.t {
            let u = ((t - a.t) / (b.t - a.t).max(1e-6)).clamp(0.0, 1.0);
            let k = match a.ease {
                Ease::Linear => u,
                Ease::Suave => smooth(u),
                Ease::Salto => 0.0,
            } as f32;
            return View { zoom: a.zoom + (b.zoom - a.zoom) * k, x: a.x + (b.x - a.x) * k, y: a.y + (b.y - a.y) * k };
        }
    }
    let l = keys.last().unwrap();
    View { zoom: l.zoom, x: l.x, y: l.y }
}

/// Filtros prontos (os mesmos nomes dos Ajustes de cor).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Look {
    #[default]
    Nenhum,
    PretoBranco,
    Sepia,
    Quente,
    Frio,
    Vivo,
    Desbotado,
}

impl Look {
    pub const ALL: [Look; 7] = [Look::Nenhum, Look::PretoBranco, Look::Sepia, Look::Quente, Look::Frio, Look::Vivo, Look::Desbotado];
    pub fn label(self) -> &'static str {
        match self {
            Look::Nenhum => "Nenhum",
            Look::PretoBranco => "Preto e branco",
            Look::Sepia => "Sépia",
            Look::Quente => "Quente",
            Look::Frio => "Frio",
            Look::Vivo => "Vivo",
            Look::Desbotado => "Desbotado",
        }
    }
}

/// Cor de um clipe: brilho, contraste e saturação de −1 a 1 (0 = como está) e um filtro.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Color {
    #[serde(default)]
    pub brightness: f32,
    #[serde(default)]
    pub contrast: f32,
    #[serde(default)]
    pub saturation: f32,
    #[serde(default)]
    pub look: Look,
}

impl Color {
    pub fn is_identity(&self) -> bool {
        self.brightness == 0.0 && self.contrast == 0.0 && self.saturation == 0.0 && self.look == Look::Nenhum
    }

    /// Tabela por canal (r, g, b) e o quanto manter da cor (saturação), aplicadas na prévia; a exportação faz o
    /// mesmo com `eq`/`colorchannelmixer` (veja `vexport::color_filter`).
    pub fn apply(&self, rgba: &mut [u8]) {
        if self.is_identity() {
            return;
        }
        let (b, c) = (self.brightness * 0.3, 1.0 + self.contrast);
        let mut sat = 1.0 + self.saturation;
        let (mut gain, mut off) = ([1.0f32; 3], [0.0f32; 3]);
        match self.look {
            Look::PretoBranco => sat = 0.0,
            Look::Quente => (off[0], off[2]) = (0.06, -0.06),
            Look::Frio => (off[0], off[2]) = (-0.06, 0.06),
            Look::Vivo => sat *= 1.4,
            Look::Desbotado => {
                sat *= 0.8;
                gain = [0.84; 3];
                off = [0.08; 3];
            }
            _ => {}
        }
        let mut lut = [[0u8; 256]; 3];
        for (ch, l) in lut.iter_mut().enumerate() {
            for (i, v) in l.iter_mut().enumerate() {
                let x = i as f32 / 255.0;
                let y = ((x - 0.5) * c + 0.5 + b) * gain[ch] + off[ch];
                *v = (y.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
        let sepia = self.look == Look::Sepia;
        for px in rgba.chunks_exact_mut(4) {
            let (r, g, bl) = (lut[0][px[0] as usize] as f32, lut[1][px[1] as usize] as f32, lut[2][px[2] as usize] as f32);
            let (mut r, mut g, mut bl) = if sepia {
                (r * 0.393 + g * 0.769 + bl * 0.189, r * 0.349 + g * 0.686 + bl * 0.168, r * 0.272 + g * 0.534 + bl * 0.131)
            } else {
                (r, g, bl)
            };
            if sat != 1.0 {
                let y = 0.299 * r + 0.587 * g + 0.114 * bl;
                r = y + (r - y) * sat;
                g = y + (g - y) * sat;
                bl = y + (bl - y) * sat;
            }
            px[0] = r.clamp(0.0, 255.0) as u8;
            px[1] = g.clamp(0.0, 255.0) as u8;
            px[2] = bl.clamp(0.0, 255.0) as u8;
        }
    }
}

// ------------------------------------------------------------------ transições e animações

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum TransKind {
    #[default]
    Dissolver,
    Preto,
    Flash,
    DeslizarEsquerda,
    DeslizarDireita,
    Empurrar,
    Zoom,
    Desfoque,
    Chicote,
    ZoomDesfoque,
    Giro,
    FlashLuz,
    Glitch,
}

impl TransKind {
    pub const ALL: [TransKind; 13] = [
        TransKind::Dissolver,
        TransKind::Desfoque,
        TransKind::Preto,
        TransKind::Flash,
        TransKind::DeslizarEsquerda,
        TransKind::DeslizarDireita,
        TransKind::Empurrar,
        TransKind::Zoom,
        TransKind::Chicote,
        TransKind::ZoomDesfoque,
        TransKind::Giro,
        TransKind::FlashLuz,
        TransKind::Glitch,
    ];
    /// Grupos da gaveta.
    pub const GROUPS: [(&'static str, std::ops::Range<usize>); 3] = [("Simples", 0..4), ("Movimento", 4..11), ("Luz e glitch", 11..13)];
    pub fn label(self) -> &'static str {
        match self {
            TransKind::Dissolver => "Dissolver",
            TransKind::Preto => "Passar pelo preto",
            TransKind::Flash => "Flash branco",
            TransKind::DeslizarEsquerda => "Deslizar à esquerda",
            TransKind::DeslizarDireita => "Deslizar à direita",
            TransKind::Empurrar => "Empurrar",
            TransKind::Zoom => "Zoom",
            TransKind::Desfoque => "Desfoque",
            TransKind::Chicote => "Chicote",
            TransKind::ZoomDesfoque => "Zoom com desfoque",
            TransKind::Giro => "Giro",
            TransKind::FlashLuz => "Flash de luz",
            TransKind::Glitch => "Glitch",
        }
    }
    /// Nome para os agentes (`video_compose`).
    pub fn id(self) -> &'static str {
        match self {
            TransKind::Dissolver => "dissolve",
            TransKind::Preto => "black",
            TransKind::Flash => "white",
            TransKind::DeslizarEsquerda => "slide_left",
            TransKind::DeslizarDireita => "slide_right",
            TransKind::Empurrar => "push",
            TransKind::Zoom => "zoom",
            TransKind::Desfoque => "blur",
            TransKind::Chicote => "whip",
            TransKind::ZoomDesfoque => "zoom_blur",
            TransKind::Giro => "spin",
            TransKind::FlashLuz => "light_flash",
            TransKind::Glitch => "glitch",
        }
    }
}

/// Transição de entrada de um clipe (vinda do anterior): os dois se sobrepõem por `dur` segundos.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: TransKind,
    pub dur: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Anim {
    #[default]
    Nenhuma,
    Aparecer,
    Subir,
    Deslizar,
    Crescer,
}

impl Anim {
    pub const ALL: [Anim; 5] = [Anim::Nenhuma, Anim::Aparecer, Anim::Subir, Anim::Deslizar, Anim::Crescer];
    pub fn label(self) -> &'static str {
        match self {
            Anim::Nenhuma => "Nenhuma",
            Anim::Aparecer => "Aparecer",
            Anim::Subir => "Subir",
            Anim::Deslizar => "Deslizar",
            Anim::Crescer => "Crescer",
        }
    }
}

/// Como uma camada aparece em `u` (0 = começo da animação, 1 = pronta): opacidade, deslocamento (fração da altura
/// do projeto) e escala.
pub fn anim_state(a: Anim, u: f64) -> (f32, f32, f32, f32) {
    let u = u.clamp(0.0, 1.0);
    let e = 1.0 - (1.0 - u).powi(3);
    let (o, dx, dy, s) = match a {
        Anim::Nenhuma => (1.0, 0.0, 0.0, 1.0),
        Anim::Aparecer => (u, 0.0, 0.0, 1.0),
        Anim::Subir => (u, 0.0, (1.0 - e) * 0.06, 1.0),
        Anim::Deslizar => (u, -(1.0 - e) * 0.08, 0.0, 1.0),
        Anim::Crescer => (u, 0.0, 0.0, 0.6 + 0.4 * e),
    };
    (o as f32, dx as f32, dy as f32, s as f32)
}

// ------------------------------------------------------------------ clipes e camadas

fn one() -> f64 {
    1.0
}
fn one32() -> f32 {
    1.0
}
fn yes() -> bool {
    true
}

/// Um trecho na faixa principal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: u64,
    pub media: u64,
    /// Trecho do arquivo (segundos); numa imagem, `src_out` é a duração.
    pub src_in: f64,
    pub src_out: f64,
    #[serde(default = "one")]
    pub speed: f64,
    /// Volume (1 = como está; até 4).
    #[serde(default = "one32")]
    pub volume: f32,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub fade_in: f64,
    #[serde(default)]
    pub fade_out: f64,
    #[serde(default)]
    pub transition: Option<Transition>,
    #[serde(default)]
    pub color: Color,
    #[serde(default)]
    pub keys: Vec<Key>,
    /// Preencher a tela (corta o que sobra) ou caber inteiro (com barras).
    #[serde(default = "yes")]
    pub fill: bool,
    /// Caber inteiro: em vez das barras, o próprio vídeo ampliado e desfocado atrás (comum no vertical).
    #[serde(default)]
    pub blur_bg: bool,
    /// Recorte do quadro: o que tirar da esquerda, de cima, da direita e de baixo (frações de 0 a 1).
    #[serde(default)]
    pub crop: [f32; 4],
    /// Giro em graus (0, 90, 180, 270, no sentido do relógio) e espelhos, depois do recorte.
    #[serde(default)]
    pub rotate: u16,
    #[serde(default)]
    pub flip_h: bool,
    #[serde(default)]
    pub flip_v: bool,
    /// O quadro foi posto à mão na prévia: pode ficar menor que a tela ou sair dela (sem isto, ele sempre cobre a
    /// tela, e `x`/`y` são limitados às bordas).
    #[serde(default)]
    pub free: bool,
    /// Os quadros-chave são uma animação (o losango foi ligado). Sem isto, um ponto só é o enquadramento parado.
    #[serde(default)]
    pub animate: bool,
}

impl Clip {
    pub fn len(&self) -> f64 {
        ((self.src_out - self.src_in) / self.speed.max(0.01)).max(0.0)
    }
    /// Tempo do arquivo para um tempo do clipe.
    pub fn src_at(&self, local: f64) -> f64 {
        self.src_in + local * self.speed
    }
    /// Tamanho do quadro depois do recorte e do giro.
    pub fn frame_size(&self, w: u32, h: u32) -> (f32, f32) {
        let [l, t, r, b] = self.crop;
        let (cw, ch) = (w.max(1) as f32 * (1.0 - l - r).max(0.02), h.max(1) as f32 * (1.0 - t - b).max(0.02));
        if self.rotate % 180 == 90 { (ch, cw) } else { (cw, ch) }
    }

    pub fn animated(&self) -> bool {
        self.animate || self.keys.len() > 1
    }

    /// Onde o quadro fica na tela `w`×`h` do projeto: x, y, largura e altura, com o enquadramento `v` (a exportação faz a
    /// mesma conta em `vexport::clip_video`). `fill` pode ser outro que não o do clipe (fundo desfocado).
    pub fn place(&self, (w, h): (f32, f32), (mw, mh): (u32, u32), v: View, fill: bool) -> [f32; 4] {
        let (sw, sh) = self.frame_size(mw, mh);
        let s0 = if fill { (w / sw).max(h / sh) } else { (w / sw).min(h / sh) };
        let (vw, vh) = (sw * s0 * v.zoom, sh * s0 * v.zoom);
        if self.free {
            return [w / 2.0 - v.x * vw, h / 2.0 - v.y * vh, vw, vh];
        }
        let (padx, pady) = (((w - vw) / 2.0).max(0.0), ((h - vh) / 2.0).max(0.0));
        let cropx = (padx + v.x * vw - w / 2.0).clamp(0.0, (vw.max(w) - w).max(0.0));
        let cropy = (pady + v.y * vh - h / 2.0).clamp(0.0, (vh.max(h) - h).max(0.0));
        [padx - cropx, pady - cropy, vw, vh]
    }

    /// Passa para a posição livre sem o quadro sair de onde está.
    pub fn set_free(&mut self, screen: (f32, f32), media: (u32, u32)) {
        if self.free {
            return;
        }
        let mut keys = self.keys.clone();
        for k in &mut keys {
            let [x, y, w, h] = self.place(screen, media, View { zoom: k.zoom, x: k.x, y: k.y }, self.fill);
            k.x = (screen.0 / 2.0 - x) / w.max(1e-3);
            k.y = (screen.1 / 2.0 - y) / h.max(1e-3);
        }
        self.keys = keys;
        self.free = true;
    }

    /// Muda o enquadramento em `local`: na animação, no ponto da agulha (criado se não houver); parado, no clipe todo.
    pub fn set_view(&mut self, local: f64, v: View) {
        if self.animated() {
            self.add_key(local, v);
        } else {
            self.keys = vec![Key { t: 0.0, zoom: v.zoom, x: v.x, y: v.y, ease: Ease::Suave }];
        }
    }

    /// Índice do ponto em `local` (a menos de meio quadro).
    pub fn key_at(&self, local: f64, fps: f32) -> Option<usize> {
        self.animated().then(|| self.keys.iter().position(|k| (k.t - local).abs() < 0.5 / fps.max(1.0) as f64 + 1e-6)).flatten()
    }

    pub fn add_key(&mut self, local: f64, v: View) {
        if !self.animated() {
            // o ponto parado vira o primeiro da animação, onde a agulha está
            self.keys.clear();
        }
        self.animate = true;
        if let Some(k) = self.keys.iter_mut().find(|k| (k.t - local).abs() < 0.02) {
            (k.zoom, k.x, k.y) = (v.zoom, v.x, v.y);
            return;
        }
        let ease = self.keys.iter().rev().find(|k| k.t < local).map(|k| k.ease).unwrap_or_default();
        self.keys.push(Key { t: local, zoom: v.zoom, x: v.x, y: v.y, ease });
        self.keys.sort_by(|a, b| a.t.total_cmp(&b.t));
    }

    /// Tira um ponto. O último deixa o clipe parado no enquadramento que ele tinha.
    pub fn remove_key(&mut self, i: usize) {
        if i >= self.keys.len() {
            return;
        }
        let k = self.keys.remove(i);
        if self.keys.is_empty() {
            self.animate = false;
            self.keys = vec![Key { t: 0.0, ease: Ease::Suave, ..k }];
        }
    }

    pub fn reframed(&self) -> bool {
        self.crop != [0.0; 4] || self.rotate % 360 != 0 || self.flip_h || self.flip_v
    }

    pub fn plain(&self) -> bool {
        !self.reframed() && !self.blur_bg && self.speed == 1.0 && self.volume == 1.0 && !self.mute && self.fade_in == 0.0 && self.fade_out == 0.0 && self.transition.is_none() && self.color.is_identity() && self.keys.iter().all(|k| k.zoom == 1.0 && k.x == 0.5 && k.y == 0.5)
    }
}

/// O que uma camada mostra.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Visual {
    /// Texto do motor do editor de fotos (fonte, cores por palavra, contorno, sombra, brilho). A posição e a largura
    /// vêm do item; o resto, daqui.
    Text(Box<photo::Layer>),
    Image { media: u64 },
    Video {
        media: u64,
        src_in: f64,
        #[serde(default)]
        volume: f32,
    },
}

/// Uma camada por cima do vídeo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub lane: u32,
    pub start: f64,
    pub dur: f64,
    pub visual: Visual,
    /// Centro e tamanho em pixels do projeto (no texto, `h` acompanha as linhas).
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    #[serde(default = "one32")]
    pub opacity: f32,
    #[serde(default)]
    pub anim_in: Anim,
    #[serde(default)]
    pub anim_out: Anim,
    #[serde(default)]
    pub name: String,
}

impl Item {
    pub fn end(&self) -> f64 {
        self.start + self.dur
    }
    pub const ANIM: f64 = 0.35;

    /// Opacidade, deslocamento (px) e escala em `t` (tempo da linha), com as animações de entrada e saída.
    pub fn state_at(&self, t: f64, ph: f32) -> (f32, f32, f32, f32) {
        let a = (Self::ANIM).min(self.dur / 2.0);
        let (mut o, mut dx, mut dy, mut s) = (self.opacity, 0.0, 0.0, 1.0);
        if self.anim_in != Anim::Nenhuma && t < self.start + a {
            let (ao, ax, ay, as_) = anim_state(self.anim_in, (t - self.start) / a);
            (o, dx, dy, s) = (o * ao, ax * ph, ay * ph, as_);
        } else if self.anim_out != Anim::Nenhuma && t > self.end() - a {
            let (ao, ax, ay, as_) = anim_state(self.anim_out, (self.end() - t) / a);
            (o, dx, dy, s) = (o * ao, -ax * ph, ay * ph, as_);
        }
        (o, dx, dy, s)
    }

    /// A camada de texto pronta para desenhar (posição e largura do item).
    pub fn text_layer(&self) -> Option<photo::Layer> {
        let Visual::Text(l) = &self.visual else { return None };
        let mut l = (**l).clone();
        l.cx = self.cx;
        l.cy = self.cy;
        l.w = self.w;
        l.visible = true;
        Some(l)
    }
}

/// Um trecho numa faixa de áudio.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioClip {
    pub id: u64,
    pub lane: u32,
    pub media: u64,
    pub start: f64,
    pub src_in: f64,
    pub src_out: f64,
    #[serde(default = "one32")]
    pub volume: f32,
    #[serde(default)]
    pub fade_in: f64,
    #[serde(default)]
    pub fade_out: f64,
    /// Abaixa sozinho enquanto alguém fala no vídeo (ducking).
    #[serde(default)]
    pub duck: bool,
}

impl AudioClip {
    pub fn len(&self) -> f64 {
        (self.src_out - self.src_in).max(0.0)
    }
    pub fn end(&self) -> f64 {
        self.start + self.len()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub id: u64,
    pub t: f64,
    /// Com `end`, marca uma região.
    #[serde(default)]
    pub end: Option<f64>,
    #[serde(default)]
    pub name: String,
}

/// As batidas de uma mídia (tempos do arquivo): acompanham os trechos dela para onde eles forem.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Beats {
    pub media: u64,
    pub bpm: f32,
    pub times: Vec<f32>,
    /// Qual batida é o tempo forte (o resto da conta de 4 em 4).
    #[serde(default)]
    pub first: usize,
    /// De quantas em quantas marcar: 0 = também no meio delas, 1, 2, 4 (só o tempo forte), 8 ou 16.
    pub every: u32,
    /// Correção em segundos.
    #[serde(default)]
    pub shift: f32,
}

impl Beats {
    /// As marcas, em tempos do arquivo, e se cada uma é um tempo forte.
    pub fn marks(&self) -> Vec<(f64, bool)> {
        let n = self.times.len();
        let mut v = Vec::with_capacity(n);
        for (i, t) in self.times.iter().enumerate() {
            // conta a partir do tempo forte, também antes dele
            let k = (i + 64 - self.first % 4) as u32;
            let strong = k % 4 == 0;
            if k % self.every.max(1) == 0 {
                v.push(((t + self.shift) as f64, strong));
            }
            if self.every == 0 && i + 1 < n {
                v.push((((t + self.times[i + 1]) / 2.0 + self.shift) as f64, false));
            }
        }
        v
    }
}

// ------------------------------------------------------------------ o projeto

fn fps30() -> f32 {
    30.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub width: u32,
    pub height: u32,
    #[serde(default = "fps30")]
    pub fps: f32,
    #[serde(default)]
    pub background: [u8; 3],
    #[serde(default)]
    pub media: Vec<Media>,
    #[serde(default)]
    pub main: Vec<Clip>,
    #[serde(default)]
    pub items: Vec<Item>,
    /// Faixa de efeitos: cada bloco muda só a faixa principal (textos e camadas ficam como estão).
    #[serde(default)]
    pub effects: Vec<Effect>,
    #[serde(default)]
    pub audio: Vec<AudioClip>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beats: Vec<Beats>,
    #[serde(default)]
    pub next_id: u64,
    /// Quanto a música abaixa durante a fala (dB).
    #[serde(default = "duck_db")]
    pub duck_db: f32,
}

fn duck_db() -> f32 {
    -14.0
}

impl Default for Project {
    fn default() -> Self {
        Project::new(1920, 1080, 30.0)
    }
}

/// Onde a linha do tempo cai num clipe da faixa principal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub index: usize,
    /// Tempo dentro do clipe (linha do tempo).
    pub local: f64,
}

impl Project {
    pub fn new(width: u32, height: u32, fps: f32) -> Project {
        Project { width, height, fps, background: [0, 0, 0], media: Vec::new(), main: Vec::new(), items: Vec::new(), effects: Vec::new(), audio: Vec::new(), markers: Vec::new(), beats: Vec::new(), next_id: 1, duck_db: duck_db() }
    }

    pub fn new_id(&mut self) -> u64 {
        self.fix_next_id();
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// `next_id` acima de todos os ids em uso (projeto aberto de fora, ou montado por um agente).
    fn fix_next_id(&mut self) {
        let used = self.media.iter().map(|m| m.id).chain(self.main.iter().map(|c| c.id)).chain(self.items.iter().map(|i| i.id)).chain(self.audio.iter().map(|a| a.id)).chain(self.markers.iter().map(|m| m.id)).chain(self.effects.iter().map(|e| e.id)).max().unwrap_or(0);
        self.next_id = self.next_id.max(used + 1);
    }

    pub fn media(&self, id: u64) -> Option<&Media> {
        self.media.iter().find(|m| m.id == id)
    }

    /// A mídia deste arquivo (a mesma, se já estiver no projeto).
    pub fn add_media(&mut self, m: Media) -> u64 {
        if let Some(e) = self.media.iter().find(|e| e.path == m.path) {
            return e.id;
        }
        let id = self.new_id();
        self.media.push(Media { id, ..m });
        id
    }

    /// Duração da transição de entrada do clipe `i`, limitada à metade de cada lado.
    pub fn trans_len(&self, i: usize) -> f64 {
        if i == 0 {
            return 0.0;
        }
        let Some(t) = self.main[i].transition else { return 0.0 };
        t.dur.min(self.main[i].len() / 2.0).min(self.main[i - 1].len() / 2.0).max(0.0)
    }

    /// O clipe `i` segue direto do anterior: mesmo arquivo e velocidade, do ponto em que ele parou e sem transição (um vídeo
    /// que só foi dividido). Para quem lê o arquivo, os dois são um trecho só.
    pub fn follows(&self, i: usize) -> bool {
        if i == 0 || i >= self.main.len() {
            return false;
        }
        let (a, b) = (&self.main[i - 1], &self.main[i]);
        a.media == b.media && a.speed == b.speed && (a.src_out - b.src_in).abs() < 1e-6 && b.transition.is_none()
    }

    /// O primeiro clipe da sequência sem saltos em que `i` está (com a mesma cor): todos saem de um decodificador só.
    pub fn run_start(&self, i: usize) -> usize {
        let mut k = i;
        while self.follows(k) && self.main[k].color == self.main[k - 1].color {
            k -= 1;
        }
        k
    }

    /// O mesmo projeto com os clipes só divididos (nada mudou entre um e outro) de volta num só, para exportar: centenas
    /// de cortes que não aparecem não viram centenas de pedaços.
    pub fn joined(&self) -> Project {
        let mut p = self.clone();
        // a sobreposição depende do tamanho dos vizinhos, que vai mudar
        for (i, c) in p.main.iter_mut().enumerate() {
            if let Some(t) = &mut c.transition {
                t.dur = self.trans_len(i);
            }
        }
        let mut main: Vec<Clip> = Vec::with_capacity(p.main.len());
        for (i, c) in p.main.drain(..).enumerate() {
            if let Some(l) = main.last_mut().filter(|_| self.follows(i)) {
                let same = Clip { id: l.id, src_in: l.src_in, src_out: l.src_out, fade_in: l.fade_in, fade_out: l.fade_out, transition: l.transition, ..c.clone() } == *l;
                if same && !c.animated() && l.fade_out == 0.0 && c.fade_in == 0.0 {
                    (l.src_out, l.fade_out) = (c.src_out, c.fade_out);
                    continue;
                }
            }
            main.push(c);
        }
        p.main = main;
        p
    }

    /// Começo de cada clipe da faixa principal.
    pub fn starts(&self) -> Vec<f64> {
        let mut out = Vec::with_capacity(self.main.len());
        let mut t = 0.0;
        for (i, c) in self.main.iter().enumerate() {
            t -= self.trans_len(i);
            out.push(t);
            t += c.len();
        }
        out
    }

    pub fn main_end(&self) -> f64 {
        self.starts().last().zip(self.main.last()).map(|(s, c)| s + c.len()).unwrap_or(0.0)
    }

    pub fn duration(&self) -> f64 {
        let items = self.items.iter().map(|i| i.end()).fold(0.0, f64::max);
        let audio = self.audio.iter().map(|a| a.end()).fold(0.0, f64::max);
        self.main_end().max(items).max(audio)
    }

    /// Os clipes que aparecem em `t`: o principal e, numa transição, o que está saindo (com o progresso de 0 a 1).
    pub fn at(&self, t: f64) -> (Option<Hit>, Option<(Hit, f64)>) {
        let starts = self.starts();
        let mut cur = None;
        for (i, (s, c)) in starts.iter().zip(&self.main).enumerate() {
            if t >= *s && t < s + c.len() {
                cur = Some(Hit { index: i, local: t - s });
            }
        }
        let Some(h) = cur else { return (None, None) };
        let tl = self.trans_len(h.index);
        if tl > 0.0 && h.local < tl {
            let prev = h.index - 1;
            let out = Hit { index: prev, local: t - starts[prev] };
            return (Some(h), Some((out, h.local / tl)));
        }
        (Some(h), None)
    }

    // ---------------------------------------------------------- edição magnética

    /// Empurra camadas, efeitos, áudio e marcadores que começam depois de `from` por `delta` segundos.
    pub fn ripple(&mut self, from: f64, delta: f64) {
        if delta == 0.0 {
            return;
        }
        for i in &mut self.items {
            if i.start >= from - 1e-6 {
                i.start = (i.start + delta).max(0.0);
            }
        }
        for e in &mut self.effects {
            if e.start >= from - 1e-6 {
                e.start = (e.start + delta).max(0.0);
            }
        }
        for a in &mut self.audio {
            if a.start >= from - 1e-6 {
                a.start = (a.start + delta).max(0.0);
            }
        }
        for m in &mut self.markers {
            if m.t >= from - 1e-6 {
                m.t = (m.t + delta).max(0.0);
                m.end = m.end.map(|e| (e + delta).max(m.t));
            }
        }
    }

    /// Divide o clipe da faixa principal em `t`. Devolve o id da parte da direita.
    pub fn split(&mut self, t: f64) -> Option<u64> {
        let (Some(h), _) = self.at(t) else { return None };
        let c = self.main[h.index].clone();
        if h.local < 0.04 || c.len() - h.local < 0.04 {
            return None;
        }
        let cut = c.src_at(h.local);
        let mut right = c.clone();
        right.id = self.new_id();
        right.src_in = cut;
        right.transition = None;
        right.fade_in = 0.0;
        let v = view_at(&c.keys, h.local);
        // enquadramento parado: as duas partes ficam com ele, sem virar animação
        if c.animated() {
            right.keys = c.keys.iter().filter(|k| k.t > h.local).map(|k| Key { t: k.t - h.local, ..*k }).collect();
        }
        if c.animated() && !c.keys.is_empty() && right.keys.first().is_none_or(|k| k.t > 0.0) {
            right.keys.insert(0, Key { t: 0.0, zoom: v.zoom, x: v.x, y: v.y, ease: Ease::Suave });
        }
        let left = &mut self.main[h.index];
        left.src_out = cut;
        left.fade_out = 0.0;
        if c.animated() {
            left.keys.retain(|k| k.t <= h.local);
        }
        if c.animated() && !c.keys.is_empty() && left.keys.last().is_none_or(|k| k.t < h.local) {
            left.keys.push(Key { t: h.local, zoom: v.zoom, x: v.x, y: v.y, ease: Ease::Suave });
        }
        let id = right.id;
        self.main.insert(h.index + 1, right);
        Some(id)
    }

    /// Divide uma camada, um efeito ou um áudio em `t`.
    pub fn split_item(&mut self, id: u64, t: f64) -> Option<u64> {
        let nid = self.next_id.max(1);
        if let Some(i) = self.items.iter().position(|i| i.id == id && t > i.start + 0.04 && t < i.end() - 0.04) {
            let mut r = self.items[i].clone();
            let new = self.new_id();
            let _ = nid;
            r.id = new;
            r.dur = self.items[i].end() - t;
            if let Visual::Video { src_in, .. } = &mut r.visual {
                *src_in += t - self.items[i].start;
            }
            r.start = t;
            self.items[i].dur = t - self.items[i].start;
            self.items.push(r);
            return Some(new);
        }
        if let Some(i) = self.effects.iter().position(|e| e.id == id && t > e.start + 0.04 && t < e.end() - 0.04) {
            let new = self.new_id();
            let l = &mut self.effects[i];
            let mut r = l.clone();
            (r.id, r.start, r.dur) = (new, t, l.end() - t);
            l.dur = t - l.start;
            // no meio não há entrada nem saída: a emenda não aparece
            (l.ease_out, r.ease_in) = (0.0, 0.0);
            self.effects.push(r);
            return Some(new);
        }
        if let Some(i) = self.audio.iter().position(|a| a.id == id && t > a.start + 0.04 && t < a.end() - 0.04) {
            let mut r = self.audio[i].clone();
            let new = self.new_id();
            r.id = new;
            r.src_in += t - self.audio[i].start;
            r.start = t;
            r.fade_in = 0.0;
            self.audio[i].src_out = r.src_in;
            self.audio[i].fade_out = 0.0;
            self.audio.push(r);
            return Some(new);
        }
        None
    }

    /// Apaga um clipe da faixa principal e encosta o resto (e as camadas que vinham depois).
    pub fn delete_clip(&mut self, id: u64) -> bool {
        let Some(i) = self.main.iter().position(|c| c.id == id) else { return false };
        let starts = self.starts();
        let len = self.main[i].len() - self.trans_len(i) - if i + 1 < self.main.len() { self.trans_len(i + 1) } else { 0.0 };
        let end = starts[i] + self.main[i].len();
        self.main.remove(i);
        if let Some(n) = self.main.get_mut(i) {
            if i == 0 {
                n.transition = None;
            }
        }
        // o que estava em cima do clipe apagado sai junto
        self.items.retain(|it| !(it.start >= starts[i] - 1e-6 && it.end() <= end + 1e-6));
        self.effects.retain(|e| !(e.start >= starts[i] - 1e-6 && e.end() <= end + 1e-6));
        self.ripple(end, -len.max(0.0));
        true
    }

    /// Tira um intervalo da linha do tempo da faixa principal (cortar pelo texto, silêncios): divide nas pontas e
    /// apaga o que ficou dentro.
    pub fn remove_range(&mut self, a: f64, b: f64) {
        if b - a < 0.02 {
            return;
        }
        self.split(b);
        self.split(a);
        let starts = self.starts();
        let inside: Vec<u64> = self.main.iter().zip(&starts).filter(|(c, s)| **s >= a - 0.02 && **s + c.len() <= b + 0.02).map(|(c, _)| c.id).collect();
        for id in inside {
            self.delete_clip(id);
        }
    }

    /// Muda a duração de um clipe pela ponta (esquerda ou direita), em segundos de linha do tempo; o resto encosta.
    pub fn trim_clip(&mut self, id: u64, left: bool, delta: f64, src_max: f64) {
        let Some(i) = self.main.iter().position(|c| c.id == id) else { return };
        let before = self.main[i].len();
        let starts = self.starts();
        let c = &mut self.main[i];
        let d = delta * c.speed;
        if left {
            let src = c.src_in;
            c.src_in = (c.src_in + d).clamp(0.0, c.src_out - 0.1 * c.speed);
            if c.animated() {
                let moved = (c.src_in - src) / c.speed;
                let v = view_at(&c.keys, moved);
                let ease = c.keys.iter().rev().find(|k| k.t <= moved).map(|k| k.ease).unwrap_or_default();
                for k in &mut c.keys {
                    k.t -= moved;
                }
                let lost = c.keys.iter().any(|k| k.t < 0.0);
                c.keys.retain(|k| k.t >= 0.0);
                if lost && c.keys.first().is_none_or(|k| k.t > 1e-6) {
                    c.keys.insert(0, Key { t: 0.0, zoom: v.zoom, x: v.x, y: v.y, ease });
                }
            }
        } else {
            c.src_out = (c.src_out + d).clamp(c.src_in + 0.1 * c.speed, if src_max > 0.0 { src_max } else { f64::MAX });
        }
        let change = self.main[i].len() - before;
        self.ripple(starts[i] + before - 1e-3, change);
    }

    /// Muda a transição de entrada do clipe `i`. Os clipes passam a se sobrepor mais (ou menos), e as camadas, os áudios e
    /// os marcadores dali em diante andam junto.
    pub fn set_transition(&mut self, i: usize, t: Option<Transition>) {
        if i == 0 || i >= self.main.len() {
            return;
        }
        let (start, before) = (self.starts()[i], self.trans_len(i));
        self.main[i].transition = t;
        let after = self.trans_len(i);
        self.ripple(start - 1e-3, before - after);
    }

    /// Tira o que vem antes (ou depois) de `t` no clipe que está ali; o resto encosta. Devolve onde a agulha fica.
    pub fn cut_side(&mut self, t: f64, before: bool) -> Option<(u64, f64)> {
        let h = self.at(t).0?;
        let (left, start, transition) = (self.main[h.index].id, self.starts()[h.index], self.main[h.index].transition);
        let right = self.split(t)?;
        if before {
            self.delete_clip(left);
            let i = self.main.iter().position(|c| c.id == right)?;
            self.set_transition(i, transition);
            Some((right, self.starts().get(i).copied().unwrap_or(start)))
        } else {
            self.delete_clip(right);
            Some((left, t))
        }
    }

    /// O mesmo numa camada ou num áudio (que não encostam: ficam onde estão).
    pub fn cut_item_side(&mut self, id: u64, t: f64, before: bool) -> Option<u64> {
        let right = self.split_item(id, t)?;
        let (gone, kept) = if before { (id, right) } else { (right, id) };
        self.items.retain(|i| i.id != gone);
        self.effects.retain(|e| e.id != gone);
        self.audio.retain(|a| a.id != gone);
        Some(kept)
    }

    /// Move um clipe da faixa principal para outra posição da sequência.
    pub fn move_clip(&mut self, id: u64, to: usize) {
        let Some(i) = self.main.iter().position(|c| c.id == id) else { return };
        let c = self.main.remove(i);
        let to = to.min(self.main.len());
        self.main.insert(to, c);
        if let Some(f) = self.main.first_mut() {
            f.transition = None;
        }
    }

    /// Leva vários clipes juntos, na ordem em que estão, para antes do clipe `to` (posição de agora). `false` = já estavam ali.
    pub fn move_clips(&mut self, ids: &[u64], to: usize) -> bool {
        let before: Vec<u64> = self.main.iter().map(|c| c.id).collect();
        let at = self.main.iter().take(to).filter(|c| !ids.contains(&c.id)).count();
        let (moved, mut rest): (Vec<Clip>, Vec<Clip>) = std::mem::take(&mut self.main).into_iter().partition(|c| ids.contains(&c.id));
        rest.splice(at..at, moved);
        self.main = rest;
        if let Some(f) = self.main.first_mut() {
            f.transition = None;
        }
        self.main.iter().map(|c| c.id).ne(before)
    }

    /// Põe uma mídia na faixa principal (posição `at` na sequência). Imagem: `img_len` segundos.
    pub fn insert_clip(&mut self, media: u64, at: usize, src: Option<(f64, f64)>, img_len: f64) -> Option<u64> {
        let m = self.media(media)?.clone();
        if m.kind == MediaKind::Audio {
            return None;
        }
        let (a, b) = src.unwrap_or(if m.kind == MediaKind::Image { (0.0, img_len) } else { (0.0, m.dur.max(0.1)) });
        let id = self.new_id();
        let starts = self.starts();
        let at = at.min(self.main.len());
        let pos = starts.get(at).copied().unwrap_or_else(|| self.main_end());
        let c = Clip { id, media, src_in: a, src_out: b, speed: 1.0, volume: 1.0, mute: false, fade_in: 0.0, fade_out: 0.0, transition: None, color: Color::default(), keys: Vec::new(), fill: true, blur_bg: false, crop: [0.0; 4], rotate: 0, flip_h: false, flip_v: false, free: false, animate: false };
        let len = c.len();
        self.main.insert(at, c);
        self.ripple(pos, len);
        Some(id)
    }

    /// Índice na sequência onde um clipe largado em `t` entra (antes ou depois do clipe sob `t`).
    pub fn insert_index(&self, t: f64) -> usize {
        let starts = self.starts();
        for (i, (s, c)) in starts.iter().zip(&self.main).enumerate() {
            if t < s + c.len() / 2.0 {
                return i;
            }
        }
        self.main.len()
    }

    /// Primeira faixa livre de camadas em [start, start+dur).
    pub fn free_lane(&self, start: f64, dur: f64, audio: bool) -> u32 {
        (0..64)
            .find(|l| {
                if audio {
                    !self.audio.iter().any(|a| a.lane == *l && a.start < start + dur && a.end() > start)
                } else {
                    !self.items.iter().any(|i| i.lane == *l && i.start < start + dur && i.end() > start)
                }
            })
            .unwrap_or(0)
    }

    /// Primeira faixa de efeitos (de vídeo ou de som) livre em [start, start+dur).
    pub fn free_fx_lane(&self, start: f64, dur: f64, sound: bool) -> u32 {
        (0..64).find(|l| !self.effects.iter().any(|e| e.kind.is_sound() == sound && e.lane == *l && e.start < start + dur - 1e-6 && e.end() > start + 1e-6)).unwrap_or(0)
    }

    /// As marcas de batida na linha do tempo, na ordem, e se cada uma é um tempo forte. `only` = só as desta mídia.
    pub fn beat_marks(&self, only: Option<u64>) -> Vec<(f64, bool)> {
        let mut v = Vec::new();
        for b in self.beats.iter().filter(|b| only.is_none_or(|m| m == b.media)) {
            let marks = b.marks();
            let mut put = |at: f64, a: f64, z: f64, speed: f64| {
                v.extend(marks.iter().filter(|(t, _)| *t >= a - 1e-3 && *t <= z + 1e-3).map(|(t, s)| (at + (t - a) / speed, *s)));
            };
            for x in self.audio.iter().filter(|x| x.media == b.media && x.volume > 0.0) {
                put(x.start, x.src_in, x.src_out, 1.0);
            }
            for (s, c) in self.starts().iter().zip(&self.main).filter(|(_, c)| c.media == b.media && !c.mute) {
                put(*s, c.src_in, c.src_out, c.speed);
            }
        }
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-3);
        v
    }

    /// Divide o vídeo em cada marca. Devolve quantos cortes fez.
    pub fn split_on_beats(&mut self, marks: &[f64]) -> usize {
        let fps = self.fps.max(1.0) as f64;
        marks.iter().filter(|t| self.split((**t * fps).round() / fps).is_some()).count()
    }

    /// Leva cada corte do vídeo para a marca mais perto, aumentando ou diminuindo o fim de cada clipe. A música e as marcas
    /// ficam onde estão. `src_max(mídia)` = quanto o arquivo tem (0 = sem limite, imagem). Devolve quantos cortes andaram.
    pub fn fit_to_beats(&mut self, marks: &[f64], src_max: impl Fn(u64) -> f64) -> usize {
        let fps = self.fps.max(1.0) as f64;
        let audio = self.audio.clone();
        let mut moved = 0;
        for i in 0..self.main.len() {
            let (start, c) = (self.starts()[i], self.main[i].clone());
            // o corte de uma transição fica no meio dela
            let half = if i + 1 < self.main.len() { self.trans_len(i + 1) / 2.0 } else { 0.0 };
            let end = start + c.len() - half;
            let top = src_max(c.media);
            let longest = if top > 0.0 { start + (top - c.src_in) / c.speed - half } else { f64::MAX };
            let Some(to) = marks.iter().map(|t| (t * fps).round() / fps).filter(|t| *t > start + 0.2 + half && *t <= longest + 1e-6).min_by(|a, b| (a - end).abs().total_cmp(&(b - end).abs())) else { continue };
            // o último clipe passa das marcas: fica como está
            if marks.last().is_some_and(|l| end > l + 2.0) || (to - end).abs() < 0.5 / fps {
                continue;
            }
            self.trim_clip(c.id, false, to - end, top);
            moved += 1;
        }
        self.audio = audio;
        moved
    }

    /// Arruma as faixas de efeitos depois de mexer: ninguém fica em cima de outro (o bloco `moved` fica onde foi posto) nem
    /// sobra faixa vazia no meio.
    pub fn settle_fx(&mut self, moved: u64) {
        self.settle_kind(moved, false);
        self.settle_kind(moved, true);
    }

    fn settle_kind(&mut self, moved: u64, sound: bool) {
        let mut order: Vec<usize> = (0..self.effects.len()).filter(|i| self.effects[*i].kind.is_sound() == sound).collect();
        order.sort_by(|a, b| {
            let (x, y) = (&self.effects[*a], &self.effects[*b]);
            (x.id != moved, x.lane).cmp(&(y.id != moved, y.lane)).then(x.start.total_cmp(&y.start))
        });
        let mut done: Vec<(u32, f64, f64)> = Vec::new();
        for i in order {
            let e = &mut self.effects[i];
            let free = |l: u32| !done.iter().any(|(dl, a, b)| *dl == l && *a < e.end() - 1e-6 && *b > e.start + 1e-6);
            if !free(e.lane) {
                e.lane = (0..64).find(|l| free(*l)).unwrap_or(0);
            }
            done.push((e.lane, e.start, e.end()));
        }
        let mut used: Vec<u32> = self.effects.iter().filter(|e| e.kind.is_sound() == sound).map(|e| e.lane).collect();
        used.sort();
        used.dedup();
        for e in self.effects.iter_mut().filter(|e| e.kind.is_sound() == sound) {
            e.lane = used.iter().position(|l| *l == e.lane).unwrap_or(0) as u32;
        }
    }

    /// Pontos onde os cortes "grudam" ao arrastar: começos e fins de tudo e os marcadores.
    pub fn snap_points(&self, except: Option<u64>) -> Vec<f64> {
        let mut v = vec![0.0];
        let starts = self.starts();
        // aparando um clipe: as pontas dele (e o vizinho encostado nelas) andam junto, não servem de apoio
        let own = starts.iter().zip(&self.main).find(|(_, c)| Some(c.id) == except).map(|(s, c)| (*s, s + c.len()));
        for (s, c) in starts.iter().zip(&self.main) {
            v.extend([*s, s + c.len()].into_iter().filter(|t| own.is_none_or(|(a, b)| (t - a).abs() > 1e-6 && (t - b).abs() > 1e-6)));
        }
        for i in self.items.iter().filter(|i| Some(i.id) != except) {
            v.push(i.start);
            v.push(i.end());
        }
        for e in self.effects.iter().filter(|e| Some(e.id) != except) {
            v.extend([e.start, e.end()]);
        }
        for a in self.audio.iter().filter(|a| Some(a.id) != except) {
            v.push(a.start);
            v.push(a.end());
        }
        for m in self.markers.iter().filter(|m| Some(m.id) != except) {
            v.push(m.t);
            if let Some(e) = m.end {
                v.push(e);
            }
        }
        v
    }

    /// Tempo da linha do tempo de um tempo do arquivo no clipe `i`.
    pub fn timeline_of(&self, i: usize, src: f64) -> f64 {
        let c = &self.main[i];
        self.starts()[i] + (src - c.src_in) / c.speed
    }

    /// Só o trecho [a, b) (exportar um trecho marcado).
    pub fn slice(&self, a: f64, b: f64) -> Project {
        let mut p = self.clone();
        let end = p.duration();
        if b < end {
            p.remove_tail(b);
        }
        if a > 0.0 {
            p.remove_range_all(0.0, a);
        }
        p
    }

    fn remove_tail(&mut self, b: f64) {
        for _ in 0..4 {
            self.split(b);
            let starts = self.starts();
            let keep: Vec<bool> = starts.iter().map(|s| *s < b - 0.01).collect();
            let mut k = keep.iter();
            self.main.retain(|_| *k.next().unwrap());
            // o último pedaço ficou curto para a transição dele: a sobreposição encolhe e o fim passaria de `b`;
            // a transição passa a ter o tamanho do que sobra depois do clipe anterior
            let n = self.main.len();
            if n < 2 || self.main_end() <= b + 1e-3 || self.main[n - 1].transition.is_none() {
                break;
            }
            let st = self.starts();
            let prev_end = st[n - 2] + self.main[n - 2].len();
            let r = b - prev_end;
            if r <= 1e-3 {
                self.main.pop();
                continue;
            }
            let last = &mut self.main[n - 1];
            last.src_out = last.src_in + 2.0 * r * last.speed;
            if let Some(t) = &mut last.transition {
                t.dur = r;
            }
            break;
        }
        self.items.retain(|i| i.start < b);
        for i in &mut self.items {
            i.dur = i.dur.min(b - i.start);
        }
        // um efeito cortado continua com a duração dele: passar do fim não aparece, e o andamento não muda
        self.effects.retain(|e| e.start < b);
        self.audio.retain(|a| a.start < b);
        for a in &mut self.audio {
            a.src_out = a.src_out.min(a.src_in + (b - a.start));
        }
    }

    fn remove_range_all(&mut self, a: f64, b: f64) {
        let len = b - a;
        self.split(b);
        let starts = self.starts();
        let ids: Vec<u64> = self.main.iter().zip(&starts).filter(|(_, s)| **s < b - 0.01).map(|(c, _)| c.id).collect();
        self.main.retain(|c| !ids.contains(&c.id));
        if let Some(f) = self.main.first_mut() {
            f.transition = None;
        }
        self.items.retain(|i| i.end() > b);
        for i in &mut self.items {
            if i.start < b {
                let cut = b - i.start;
                i.dur -= cut;
                if let Visual::Video { src_in, .. } = &mut i.visual {
                    *src_in += cut;
                }
                i.start = b;
            }
            i.start -= len;
        }
        // pode começar antes do zero: assim um efeito pela metade continua de onde estava
        self.effects.retain(|e| e.end() > b);
        for e in &mut self.effects {
            e.start -= len;
        }
        self.audio.retain(|x| x.end() > b);
        for x in &mut self.audio {
            if x.start < b {
                x.src_in += b - x.start;
                x.start = b;
            }
            x.start -= len;
        }
        self.markers.retain(|m| m.t >= b);
        for m in &mut self.markers {
            m.t -= len;
            m.end = m.end.map(|e| e - len);
        }
    }

    // ---------------------------------------------------------- arquivo

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    pub fn load(path: &Path) -> Result<Project, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        Project::from_json(&text)
    }

    pub fn from_json(text: &str) -> Result<Project, String> {
        let mut p: Project = serde_json::from_str(text).map_err(|e| format!("projeto inválido: {e}"))?;
        p.width = p.width.clamp(16, 7680) & !1;
        p.height = p.height.clamp(16, 7680) & !1;
        p.fps = if p.fps > 0.0 { p.fps.clamp(1.0, 120.0) } else { 30.0 };
        for e in &mut p.effects {
            e.strength = e.strength.clamp(0.0, 1.0);
            e.dur = e.dur.max(0.05);
        }
        for c in &mut p.main {
            c.speed = c.speed.clamp(0.1, 16.0);
            c.keys.sort_by(|a, b| a.t.total_cmp(&b.t));
        }
        p.fix_next_id();
        Ok(p)
    }
}

// ------------------------------------------------------------------ desfazer

/// Histórico de cópias do projeto (Ctrl+Z / Ctrl+Y).
#[derive(Default)]
pub struct History {
    past: Vec<Project>,
    future: Vec<Project>,
}

impl History {
    /// Guarda o estado antes de uma mudança.
    pub fn push(&mut self, before: &Project) {
        if self.past.last() == Some(before) {
            return;
        }
        self.past.push(before.clone());
        if self.past.len() > 300 {
            self.past.remove(0);
        }
        self.future.clear();
    }
    pub fn undo(&mut self, cur: &mut Project) -> bool {
        let Some(p) = self.past.pop() else { return false };
        self.future.push(std::mem::replace(cur, p));
        true
    }
    pub fn redo(&mut self, cur: &mut Project) -> bool {
        let Some(p) = self.future.pop() else { return false };
        self.past.push(std::mem::replace(cur, p));
        true
    }
    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }
    pub fn clear(&mut self) {
        self.past.clear();
        self.future.clear();
    }
}

// ------------------------------------------------------------------ pastas

pub fn dir() -> PathBuf {
    crate::tools::app_dir().join("editor_video")
}
pub fn templates_dir() -> PathBuf {
    dir().join("modelos")
}
pub fn recovery_path() -> PathBuf {
    dir().join("recuperar.cvid")
}

/// Os modelos salvos (nome, arquivo), em ordem alfabética.
pub fn templates() -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(templates_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == EXT))
        .map(|p| (p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), p))
        .collect();
    v.sort();
    v
}

/// Texto novo no estilo de título (fonte do sistema, branco com contorno).
pub fn new_text_layer(text: &str, size: f32) -> photo::Layer {
    let content = photo::Content::Text {
        text: text.to_string(),
        font: "Segoe UI".into(),
        size,
        bold: true,
        fill: photo::Fill::Solid([255, 255, 255, 255]),
        align: photo::TextAlign::Center,
        spacing: 1.0,
        accent: None,
        spans: Vec::new(),
    };
    let mut l = photo::Layer::new(0, "Texto", content, 0.0, 0.0, 800.0, size * 1.3);
    l.outline = Some(photo::Outline { color: [0, 0, 0, 255], width: size * 0.06 });
    l.shadow = Some(photo::Shadow { color: [0, 0, 0, 140], dx: 0.0, dy: size * 0.04, blur: size * 0.08 });
    l
}

/// Estilos prontos de texto: (nome, tamanho relativo à altura, preenchimento, destaque, contorno, sombra, fundo?).
pub fn text_presets() -> Vec<(&'static str, photo::TextStyle)> {
    let st = |name: &str, fill: [u8; 4], accent: Option<[u8; 4]>, outline: Option<f32>, shadow: bool, glow: Option<[u8; 4]>| photo::TextStyle {
        name: name.into(),
        font: "Segoe UI".into(),
        bold: true,
        fill: photo::Fill::Solid(fill),
        accent,
        spacing: 1.0,
        size: 100.0,
        outline: outline.map(|w| photo::Outline { color: [0, 0, 0, 255], width: w }),
        shadow: shadow.then_some(photo::Shadow { color: [0, 0, 0, 150], dx: 0.0, dy: 4.0, blur: 8.0 }),
        glow: glow.map(|c| photo::Glow { color: c, size: 14.0 }),
    };
    vec![
        ("Título", st("Título", [255, 255, 255, 255], None, Some(6.0), true, None)),
        ("Destaque amarelo", st("Destaque amarelo", [255, 255, 255, 255], Some([255, 214, 0, 255]), Some(6.0), true, None)),
        ("Legenda", st("Legenda", [255, 255, 255, 255], Some([255, 214, 0, 255]), Some(8.0), false, None)),
        ("Neon", st("Neon", [255, 255, 255, 255], None, None, false, Some([0, 190, 255, 200]))),
        ("Simples", st("Simples", [255, 255, 255, 255], None, None, true, None)),
        ("Escuro", st("Escuro", [20, 20, 20, 255], None, None, false, None)),
    ]
}
