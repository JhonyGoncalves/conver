//! Efeitos e transições do editor de vídeo. Tudo é desenhado aqui, quadro a quadro, em RGBA: a prévia e a exportação
//! chamam as mesmas funções (`apply` e `transition`), e por isso o que aparece na tela é o que sai no arquivo. Todas as
//! medidas são proporções do quadro, para dar o mesmo resultado em qualquer tamanho.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::vedit::TransKind;
use crate::vplay::Frame;

// ------------------------------------------------------------------ o modelo

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FxKind {
    ZoomRapido,
    ZoomLento,
    Tremida,
    Batida,
    CameraNaMao,
    Lupa,
    EscurecerResto,
    DesfocarArea,
    Seta,
    Circulo,
    MarcaTexto,
    Vinheta,
    Granulado,
    Brilho,
    VazamentoLuz,
    Desfoque,
    BarrasCinema,
    FalhaDigital,
    SeparacaoCores,
    Vhs,
    TvAntiga,
    // de som
    Eco,
    Salao,
    Caverna,
    Abafado,
    DebaixoDagua,
    VozGrave,
    VozFina,
    Robo,
    Telefone,
    RadioAntigo,
    Megafone,
}

/// O que se aponta na prévia.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aim {
    Nada,
    /// Um ponto (onde aproximar).
    Ponto,
    /// Uma área: centro, largura e altura.
    Area,
    /// Da cauda até a ponta.
    Seta,
}

pub const GROUPS: [(&str, &[FxKind]); 4] = [
    ("Movimento", &[FxKind::ZoomRapido, FxKind::ZoomLento, FxKind::Tremida, FxKind::Batida, FxKind::CameraNaMao]),
    ("Destaque", &[FxKind::Lupa, FxKind::EscurecerResto, FxKind::DesfocarArea, FxKind::Seta, FxKind::Circulo, FxKind::MarcaTexto]),
    ("Clima e luz", &[FxKind::Vinheta, FxKind::Granulado, FxKind::Brilho, FxKind::VazamentoLuz, FxKind::Desfoque, FxKind::BarrasCinema]),
    ("Glitch e retrô", &[FxKind::FalhaDigital, FxKind::SeparacaoCores, FxKind::Vhs, FxKind::TvAntiga]),
];

/// Os efeitos de som (o áudio é feito pelo ffmpeg, em `vexport::sound_fx`).
pub const SOUNDS: [(&str, &[FxKind]); 3] = [
    ("Voz", &[FxKind::VozGrave, FxKind::VozFina, FxKind::Robo]),
    ("Ambiente", &[FxKind::Eco, FxKind::Salao, FxKind::Caverna, FxKind::Abafado, FxKind::DebaixoDagua]),
    ("Aparelho", &[FxKind::Telefone, FxKind::RadioAntigo, FxKind::Megafone]),
];

impl FxKind {
    pub fn all() -> impl Iterator<Item = FxKind> {
        GROUPS.iter().chain(SOUNDS.iter()).flat_map(|g| g.1.iter().copied())
    }
    pub fn is_sound(self) -> bool {
        SOUNDS.iter().any(|g| g.1.contains(&self))
    }
    /// Ícone do cartão (só os de som: os de vídeo mostram o quadro).
    pub fn icon(self) -> &'static str {
        match self {
            FxKind::Eco => "eco",
            FxKind::Salao => "salao",
            FxKind::Caverna => "caverna",
            FxKind::Abafado => "porta",
            FxKind::DebaixoDagua => "agua",
            FxKind::VozGrave => "voz_grave",
            FxKind::VozFina => "voz_fina",
            FxKind::Robo => "robo",
            FxKind::Telefone => "telefone",
            FxKind::RadioAntigo => "radio",
            FxKind::Megafone => "megafone",
            _ => "efeitos",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            FxKind::ZoomRapido => "Zoom rápido",
            FxKind::ZoomLento => "Zoom lento",
            FxKind::Tremida => "Tremida",
            FxKind::Batida => "Batida",
            FxKind::CameraNaMao => "Câmera na mão",
            FxKind::Lupa => "Lupa",
            FxKind::EscurecerResto => "Escurecer o resto",
            FxKind::DesfocarArea => "Desfocar uma área",
            FxKind::Seta => "Seta",
            FxKind::Circulo => "Círculo",
            FxKind::MarcaTexto => "Marca-texto",
            FxKind::Vinheta => "Vinheta",
            FxKind::Granulado => "Granulado",
            FxKind::Brilho => "Brilho",
            FxKind::VazamentoLuz => "Vazamento de luz",
            FxKind::Desfoque => "Desfoque",
            FxKind::BarrasCinema => "Barras de cinema",
            FxKind::FalhaDigital => "Falha digital",
            FxKind::SeparacaoCores => "Separação de cores",
            FxKind::Vhs => "VHS",
            FxKind::TvAntiga => "TV antiga",
            FxKind::Eco => "Eco",
            FxKind::Salao => "Salão",
            FxKind::Caverna => "Caverna",
            FxKind::Abafado => "Abafado",
            FxKind::DebaixoDagua => "Debaixo d'água",
            FxKind::VozGrave => "Voz grave",
            FxKind::VozFina => "Voz fina",
            FxKind::Robo => "Robô",
            FxKind::Telefone => "Telefone",
            FxKind::RadioAntigo => "Rádio antigo",
            FxKind::Megafone => "Megafone",
        }
    }
    /// Nome para os agentes (`video_compose`).
    pub fn id(self) -> &'static str {
        match self {
            FxKind::ZoomRapido => "punch_zoom",
            FxKind::ZoomLento => "slow_zoom",
            FxKind::Tremida => "shake",
            FxKind::Batida => "beat",
            FxKind::CameraNaMao => "handheld",
            FxKind::Lupa => "magnifier",
            FxKind::EscurecerResto => "spotlight",
            FxKind::DesfocarArea => "blur_area",
            FxKind::Seta => "arrow",
            FxKind::Circulo => "circle",
            FxKind::MarcaTexto => "highlighter",
            FxKind::Vinheta => "vignette",
            FxKind::Granulado => "grain",
            FxKind::Brilho => "glow",
            FxKind::VazamentoLuz => "light_leak",
            FxKind::Desfoque => "blur",
            FxKind::BarrasCinema => "cinema_bars",
            FxKind::FalhaDigital => "glitch",
            FxKind::SeparacaoCores => "rgb_split",
            FxKind::Vhs => "vhs",
            FxKind::TvAntiga => "old_tv",
            FxKind::Eco => "echo",
            FxKind::Salao => "hall",
            FxKind::Caverna => "cave",
            FxKind::Abafado => "muffled",
            FxKind::DebaixoDagua => "underwater",
            FxKind::VozGrave => "deep_voice",
            FxKind::VozFina => "high_voice",
            FxKind::Robo => "robot",
            FxKind::Telefone => "phone",
            FxKind::RadioAntigo => "old_radio",
            FxKind::Megafone => "megaphone",
        }
    }
    pub fn aim(self) -> Aim {
        match self {
            FxKind::ZoomRapido | FxKind::ZoomLento => Aim::Ponto,
            FxKind::Lupa | FxKind::EscurecerResto | FxKind::DesfocarArea | FxKind::Circulo | FxKind::MarcaTexto => Aim::Area,
            FxKind::Seta => Aim::Seta,
            _ => Aim::Nada,
        }
    }
    /// Nome do controle principal.
    pub fn strength_label(self) -> &'static str {
        match self {
            FxKind::ZoomRapido | FxKind::ZoomLento | FxKind::Lupa => "Zoom",
            FxKind::Seta | FxKind::Circulo => "Grossura",
            FxKind::BarrasCinema => "Altura",
            FxKind::VozGrave | FxKind::VozFina => "Tom",
            _ => "Força",
        }
    }
    pub fn has_color(self) -> bool {
        matches!(self, FxKind::Seta | FxKind::Circulo | FxKind::MarcaTexto)
    }
    /// As duas opções do efeito, quando ele tem (`Effect::alt` = a segunda).
    pub fn options(self) -> Option<(&'static str, &'static str)> {
        match self {
            FxKind::ZoomLento => Some(("Aproximar", "Afastar")),
            FxKind::EscurecerResto | FxKind::DesfocarArea => Some(("Redonda", "Retangular")),
            k if k.is_sound() => Some(("Voz do vídeo", "Todo o som")),
            _ => None,
        }
    }
    fn group(self) -> usize {
        GROUPS.iter().position(|g| g.1.contains(&self)).unwrap_or(0)
    }
}

// ------------------------------------------------------------------ ajustes de cada efeito

/// Um ajuste próprio de um efeito. Com `options`, o valor é o número da opção.
#[derive(Debug)]
pub struct Param {
    pub id: &'static str,
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    pub def: f32,
    pub unit: &'static str,
    pub options: &'static [&'static str],
}

const fn num(id: &'static str, label: &'static str, min: f32, max: f32, def: f32, unit: &'static str) -> Param {
    Param { id, label, min, max, def, unit, options: &[] }
}
const fn pct(id: &'static str, label: &'static str, max: f32, def: f32) -> Param {
    num(id, label, 0.0, max, def, " %")
}
const fn pick(id: &'static str, label: &'static str, options: &'static [&'static str], def: f32) -> Param {
    Param { id, label, min: 0.0, max: options.len() as f32 - 1.0, def, unit: "", options }
}

const CURVES: &[&str] = &["Suave", "Linear", "Rápida", "Elástica"];
/// O jeito da entrada e da saída (todos os de vídeo).
static CURVE: Param = pick("curve", "Movimento", CURVES, 0.0);
static CURVE_FAST: Param = pick("curve", "Movimento", CURVES, 2.0);

/// Acabamento dos efeitos de som.
pub static SOUND_FINISH: [Param; 3] = [num("gain", "Volume", -18.0, 18.0, 0.0, " dB"), num("low", "Graves", -18.0, 18.0, 0.0, " dB"), num("high", "Agudos", -18.0, 18.0, 0.0, " dB")];

impl FxKind {
    /// Os ajustes próprios do efeito, na ordem do painel.
    pub fn params(self) -> &'static [Param] {
        macro_rules! list {
            ($($p:expr),* $(,)?) => {{
                static L: &[Param] = &[$($p),*];
                L
            }};
        }
        match self {
            FxKind::ZoomRapido => list![num("max", "Zoom máximo", 1.2, 5.0, 2.0, "×"), num("rotate", "Inclinar", -45.0, 45.0, 0.0, "°"), pct("blur", "Borrão", 100.0, 0.0)],
            FxKind::ZoomLento => list![num("max", "Zoom máximo", 1.1, 4.0, 1.8, "×"), num("rotate", "Inclinar", -45.0, 45.0, 0.0, "°"), pick("pace", "Ritmo", &["Constante", "Suave", "Acelera", "Desacelera"], 0.0)],
            FxKind::Tremida => list![num("speed", "Velocidade", 10.0, 250.0, 100.0, " %"), pct("horizontal", "De lado", 200.0, 100.0), pct("vertical", "Para cima", 200.0, 100.0), pct("rotate", "Giro", 400.0, 100.0), pct("blur", "Borrão", 100.0, 0.0)],
            FxKind::Batida => list![num("offset", "Atraso", -1.0, 1.0, 0.0, " s"), num("fall", "Rapidez", 1.5, 20.0, 6.0, ""), num("rotate", "Inclinar", 0.0, 12.0, 0.0, "°"), pct("flash", "Clarão", 100.0, 0.0), pct("blur", "Borrão", 100.0, 0.0)],
            FxKind::CameraNaMao => list![num("speed", "Velocidade", 10.0, 400.0, 100.0, " %"), pct("horizontal", "De lado", 200.0, 100.0), pct("vertical", "Para cima", 200.0, 100.0), pct("rotate", "Giro", 400.0, 100.0), pct("breath", "Respiração", 200.0, 0.0)],
            FxKind::Lupa => list![pct("border", "Borda", 400.0, 100.0), pct("shadow", "Sombra", 200.0, 100.0), pct("dim", "Escurecer fora", 100.0, 0.0)],
            FxKind::EscurecerResto => list![pct("feather", "Suavidade", 200.0, 50.0), num("corner", "Cantos", 0.0, 200.0, 25.0, " %"), pct("blur", "Desfocar fora", 100.0, 0.0), pct("gray", "Tirar a cor", 100.0, 0.0), pct("border", "Contorno", 100.0, 0.0)],
            FxKind::DesfocarArea => list![pick("style", "Tipo", &["Desfoque", "Mosaico", "Tarja"], 0.0), pick("where", "Onde", &["Dentro", "Fora"], 0.0), pct("feather", "Suavidade", 200.0, 25.0), num("corner", "Cantos", 0.0, 200.0, 25.0, " %")],
            FxKind::Seta => list![pick("style", "Traço", &["Contínuo", "Tracejado"], 0.0), num("head", "Ponta", 40.0, 250.0, 100.0, " %"), num("bend", "Curvar", -100.0, 100.0, 0.0, " %"), pct("outline", "Contorno", 100.0, 0.0), pct("shadow", "Sombra", 200.0, 100.0), pct("pulse", "Pulsar", 200.0, 0.0)],
            FxKind::Circulo => list![pick("shape", "Forma", &["Oval", "Retângulo"], 0.0), pick("style", "Traço", &["Contínuo", "Tracejado"], 0.0), num("turns", "Voltas", 1.0, 4.0, 1.0, ""), pct("hand", "À mão livre", 100.0, 0.0), pct("fill", "Preencher", 100.0, 0.0), pct("outline", "Contorno", 100.0, 0.0), pct("shadow", "Sombra", 200.0, 100.0), pct("pulse", "Pulsar", 200.0, 0.0)],
            FxKind::MarcaTexto => list![pick("mode", "Tipo", &["Marcar", "Sublinhar", "Riscar"], 0.0), num("lines", "Linhas", 1.0, 10.0, 1.0, ""), pct("rough", "Irregular", 100.0, 0.0), num("corner", "Cantos", 0.0, 200.0, 25.0, " %")],
            FxKind::Vinheta => list![pct("size", "Tamanho", 100.0, 50.0), pct("feather", "Suavidade", 150.0, 67.0), pct("round", "Arredondar", 100.0, 0.0)],
            FxKind::Granulado => list![num("size", "Tamanho", 100.0, 800.0, 100.0, " %"), num("speed", "Velocidade", 1.0, 30.0, 24.0, " qps"), pct("color", "Colorido", 100.0, 0.0)],
            FxKind::Brilho => list![pct("from", "A partir de", 100.0, 50.0), num("size", "Espalhar", 20.0, 400.0, 100.0, " %")],
            FxKind::VazamentoLuz => list![pick("palette", "Cores", &["Quente", "Rosa", "Azul", "Mistura"], 0.0), pick("side", "Lado", &["Os dois", "Esquerda", "Direita"], 0.0), num("size", "Tamanho", 30.0, 300.0, 100.0, " %"), num("speed", "Velocidade", 0.0, 500.0, 100.0, " %")],
            FxKind::Desfoque => list![pick("style", "Tipo", &["Suave", "Movimento", "Zoom", "Giro"], 0.0), num("angle", "Direção", 0.0, 180.0, 0.0, "°")],
            FxKind::BarrasCinema => list![pick("side", "Onde", &["Em cima e embaixo", "Dos lados"], 0.0)],
            FxKind::FalhaDigital => list![num("speed", "Velocidade", 1.0, 30.0, 14.0, " /s"), pct("move", "Deslocar", 300.0, 100.0), pct("split", "Separar cores", 400.0, 100.0), pct("blocks", "Blocos", 600.0, 100.0), pct("lines", "Linhas", 400.0, 100.0)],
            FxKind::SeparacaoCores => list![pick("colors", "Cores", &["Vermelho e azul", "Verde e rosa"], 0.0), num("angle", "Direção", 0.0, 359.0, 0.0, "°"), pct("edge", "Só nas bordas", 200.0, 100.0), pct("shake", "Tremor", 300.0, 35.0)],
            FxKind::Vhs => list![pct("color", "Cor borrada", 300.0, 100.0), pct("noise", "Chuvisco", 400.0, 100.0), pct("lines", "Linhas", 400.0, 100.0), pct("jitter", "Tremor", 600.0, 100.0), pct("band", "Faixa de ruído", 200.0, 100.0), num("speed", "Velocidade", 0.0, 400.0, 100.0, " %")],
            FxKind::TvAntiga => list![pick("tone", "Tom", &["Cinza", "Sépia", "Verde", "Azulado"], 0.0), pct("bw", "Tirar a cor", 100.0, 100.0), pct("bend", "Curvatura", 300.0, 100.0), pct("lines", "Linhas", 300.0, 100.0), pct("noise", "Chuvisco", 400.0, 100.0), pct("flicker", "Piscar", 400.0, 100.0), pct("shade", "Sombra", 160.0, 100.0)],
            // de som
            FxKind::VozGrave | FxKind::VozFina => list![pick("timbre", "Timbre", &["Muda junto", "Natural"], 0.0), pct("mix", "Mistura", 100.0, 100.0)],
            FxKind::Robo => list![pick("tone", "Zumbido", &["Agudo", "Médio", "Grave"], 1.0), pct("metal", "Metálico", 100.0, 0.0)],
            FxKind::Eco => list![num("time", "Intervalo", 60.0, 1200.0, 310.0, " ms"), num("repeats", "Repetições", 1.0, 12.0, 6.0, ""), pick("side", "Lados", &["No centro", "Alternados"], 0.0), num("cut", "Brilho", 800.0, 14000.0, 4800.0, " Hz"), pct("dry", "Voz original", 100.0, 100.0)],
            FxKind::Salao => list![num("size", "Duração", 0.3, 8.0, 1.7, " s"), num("pre", "Distância", 0.0, 200.0, 18.0, " ms"), pct("damp", "Abafar", 95.0, 55.0), pct("dry", "Voz original", 100.0, 100.0)],
            FxKind::Caverna => list![num("size", "Duração", 0.3, 8.0, 3.4, " s"), num("pre", "Distância", 0.0, 200.0, 45.0, " ms"), pct("damp", "Abafar", 95.0, 80.0), pct("dry", "Voz original", 100.0, 100.0)],
            FxKind::Abafado => list![pct("room", "Sala ao lado", 100.0, 0.0), pct("mix", "Mistura", 100.0, 100.0)],
            FxKind::DebaixoDagua => list![num("speed", "Ondulação", 0.2, 8.0, 1.6, " Hz"), pct("depth", "Profundidade", 250.0, 100.0), pct("echo", "Eco", 200.0, 100.0), pct("mix", "Mistura", 100.0, 100.0)],
            FxKind::Telefone => list![pct("drive", "Distorção", 300.0, 100.0), pct("noise", "Chiado", 200.0, 0.0), pct("drop", "Falhas", 100.0, 0.0), pct("mix", "Mistura", 100.0, 100.0)],
            FxKind::RadioAntigo => list![pct("drive", "Distorção", 300.0, 100.0), pct("noise", "Chiado", 300.0, 100.0), pct("fade", "Oscilação", 400.0, 100.0), pct("drop", "Falhas", 100.0, 0.0), pct("mix", "Mistura", 100.0, 100.0)],
            FxKind::Megafone => list![pct("drive", "Distorção", 300.0, 100.0), pct("echo", "Eco da rua", 250.0, 100.0), pct("noise", "Chiado", 200.0, 0.0), pct("mix", "Mistura", 100.0, 100.0)],
        }
    }

    /// O ajuste do jeito da entrada e da saída (os de som só surgem e somem).
    pub fn curve_param(self) -> Option<&'static Param> {
        match self {
            k if k.is_sound() => None,
            FxKind::ZoomRapido | FxKind::Seta => Some(&CURVE_FAST),
            _ => Some(&CURVE),
        }
    }

    /// Todos os ajustes, com os comuns.
    pub fn all_params(self) -> impl Iterator<Item = &'static Param> {
        let finish: &'static [Param] = if self.is_sound() { &SOUND_FINISH } else { &[] };
        self.params().iter().chain(self.curve_param()).chain(finish)
    }

    /// A cor dos efeitos em que ela é um ajuste a mais.
    pub fn default_tint(self) -> Option<[u8; 3]> {
        match self {
            FxKind::Lupa | FxKind::Brilho => Some([255; 3]),
            FxKind::EscurecerResto | FxKind::DesfocarArea | FxKind::Vinheta | FxKind::BarrasCinema => Some([0; 3]),
            _ => None,
        }
    }
}

/// O andamento de uma entrada (0 a 1) conforme o jeito escolhido.
fn shape(curve: u32, u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    match curve {
        1 => u,
        2 => 1.0 - (1.0 - u).powi(4),
        // passa um pouco do ponto e volta
        3 => 1.0 + 2.9 * (u - 1.0).powi(3) + 1.9 * (u - 1.0).powi(2),
        _ => sm(u),
    }
}

impl Effect {
    /// O valor de um ajuste (o padrão, se não foi mexido).
    pub fn v(&self, id: &str) -> f32 {
        self.adjust.get(id).copied().unwrap_or_else(|| self.kind.all_params().find(|p| p.id == id).map_or(0.0, |p| p.def))
    }
    pub fn has(&self, id: &str) -> bool {
        self.kind.all_params().any(|p| p.id == id)
    }
    /// Muda um ajuste; de volta ao padrão, ele sai da lista.
    pub fn set(&mut self, p: &Param, v: f32) {
        let v = if p.options.is_empty() { v.clamp(p.min, p.max) } else { v.round().clamp(p.min, p.max) };
        if (v - p.def).abs() < 1e-4 {
            self.adjust.remove(p.id);
        } else {
            self.adjust.insert(p.id.to_string(), v);
        }
    }
    /// Um ajuste que não vale com os outros como estão (o painel não mostra).
    pub fn hidden(&self, id: &str) -> bool {
        match (self.kind, id) {
            (FxKind::EscurecerResto | FxKind::DesfocarArea, "corner") => !self.alt,
            (FxKind::Desfoque, "angle") => self.v("style") as u32 != 1,
            _ => false,
        }
    }
    pub fn tint(&self) -> [u8; 3] {
        self.tint.or(self.kind.default_tint()).unwrap_or(self.color)
    }
    /// A cor é um ajuste agora? (na área desfocada, só com a tarja)
    pub fn shows_color(&self) -> bool {
        self.kind.has_color() || (self.kind.default_tint().is_some() && (self.kind != FxKind::DesfocarArea || self.v("style") as u32 == 2))
    }
    /// Volta os ajustes ao que eram quando o efeito entrou (o lugar, o tempo e a área ficam).
    pub fn reset(&mut self) {
        let d = Effect::new(self.kind, self.start);
        self.adjust.clear();
        (self.tint, self.color, self.strength, self.ease_in, self.ease_out, self.bpm) = (None, d.color, d.strength, d.ease_in, d.ease_out, d.bpm);
    }
    /// Os ajustes estão como vieram?
    pub fn untouched(&self) -> bool {
        let mut d = self.clone();
        d.reset();
        d == *self
    }
    fn curve(&self) -> u32 {
        self.v("curve") as u32
    }
    /// Quanto do efeito aparece em `t` (a entrada e a saída).
    fn env(&self, t: f64) -> f32 {
        let (a, b) = self.sides(t);
        shape(self.curve(), a.min(b))
    }
    /// Quanto tempo o som continua depois do bloco (o eco que vai sumindo).
    pub fn tail(&self) -> f64 {
        match self.kind {
            FxKind::Eco => (self.v("time") * self.v("repeats").round() / 1000.0) as f64 + 0.2,
            FxKind::Salao | FxKind::Caverna => (self.v("size") + self.v("pre") / 1000.0) as f64 + 0.05,
            FxKind::Megafone => 0.3,
            FxKind::Abafado => 0.5,
            _ => 0.1,
        }
    }
}

fn bpm() -> f32 {
    120.0
}

/// Um bloco da faixa de efeitos.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub id: u64,
    #[serde(default)]
    pub lane: u32,
    pub start: f64,
    pub dur: f64,
    pub kind: FxKind,
    /// De 0 a 1.
    pub strength: f32,
    /// Entrada e saída suaves, em segundos.
    #[serde(default)]
    pub ease_in: f64,
    #[serde(default)]
    pub ease_out: f64,
    /// Ponto, centro da área ou ponta da seta (0 a 1 da tela).
    pub x: f32,
    pub y: f32,
    /// Tamanho da área (0 a 1 da tela) ou, na seta, de onde ela vem em relação à ponta.
    pub w: f32,
    pub h: f32,
    #[serde(default)]
    pub color: [u8; 3],
    #[serde(default)]
    pub alt: bool,
    /// Batidas por minuto (só na Batida).
    #[serde(default = "bpm")]
    pub bpm: f32,
    /// Ajustes próprios do efeito que foram mexidos (veja `FxKind::params`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub adjust: std::collections::BTreeMap<String, f32>,
    /// Cor nos efeitos em que ela é um ajuste a mais (veja `default_tint`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<[u8; 3]>,
}

impl Effect {
    /// Um efeito pronto para usar, com os valores de sempre.
    pub fn new(kind: FxKind, start: f64) -> Effect {
        use FxKind::*;
        let (dur, strength, ease_in, ease_out) = match kind {
            ZoomRapido => (1.5, 0.4, 0.2, 0.25),
            ZoomLento => (4.0, 0.35, 0.4, 0.4),
            Tremida => (0.6, 0.5, 0.0, 0.3),
            Batida => (4.0, 0.5, 0.0, 0.0),
            CameraNaMao => (5.0, 0.5, 0.5, 0.5),
            Lupa => (3.0, 0.5, 0.3, 0.25),
            EscurecerResto => (3.0, 0.75, 0.35, 0.35),
            DesfocarArea => (4.0, 0.6, 0.0, 0.0),
            Seta => (3.0, 0.4, 0.35, 0.25),
            Circulo => (3.0, 0.4, 0.5, 0.25),
            MarcaTexto => (3.0, 0.8, 0.5, 0.25),
            Vinheta => (5.0, 0.5, 0.3, 0.3),
            Granulado => (5.0, 0.4, 0.0, 0.0),
            Brilho => (4.0, 0.5, 0.4, 0.4),
            VazamentoLuz => (3.0, 0.7, 0.6, 0.6),
            Desfoque => (2.0, 0.5, 0.3, 0.3),
            BarrasCinema => (5.0, 0.5, 0.5, 0.5),
            FalhaDigital => (0.8, 0.6, 0.0, 0.0),
            SeparacaoCores => (1.5, 0.5, 0.1, 0.3),
            Vhs => (5.0, 0.6, 0.0, 0.0),
            TvAntiga => (5.0, 0.6, 0.0, 0.0),
            VozGrave | VozFina => (4.0, 0.5, 0.0, 0.0),
            Robo => (4.0, 1.0, 0.0, 0.0),
            Eco | Salao | Caverna => (4.0, 0.5, 0.0, 0.0),
            Abafado | DebaixoDagua => (4.0, 0.6, 0.2, 0.2),
            Telefone | RadioAntigo | Megafone => (4.0, 0.6, 0.0, 0.0),
        };
        let (x, y, w, h) = match kind {
            Lupa => (0.5, 0.5, 0.0, 0.45),
            Seta => (0.5, 0.45, -0.2, 0.25),
            MarcaTexto => (0.5, 0.5, 0.4, 0.1),
            _ => (0.5, 0.5, 0.35, 0.4),
        };
        let color = if kind == MarcaTexto { [255, 226, 60] } else { [240, 48, 48] };
        Effect { id: 0, lane: 0, start, dur, kind, strength, ease_in, ease_out, x, y, w, h, color, alt: false, bpm: bpm(), adjust: Default::default(), tint: None }
    }

    pub fn end(&self) -> f64 {
        self.start + self.dur
    }

    /// Quanto da entrada já passou e quanto falta da saída, de 0 a 1 (1 e 1 no meio do bloco).
    fn sides(&self, t: f64) -> (f32, f32) {
        let l = t - self.start;
        let side = |v: f64, s: f64| {
            let s = s.min(self.dur / 2.0);
            if s <= 1e-3 { 1.0 } else { (v / s).clamp(0.0, 1.0) as f32 }
        };
        (side(l, self.ease_in), side(self.dur - l, self.ease_out))
    }

    /// Um momento em que o efeito aparece inteiro (para as miniaturas e para parar a prévia ao adicionar).
    pub fn best_time(&self) -> f64 {
        match self.kind {
            FxKind::ZoomLento => self.end() - self.ease_out.min(self.dur / 2.0) - 0.05,
            FxKind::Batida => self.start + 0.03,
            _ => self.start + self.dur / 2.0,
        }
    }

    /// Ampliação em `t` e o ponto que fica parado (para converter um clique na prévia num ponto do vídeo).
    pub fn zoom_at(&self, t: f64) -> f32 {
        let (a, b) = self.sides(t);
        match self.kind {
            FxKind::ZoomRapido => {
                let c = self.curve();
                1.0 + self.strength * (self.v("max") - 1.0) * shape(c, a) * shape(c, b)
            }
            FxKind::ZoomLento => {
                // anda o bloco todo; a ponta que não está no tamanho normal volta suave
                let side = if self.alt { self.ease_in } else { self.ease_out }.min(self.dur / 2.0);
                let run = (self.dur - side).max(1e-3);
                let l = t - self.start;
                let u = if self.alt { 1.0 - (l - side) / run } else { l / run }.clamp(0.0, 1.0) as f32;
                let u = match self.v("pace") as u32 {
                    1 => sm(u),
                    2 => u * u,
                    3 => 1.0 - (1.0 - u) * (1.0 - u),
                    _ => u,
                };
                1.0 + self.strength * (self.v("max") - 1.0) * u * shape(self.curve(), if self.alt { a } else { b })
            }
            _ => 1.0,
        }
    }
}

/// Os efeitos que aparecem em `t`, na ordem de desenhar: os de movimento mexem no vídeo, e o resto vai por cima.
pub fn active(list: &[Effect], t: f64) -> Vec<Effect> {
    let mut v: Vec<Effect> = list.iter().filter(|e| !e.kind.is_sound() && t >= e.start - 1e-6 && t < e.end() - 1e-6).cloned().collect();
    v.sort_by_key(|e| (e.kind.group(), e.lane));
    v
}

// ------------------------------------------------------------------ contas

type C = [f32; 3];

fn sm(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}
fn step(a: f32, b: f32, x: f32) -> f32 {
    sm((x - a) / (b - a))
}
fn mix(a: C, b: C, k: f32) -> C {
    [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k]
}
fn mul(a: C, k: f32) -> C {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn screen(a: C, b: C) -> C {
    let s = |a: f32, b: f32| 255.0 - (255.0 - a.min(255.0)) * (255.0 - b.min(255.0)) / 255.0;
    [s(a[0], b[0]), s(a[1], b[1]), s(a[2], b[2])]
}
fn lum(c: C) -> f32 {
    c[0] * 0.2126 + c[1] * 0.7152 + c[2] * 0.0722
}

/// Número "ao acaso" de 0 a 1, sempre o mesmo para as mesmas entradas.
fn hash(a: u32, b: u32, c: u32) -> f32 {
    let mut h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77) ^ c.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    h as f32 / u32::MAX as f32
}

/// Ruído suave no tempo, de -1 a 1.
fn wobble(seed: u32, x: f64) -> f32 {
    let i = x.floor();
    let f = sm((x - i) as f32);
    let v = |n: f64| hash(seed, n as i64 as u32, 7) * 2.0 - 1.0;
    v(i) + (v(i + 1.0) - v(i)) * f
}

#[inline]
fn get(img: &Frame, x: i32, y: i32) -> C {
    let x = x.clamp(0, img.w as i32 - 1) as usize;
    let y = y.clamp(0, img.h as i32 - 1) as usize;
    let i = (y * img.w as usize + x) * 4;
    [img.rgba[i] as f32, img.rgba[i + 1] as f32, img.rgba[i + 2] as f32]
}

/// Amostra bilinear em pixels (o centro do primeiro pixel é 0,5); fora do quadro, o pixel da borda.
#[inline]
fn sample(img: &Frame, x: f32, y: f32) -> C {
    let (x, y) = (x - 0.5, y - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (x0, y0) = (x0 as i32, y0 as i32);
    if fx < 1e-3 && fy < 1e-3 {
        return get(img, x0, y0);
    }
    let a = mix(get(img, x0, y0), get(img, x0 + 1, y0), fx);
    let b = mix(get(img, x0, y0 + 1), get(img, x0 + 1, y0 + 1), fx);
    mix(a, b, fy)
}

/// Como `sample`, com o quadro espelhado para fora das bordas.
fn mirror(img: &Frame, x: f32, y: f32) -> C {
    let m = |v: f32, n: f32| {
        if v >= 0.0 && v <= n {
            return v;
        }
        let r = v.rem_euclid(2.0 * n);
        if r > n { 2.0 * n - r } else { r }
    };
    sample(img, m(x, img.w as f32), m(y, img.h as f32))
}

/// Um quadro novo, com a cor de cada pixel dada por `f(x, y)` (centros dos pixels).
fn render(w: u32, h: u32, f: impl Fn(f32, f32) -> C + Sync) -> Frame {
    let mut rgba = vec![255u8; (w * h * 4) as usize];
    rgba.par_chunks_exact_mut(w as usize * 4).enumerate().for_each(|(y, row)| {
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let c = f(x as f32 + 0.5, y as f32 + 0.5);
            for k in 0..3 {
                px[k] = (c[k] + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    });
    Frame { w, h, rgba }
}

/// Muda cada pixel no lugar, só entre as linhas `y0` e `y1`.
fn recolor(img: &mut Frame, y0: f32, y1: f32, f: impl Fn(f32, f32, C) -> C + Sync) {
    let w = img.w as usize;
    img.rgba.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, row)| {
        let y = y as f32 + 0.5;
        if y < y0 || y > y1 {
            return;
        }
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let c = f(x as f32 + 0.5, y, [px[0] as f32, px[1] as f32, px[2] as f32]);
            for k in 0..3 {
                px[k] = (c[k] + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    });
}

/// Cópia desfocada e menor (um desfoque grande não precisa de todos os pixels).
struct Soft {
    img: Frame,
    kx: f32,
    ky: f32,
}

impl Soft {
    fn at(&self, x: f32, y: f32) -> C {
        sample(&self.img, x * self.kx, y * self.ky)
    }
}

fn blur(img: &Frame, sigma: f32) -> Soft {
    let mut f = 1u32;
    while sigma / f as f32 > 3.0 && img.w / (f * 2) > 8 && img.h / (f * 2) > 8 {
        f *= 2;
    }
    let (w, h) = (img.w.div_ceil(f), img.h.div_ceil(f));
    let (kx, ky) = (w as f32 / img.w as f32, h as f32 / img.h as f32);
    let small = if f == 1 {
        img.clone()
    } else {
        let n = f as i32;
        render(w, h, |x, y| {
            let (x0, y0) = ((x / kx) as i32 - n / 2, (y / ky) as i32 - n / 2);
            let mut s = [0.0f32; 3];
            for yy in 0..n {
                for xx in 0..n {
                    let c = get(img, x0 + xx, y0 + yy);
                    for k in 0..3 {
                        s[k] += c[k];
                    }
                }
            }
            mul(s, 1.0 / (n * n) as f32)
        })
    };
    let s = (sigma / f as f32).max(0.05);
    let r = (s * 2.5).ceil() as i32;
    let mut kern: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * s * s)).exp()).collect();
    let total: f32 = kern.iter().sum();
    kern.iter_mut().for_each(|k| *k /= total);
    let pass = |src: &Frame, dx: i32, dy: i32| {
        render(w, h, |x, y| {
            let mut c = [0.0f32; 3];
            for (i, k) in kern.iter().enumerate() {
                let o = i as i32 - r;
                let v = get(src, x as i32 + o * dx, y as i32 + o * dy);
                for j in 0..3 {
                    c[j] += v[j] * k;
                }
            }
            c
        })
    };
    let a = pass(&small, 1, 0);
    Soft { img: pass(&a, 0, 1), kx, ky }
}

/// Amplia em volta de (cx, cy), gira e desloca (pixels). As bordas espelham.
fn warp(img: &Frame, cx: f32, cy: f32, s: f32, rot: f32, dx: f32, dy: f32) -> Frame {
    if (s - 1.0).abs() < 1e-4 && rot.abs() < 1e-5 && dx.abs() < 0.02 && dy.abs() < 0.02 {
        return img.clone();
    }
    let (sn, cs) = (-rot).sin_cos();
    render(img.w, img.h, |x, y| {
        let (vx, vy) = ((x - cx - dx) / s, (y - cy - dy) / s);
        mirror(img, cx + vx * cs - vy * sn, cy + vx * sn + vy * cs)
    })
}

// distâncias com sinal (negativas dentro)

fn sd_ellipse(x: f32, y: f32, rx: f32, ry: f32) -> f32 {
    let k0 = ((x / rx).powi(2) + (y / ry).powi(2)).sqrt();
    let k1 = ((x / (rx * rx)).powi(2) + (y / (ry * ry)).powi(2)).sqrt();
    if k1 < 1e-9 { -rx.min(ry) } else { k0 * (k0 - 1.0) / k1 }
}
fn sd_box(x: f32, y: f32, rx: f32, ry: f32, round: f32) -> f32 {
    let r = round.min(rx).min(ry);
    let (qx, qy) = (x.abs() - rx + r, y.abs() - ry + r);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}
fn sd_segment(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (px, py, bx, by) = (p.0 - a.0, p.1 - a.1, b.0 - a.0, b.1 - a.1);
    let k = ((px * bx + py * by) / (bx * bx + by * by).max(1e-6)).clamp(0.0, 1.0);
    ((px - bx * k).powi(2) + (py - by * k).powi(2)).sqrt()
}
fn sd_triangle(p: (f32, f32), t: [(f32, f32); 3]) -> f32 {
    let d = sd_segment(p, t[0], t[1]).min(sd_segment(p, t[1], t[2])).min(sd_segment(p, t[2], t[0]));
    let side = |a: (f32, f32), b: (f32, f32)| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let s = [side(t[0], t[1]), side(t[1], t[2]), side(t[2], t[0])];
    if s.iter().all(|v| *v >= 0.0) || s.iter().all(|v| *v <= 0.0) { -d } else { d }
}

// ------------------------------------------------------------------ efeitos

/// Aplica os efeitos (já na ordem de `active`) no quadro.
pub fn apply(mut img: Frame, list: &[Effect], t: f64) -> Frame {
    for e in list {
        img = one(img, e, t);
    }
    img
}

/// Uma posição da câmera: o ponto que fica parado, a ampliação, o giro e o deslocamento (pixels).
#[derive(Clone, Copy)]
struct Cam {
    cx: f32,
    cy: f32,
    s: f32,
    rot: f32,
    dx: f32,
    dy: f32,
}

/// A média dos quadros entre duas posições da câmera: o borrão de quem se mexe com o obturador aberto.
fn sweep(img: &Frame, a: Cam, b: Cam) -> Frame {
    let diag = (img.w as f32).hypot(img.h as f32) / 2.0;
    // quanto o canto mais longe anda
    let len = (a.dx - b.dx).hypot(a.dy - b.dy) + (a.s - b.s).abs() * diag + (a.rot - b.rot).abs() * diag;
    if len < 1.5 {
        return warp(img, b.cx, b.cy, b.s, b.rot, b.dx, b.dy);
    }
    const PHASES: usize = 16;
    let taps = ((len / 5.0).ceil() as usize).clamp(3, 24);
    let table: Vec<[f32; 6]> = (0..taps * PHASES)
        .map(|n| {
            let u = ((n % taps) as f32 + (n / taps) as f32 / PHASES as f32) / taps as f32;
            let l = |x: f32, y: f32| x + (y - x) * u;
            let (sn, cs) = (-l(a.rot, b.rot)).sin_cos();
            let s = l(a.s, b.s).max(0.05);
            // destino → origem, já com as contas feitas
            let (cx, cy) = (b.cx, b.cy);
            let (ox, oy) = (cx + l(a.dx, b.dx), cy + l(a.dy, b.dy));
            let (c, d) = (cs / s, sn / s);
            [c, d, cx - ox * c + oy * d, cy - ox * d - oy * c, 0.0, 0.0]
        })
        .collect();
    render(img.w, img.h, |x, y| {
        let ph = (((52.982_918 * (0.067_110_56 * x + 0.005_837_15 * y).fract()).fract() * PHASES as f32) as usize).min(PHASES - 1);
        let mut s = [0.0f32; 3];
        for m in &table[ph * taps..(ph + 1) * taps] {
            let c = nearest(img, x * m[0] - y * m[1] + m[2], x * m[1] + y * m[0] + m[3]);
            s[0] += c[0];
            s[1] += c[1];
            s[2] += c[2];
        }
        mul(s, 1.0 / taps as f32)
    })
}

/// O pixel mais perto, espelhado fora das bordas.
#[inline]
fn nearest(f: &Frame, x: f32, y: f32) -> C {
    let m = |v: f32, n: f32| {
        let v = v.abs();
        let v = if v > n { (2.0 * n - v).abs() } else { v };
        if v > n { (v.rem_euclid(2.0 * n) - n).abs() } else { v }
    };
    let (x, y) = ((m(x, f.w as f32) as usize).min(f.w as usize - 1), (m(y, f.h as f32) as usize).min(f.h as usize - 1));
    let i = (y * f.w as usize + x) * 4;
    let p = &f.rgba[i..i + 3];
    [p[0] as f32, p[1] as f32, p[2] as f32]
}

/// Onde a câmera está em `t`, nos efeitos de movimento.
fn camera(e: &Effect, t: f64, w: f32, h: f32) -> Cam {
    let k = e.strength * e.env(t);
    let l = (t - e.start).max(0.0);
    let seed = e.id as u32;
    let mid = Cam { cx: w / 2.0, cy: h / 2.0, s: 1.0, rot: 0.0, dx: 0.0, dy: 0.0 };
    let deg = std::f32::consts::PI / 180.0;
    match e.kind {
        FxKind::ZoomRapido | FxKind::ZoomLento => {
            let s = e.zoom_at(t);
            let top = (e.strength * (e.v("max") - 1.0)).max(1e-3);
            Cam { cx: e.x * w, cy: e.y * h, s, rot: e.v("rotate") * deg * (s - 1.0) / top, ..mid }
        }
        FxKind::Tremida => {
            // a ampliação acompanha o tamanho da tremida, para a borda não aparecer
            let (v, hz, vt) = (e.v("speed") as f64 / 100.0, e.v("horizontal") / 100.0, e.v("vertical") / 100.0);
            let m = k * 0.05 * h;
            Cam { s: 1.0 + 2.2 * k * 0.05 * hz.max(vt), rot: wobble(seed + 2, l * 13.0 * v) * k * 0.02 * e.v("rotate") / 100.0, dx: wobble(seed, l * 17.0 * v) * m * hz, dy: wobble(seed + 1, l * 19.0 * v) * m * vt, ..mid }
        }
        FxKind::Batida => {
            let pulse = beat(e, t);
            // a inclinação troca de lado a cada batida
            let side = if ((l - e.v("offset") as f64) * e.bpm.max(1.0) as f64 / 60.0).floor() as i64 % 2 == 0 { 1.0 } else { -1.0 };
            Cam { s: 1.0 + k * 0.2 * pulse, rot: side * e.v("rotate") * deg * pulse * e.env(t), ..mid }
        }
        _ => {
            let (v, hz, vt) = (e.v("speed") as f64 / 100.0, e.v("horizontal") / 100.0, e.v("vertical") / 100.0);
            let m = k * 0.035 * h;
            let n = |s: u32, q: f64| wobble(seed + s, l * q * v) * 0.75 + wobble(seed + s + 9, l * q * v * 2.7) * 0.25;
            // respirar: a imagem chega perto e se afasta devagar
            let breath = (1.0 + (l * v * 1.5).sin() as f32) * 0.5 * e.v("breath") / 100.0 * 0.06 * k;
            Cam { s: 1.0 + 2.4 * k * 0.035 * hz.max(vt) + breath, rot: n(2, 0.6) * k * 0.018 * e.v("rotate") / 100.0, dx: n(0, 0.7) * m * hz, dy: n(1, 0.8) * m * vt, ..mid }
        }
    }
}

/// A força da batida em `t`: sobe num instante e volta devagar.
fn beat(e: &Effect, t: f64) -> f32 {
    let p = ((t - e.start - e.v("offset") as f64) * e.bpm.max(1.0) as f64 / 60.0).rem_euclid(1.0) as f32;
    if p < 0.06 { p / 0.06 } else { (-(p - 0.06) * e.v("fall")).exp() }
}

fn rgb(c: [u8; 3]) -> C {
    [c[0] as f32, c[1] as f32, c[2] as f32]
}

fn one(mut img: Frame, e: &Effect, t: f64) -> Frame {
    let (w, h) = (img.w as f32, img.h as f32);
    let (a, b) = e.sides(t);
    let k = e.strength * e.env(t);
    let l = t - e.start;
    let seed = e.id as u32;
    let (cx, cy) = (e.x * w, e.y * h);
    let (mut rx, mut ry) = ((e.w.abs() * w / 2.0).max(1.0), (e.h.abs() * h / 2.0).max(1.0));
    // um ajuste em % como número de 0 a 1
    let pc = |id: &str| e.v(id) / 100.0;
    let pi = std::f32::consts::PI;
    match e.kind {
        FxKind::ZoomRapido | FxKind::ZoomLento | FxKind::Tremida | FxKind::Batida | FxKind::CameraNaMao => {
            let now = camera(e, t, w, h);
            let q = if e.has("blur") { pc("blur") } else { 0.0 };
            let mut out = if q > 0.0 { sweep(&img, camera(e, (t - q as f64 * 0.07).max(e.start), w, h), now) } else { warp(&img, now.cx, now.cy, now.s, now.rot, now.dx, now.dy) };
            if e.kind == FxKind::Batida && e.v("flash") > 0.0 {
                let f = pc("flash") * beat(e, t) * e.env(t) * 0.8;
                recolor(&mut out, 0.0, h, |_, _, c| mix(c, [255.0; 3], f));
            }
            out
        }
        FxKind::Lupa => {
            let c = e.curve();
            let g = shape(c, a) * shape(c, b);
            let on = g.min(1.0);
            let r = ry * (0.3 + 0.7 * g);
            let zoom = 1.0 + (0.2 + 1.8 * e.strength) * g;
            let (ring, glow) = (0.007 * h * pc("border"), 0.03 * h);
            let (dark, dim, rc) = (0.45 * pc("shadow"), pc("dim") * 0.85 * on, rgb(e.tint()));
            let src = img.clone();
            let (y0, y1) = if dim > 0.0 { (0.0, h) } else { (cy - r - glow * 2.0, cy + r + glow * 2.0) };
            recolor(&mut img, y0, y1, |x, y, c| {
                let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r;
                let c = mul(c, 1.0 - dim);
                if d > glow {
                    return c;
                }
                let shade = mul(c, 1.0 - dark * on * (1.0 - (d / glow).max(0.0)).powi(2));
                let inside = sample(&src, cx + (x - cx) / zoom, cy + (y - cy) / zoom);
                let lens = if ring < 0.2 { inside } else { mix(rc, inside, step(-ring + 0.7, -ring - 0.7, d)) };
                mix(c, mix(shade, lens, step(0.7, -0.7, d)), on)
            });
            img
        }
        FxKind::EscurecerResto => {
            let soft = (0.10 * h * pc("feather")).max(0.8) * if e.alt { 0.25 } else { 1.0 };
            let (gray, border, col) = (pc("gray"), 0.02 * h * pc("border"), rgb(e.tint()));
            let round = 0.06 * h * pc("corner");
            let out = e.env(t).min(1.0);
            let bl = (pc("blur") * out > 0.005).then(|| blur(&img, pc("blur") * out * 0.04 * h));
            recolor(&mut img, 0.0, h, |x, y, c| {
                let d = if e.alt { sd_box(x - cx, y - cy, rx, ry, round) } else { sd_ellipse(x - cx, y - cy, rx, ry) };
                let f = step(-soft * 0.3, soft, d);
                let mut o = c;
                if f > 0.0 {
                    let mut r = bl.as_ref().map_or(c, |s| s.at(x, y));
                    r = mix(r, [lum(r); 3], gray * out);
                    o = mix(c, mix(r, col, k.min(1.0)), f);
                }
                if border > 0.3 { mix(o, [255.0; 3], out * step(0.8, -0.8, d.abs() - border / 2.0)) } else { o }
            });
            img
        }
        FxKind::DesfocarArea => {
            if k < 0.005 {
                return img;
            }
            let (style, outside) = (e.v("style") as u32, e.v("where") > 0.5);
            let edge = (0.048 * h * pc("feather")).max(0.8);
            let round = 0.048 * h * pc("corner");
            let cell = (k * 0.09 * h).max(2.0);
            let s = blur(&img, if style == 1 { cell * 0.35 } else { k * 0.05 * h });
            let col = rgb(e.tint());
            let (y0, y1) = if outside { (0.0, h) } else { (cy - ry - edge, cy + ry + edge) };
            recolor(&mut img, y0, y1, |x, y, c| {
                let d = if e.alt { sd_box(x - cx, y - cy, rx, ry, round) } else { sd_ellipse(x - cx, y - cy, rx, ry) };
                let d = if outside { -d } else { d };
                if d > edge {
                    return c;
                }
                let o = match style {
                    // quadrados contados a partir do centro da área, para andarem com ela
                    1 => s.at(cx + (((x - cx) / cell).floor() + 0.5) * cell, cy + (((y - cy) / cell).floor() + 0.5) * cell),
                    2 => mix(c, col, (k * 1.7).min(1.0)),
                    _ => s.at(x, y),
                };
                mix(c, o, step(edge, -edge * 0.3, d))
            });
            img
        }
        FxKind::Seta => {
            let beat = 1.0 + 0.16 * pc("pulse") * (l as f32 * 7.0).sin();
            let th = (0.007 + 0.022 * e.strength) * h * beat;
            let tail = ((e.x + e.w) * w, (e.y + e.h) * h);
            let full = ((cx - tail.0).powi(2) + (cy - tail.1).powi(2)).sqrt().max(1.0);
            let dir = ((cx - tail.0) / full, (cy - tail.1) / full);
            // o corpo é uma curva (reta, sem curvatura) cortada em pedaços
            let bow = pc("bend") * full * 0.6;
            let mid = ((tail.0 + cx) / 2.0 - dir.1 * bow, (tail.1 + cy) / 2.0 + dir.0 * bow);
            let at = |u: f32| {
                let (p, q, r) = ((1.0 - u) * (1.0 - u), 2.0 * u * (1.0 - u), u * u);
                (tail.0 * p + mid.0 * q + cx * r, tail.1 * p + mid.1 * q + cy * r)
            };
            const N: usize = 18;
            let head = (th * 4.6 * pc("head")).min(full * 0.7);
            // cresce da cauda até a ponta
            let grown = (head + (full - head) * shape(e.curve(), a)) / full;
            let pts: Vec<(f32, f32)> = (0..=if bow.abs() < 1.0 { 1 } else { N }).map(|i| at(grown.min(1.15) * i as f32 / if bow.abs() < 1.0 { 1.0 } else { N as f32 })).collect();
            let mut acc = vec![0.0f32];
            for q in pts.windows(2) {
                acc.push(acc.last().unwrap() + (q[1].0 - q[0].0).hypot(q[1].1 - q[0].1));
            }
            let total = *acc.last().unwrap();
            let tip = *pts.last().unwrap();
            // a direção da ponta: de um pouco antes até ela
            let back = at((grown.min(1.15) - head / full).max(0.0));
            let dl = (tip.0 - back.0).hypot(tip.1 - back.1).max(1e-3);
            let td = ((tip.0 - back.0) / dl, (tip.1 - back.1) / dl);
            let neck = (tip.0 - td.0 * head, tip.1 - td.1 * head);
            let half = head * 0.52;
            let tri = [tip, (neck.0 - td.1 * half, neck.1 + td.0 * half), (neck.0 + td.1 * half, neck.1 - td.0 * half)];
            let stop = total - head * 0.9;
            let dash = if e.v("style") > 0.5 { th * 3.6 } else { 0.0 };
            let m = head + th * 2.0;
            let (y0, y1) = pts.iter().fold((f32::MAX, f32::MIN), |(p, q), v| (p.min(v.1), q.max(v.1)));
            let ink_ = Ink { color: e.color, alpha: sm(b) * (a * 5.0).min(1.0), shadow: pc("shadow"), outline: 0.012 * h * pc("outline"), size: 0.011 * h };
            ink(&mut img, y0 - m, y1 + m, ink_, |x, y| {
                let mut best = (f32::MAX, 0.0f32);
                for (i, q) in pts.windows(2).enumerate() {
                    let (px, py, bx, by) = (x - q[0].0, y - q[0].1, q[1].0 - q[0].0, q[1].1 - q[0].1);
                    let len = acc[i + 1] - acc[i];
                    let most = ((stop - acc[i]) / len.max(1e-3)).min(1.0);
                    if most <= 0.0 {
                        break;
                    }
                    let u = ((px * bx + py * by) / (bx * bx + by * by).max(1e-6)).clamp(0.0, most);
                    let d = (px - bx * u).hypot(py - by * u);
                    if d < best.0 {
                        best = (d, acc[i] + u * len);
                    }
                }
                let mut d = best.0 - th / 2.0;
                if dash > 0.0 {
                    d = d.max((best.1.rem_euclid(dash) - dash / 2.0).abs() - dash * 0.3);
                }
                d.min(sd_triangle((x, y), tri) - th * 0.16)
            });
            img
        }
        FxKind::Circulo => {
            let beat = 1.0 + 0.07 * pc("pulse") * (l as f32 * 7.0).sin();
            (rx, ry) = (rx * beat, ry * beat);
            let th = (0.004 + 0.013 * e.strength) * h;
            let tau = pi * 2.0;
            // desenhado como à mão: começa em cima e dá uma volta (ou mais)
            let turns = e.v("turns").round().max(1.0);
            let turn = shape(e.curve(), a).min(1.0) * (turns + 0.02);
            let (square, hand) = (e.v("shape") > 0.5, pc("hand"));
            let alpha = sm(b);
            let m = th + 0.02 * h + ry * hand * 0.2;
            let edge = |ang: f32| if square { 1.0 / ang.cos().abs().max(ang.sin().abs()).max(1e-3) } else { 1.0 };
            // cada volta treme do seu jeito
            let off = |lap: f32, v: f32| if hand <= 0.0 { 1.0 } else { 1.0 + hand * 0.13 * wobble(seed + 3 + lap as u32 * 17, (v * 5.0) as f64) * (v * 6.0).min((1.0 - v) * 6.0).min(1.0) + hand * 0.05 * (lap + v - turns / 2.0) };
            let at = |n: f32| {
                let (lap, v) = (n.floor().min(turns - 1.0), n - n.floor().min(turns - 1.0));
                let ang = -2.0 + v * tau;
                let q = edge(ang) * off(lap, v.min(1.0));
                (cx + ang.cos() * rx * q, cy + ang.sin() * ry * q)
            };
            let dash = if e.v("style") > 0.5 { (tau * (rx + ry) / 2.0 / (th * 4.0)).round().max(4.0) } else { 0.0 };
            let (p0, p1) = (at(0.0), at(turn.min(turns)));
            let fill = pc("fill") * alpha * sm(a);
            if fill > 0.0 {
                let col = rgb(e.color);
                recolor(&mut img, cy - ry - 1.0, cy + ry + 1.0, |x, y, c| {
                    let d = if square { sd_box(x - cx, y - cy, rx, ry, 0.0) } else { sd_ellipse(x - cx, y - cy, rx, ry) };
                    mix(c, col, fill * step(0.7, -0.7, d))
                });
            }
            let ink_ = Ink { color: e.color, alpha: if a > 0.0 { alpha } else { 0.0 }, shadow: pc("shadow"), outline: 0.012 * h * pc("outline"), size: 0.011 * h };
            ink(&mut img, cy - ry - m, cy + ry + m, ink_, |x, y| {
                let v = ((((y - cy) / ry).atan2((x - cx) / rx) + 2.0) / tau).rem_euclid(1.0);
                let cap = |p: (f32, f32)| (x - p.0).hypot(y - p.1) - th / 2.0;
                let mut d = cap(p0).min(cap(p1));
                let mut lap = 0.0;
                while lap < turns && (hand > 0.0 || lap < 1.0) {
                    if lap + v <= turn {
                        let q = off(lap, v);
                        let s = if square { sd_box(x - cx, y - cy, rx * q, ry * q, 0.0) } else { sd_ellipse(x - cx, y - cy, rx * q, ry * q) };
                        d = d.min(s.abs() - th / 2.0);
                    }
                    lap += 1.0;
                }
                if dash > 0.0 {
                    let period = tau * (rx + ry) / 2.0 / dash;
                    d = d.max(((v * dash).fract() - 0.5).abs() * period - period * 0.3);
                }
                d
            });
            img
        }
        FxKind::MarcaTexto => {
            let col = rgb(e.color);
            let on = e.strength * sm(b);
            let (mode, lines) = (e.v("mode") as u32, e.v("lines").round().max(1.0));
            let (rough, round) = (pc("rough") * 0.012 * h, 0.032 * h * pc("corner"));
            let top = cy - ry;
            let row = 2.0 * ry / lines;
            let go = shape(e.curve(), a).min(1.0) * lines;
            if go <= 0.0 {
                return img;
            }
            recolor(&mut img, top - rough - 1.0, cy + ry + rough + 1.0, |x, y, c| {
                // uma linha de cada vez, como quem marca
                let n = ((y - top) / row).floor().clamp(0.0, lines - 1.0);
                let p = (go - n).clamp(0.0, 1.0);
                let half = rx * p;
                if half < 0.5 {
                    return c;
                }
                let thick = row / 2.0 * if lines > 1.0 { 0.86 } else { 1.0 };
                let (mid, thick) = match mode {
                    1 => (top + (n + 0.93) * row - thick * 0.14, thick * 0.14),
                    2 => (top + (n + 0.5) * row, thick * 0.13),
                    _ => (top + (n + 0.5) * row, thick),
                };
                let j = if rough > 0.0 { rough * wobble(seed + n as u32, (x / h * 42.0) as f64) } else { 0.0 };
                let end = if rough > 0.0 { rough * 1.5 * wobble(seed + 50 + n as u32, (y / h * 60.0) as f64) } else { 0.0 };
                let d = sd_box(x - (cx - rx + half) - end * 0.5, y - mid - j, half, thick, round);
                if d > 0.7 {
                    return c;
                }
                let cover = on * step(0.7, -0.7, d);
                if mode > 0 {
                    return mix(c, col, cover);
                }
                // no claro, multiplica como tinta; no escuro, acende (senão não apareceria)
                let paper = lum(c) / 255.0;
                let inked = [c[0] * col[0] / 255.0, c[1] * col[1] / 255.0, c[2] * col[2] / 255.0];
                mix(c, mix(mix(c, col, 0.5), inked, sm(paper * 1.3)), cover)
            });
            img
        }
        FxKind::Vinheta => {
            let inner = 0.7 - 0.7 * pc("size");
            let (outer, col) = (inner + pc("feather").max(0.02), rgb(e.tint()));
            // redonda: a distância conta igual na largura e na altura
            let q = pc("round");
            let side = (w * h).sqrt();
            let (ax, ay) = (1.0 + q * (w / side - 1.0), 1.0 + q * (h / side - 1.0));
            recolor(&mut img, 0.0, h, |x, y, c| {
                let r = (((x / w * 2.0 - 1.0) * ax).powi(2) + ((y / h * 2.0 - 1.0) * ay).powi(2)).sqrt() / 1.414;
                mix(c, col, (k * 0.95 * step(inner, outer, r)).min(1.0))
            });
            img
        }
        FxKind::Granulado => {
            let (frame, cell) = ((l * e.v("speed") as f64) as u32 + seed, (h / 720.0 * pc("size")).max(1.0));
            let color = pc("color");
            recolor(&mut img, 0.0, h, |x, y, c| {
                let (gx, gy) = ((x / cell) as u32, (y / cell) as u32);
                let n = hash(gx, gy, frame) + hash(gx, gy, frame + 0x5000) - 1.0;
                // o grão de filme aparece mais nos meios-tons
                let m = lum(c) / 255.0;
                let q = k * 75.0 * (0.45 + 2.2 * m * (1.0 - m));
                if color <= 0.0 {
                    let v = n * q;
                    return [c[0] + v, c[1] + v, c[2] + v];
                }
                let z = |s: u32| n + (hash(gx, gy, frame + s) * 2.0 - 1.0 - n) * color;
                [c[0] + z(0x100) * q, c[1] + z(0x200) * q, c[2] + z(0x300) * q]
            });
            img
        }
        FxKind::Brilho => {
            if k < 0.005 {
                return img;
            }
            let lo = e.v("from") * 1.8;
            let col = rgb(e.tint());
            let tint = [col[0] / 255.0, col[1] / 255.0, col[2] / 255.0];
            let mut hot = img.clone();
            recolor(&mut hot, 0.0, h, |_, _, c| mul(c, step(lo, lo + 135.0, lum(c))));
            let s = blur(&hot, 0.035 * h * pc("size"));
            recolor(&mut img, 0.0, h, |x, y, c| {
                let g = mul(s.at(x, y), k * 1.5);
                screen(c, [g[0] * tint[0], g[1] * tint[1], g[2] * tint[2]])
            });
            img
        }
        FxKind::VazamentoLuz => {
            // manchas que entram pelas bordas e passeiam devagar
            let v = e.v("speed") as f64 / 100.0;
            let fall = 10.0 / pc("size").max(0.1).powi(2);
            let cols: [C; 3] = [
                [[255.0, 120.0, 40.0], [255.0, 60.0, 70.0], [255.0, 190.0, 90.0]],
                [[255.0, 70.0, 150.0], [190.0, 80.0, 255.0], [255.0, 150.0, 190.0]],
                [[50.0, 130.0, 255.0], [60.0, 220.0, 230.0], [140.0, 170.0, 255.0]],
                [[255.0, 90.0, 60.0], [60.0, 120.0, 255.0], [90.0, 230.0, 120.0]],
            ][(e.v("palette") as usize).min(3)];
            let side = match e.v("side") as u32 {
                1 => [0.02, 0.05, 0.1],
                2 => [0.98, 0.95, 0.9],
                _ => [0.02, 0.98, 0.1],
            };
            let blob = |n: u32| {
                let bx = side[n as usize - 1] + wobble(seed + n, l * 0.5 * v) * 0.28;
                let by = 0.5 + wobble(seed + n + 20, l * 0.4 * v) * 0.55;
                let on = 0.75 + 0.25 * wobble(seed + n + 40, l * 2.2 * v);
                (bx, by, on, cols[n as usize - 1])
            };
            let blobs = [blob(1), blob(2), blob(3)];
            recolor(&mut img, 0.0, h, |x, y, c| {
                let (u, v) = (x / w, y / h);
                let mut o = c;
                for (bx, by, on, col) in blobs {
                    let d = ((u - bx) * 1.5).powi(2) + ((v - by) * 0.75).powi(2);
                    o = screen(o, mul(col, (k * on * (-d * fall).exp()).clamp(0.0, 1.0)));
                }
                o
            });
            img
        }
        FxKind::Desfoque => {
            if k < 0.005 {
                return img;
            }
            let mid = Cam { cx: w / 2.0, cy: h / 2.0, s: 1.0, rot: 0.0, dx: 0.0, dy: 0.0 };
            match e.v("style") as u32 {
                1 => {
                    let (sn, cs) = (e.v("angle") / 180.0 * pi).sin_cos();
                    let r = k * 0.11 * h;
                    sweep(&img, Cam { dx: -cs * r, dy: sn * r, ..mid }, Cam { dx: cs * r, dy: -sn * r, ..mid })
                }
                2 => sweep(&img, mid, Cam { s: 1.0 + k * 0.4, ..mid }),
                3 => sweep(&img, Cam { rot: -k * 0.16, ..mid }, Cam { rot: k * 0.16, ..mid }),
                _ => {
                    let s = blur(&img, k * 0.045 * h);
                    render(img.w, img.h, |x, y| s.at(x, y))
                }
            }
        }
        FxKind::BarrasCinema => {
            let side = e.v("side") > 0.5;
            let full = if side { w } else { h };
            let bar = k * 0.24 * full;
            let col = rgb(e.tint());
            recolor(&mut img, 0.0, h, |x, y, c| {
                let p = if side { x } else { y };
                mix(col, c, (p.min(full - p) - bar + 0.5).clamp(0.0, 1.0))
            });
            img
        }
        FxKind::FalhaDigital => {
            let tick = (l * e.v("speed") as f64) as u32 + seed * 31;
            glitch(&img, None, 0.0, k, tick, [pc("move"), pc("split"), pc("blocks"), pc("lines")])
        }
        FxKind::SeparacaoCores => {
            let src = img.clone();
            let d = k * 0.022 * h * (1.0 + pc("shake") * wobble(seed, l * 6.0));
            let (sn, cs) = (e.v("angle") / 180.0 * pi).sin_cos();
            let (lens, green) = (pc("edge"), e.v("colors") > 0.5);
            recolor(&mut img, 0.0, h, |x, y, c| {
                // cresce para as bordas, como numa lente
                let r = 0.5 + ((x / w - 0.5).powi(2) + (y / h - 0.5).powi(2)).sqrt();
                let q = d * (0.9 + (r - 0.9) * lens);
                let (ox, oy) = (q * cs, -q * sn);
                let (m, p) = (sample(&src, x - ox, y - oy), sample(&src, x + ox, y + oy));
                if green { [p[0], m[1], p[2]] } else { [m[0], c[1], p[2]] }
            });
            img
        }
        FxKind::Vhs => {
            let frame = (l * 24.0) as u32 + seed;
            // a faixa de ruído que sobe pela tela
            let band = (1.15 - (l * 0.22 * pc("speed") as f64).fract() as f32 * 1.3) * h;
            let line = h / 240.0;
            let (jitter, color, noise, scanline, strip) = (pc("jitter"), pc("color"), pc("noise"), pc("lines"), pc("band"));
            let src = &img;
            render(img.w, img.h, |x, y| {
                let row = (y / line) as u32;
                let near = (1.0 - ((y - band) / (0.045 * h)).abs()).max(0.0) * strip;
                let bottom = step(0.955 * h, 0.965 * h, y) * strip;
                let jit = (hash(row, frame, 3) - 0.5) * (0.0025 * jitter + 0.07 * near + 0.05 * bottom) + wobble(seed, l * 2.0 + (y / h * 5.0) as f64) * 0.0018 * jitter;
                let sx = x + jit * k * h;
                let c = sample(src, sx, y);
                // a cor sai do lugar e borra de lado, e o brilho fica
                let o = 0.011 * h * k * color;
                let (r, b) = (sample(src, sx - o * 1.6, y), sample(src, sx + o, y));
                let chroma = mix(mix(r, b, 0.5), sample(src, sx - o * 0.5, y), 0.34);
                let (l0, l1) = (lum(c), lum(chroma));
                let col = [l0 + (chroma[0] - l1) * 0.8 + (r[0] - c[0]) * 0.3, l0 + (chroma[1] - l1) * 0.8, l0 + (chroma[2] - l1) * 0.8 + (b[2] - c[2]) * 0.3];
                let mut o = mix(c, col, k.min(1.0));
                o = mix(o, [o[0] * 0.9 + 16.0, o[1] * 0.88 + 14.0, o[2] * 0.9 + 20.0], k);
                let n = (hash((x / line) as u32, row, frame) - 0.5) * k * (26.0 * noise + 170.0 * near + 60.0 * bottom);
                let scan = 1.0 - 0.10 * scanline * k * (0.5 + 0.5 * (y / line * pi).cos());
                [(o[0] + n) * scan, (o[1] + n) * scan, (o[2] + n) * scan]
            })
        }
        FxKind::TvAntiga => {
            let frame = (l * 24.0) as u32 + seed;
            let flick = 1.0 + (hash(frame, 1, 2) - 0.5) * 0.10 * k * pc("flicker");
            let roll = (l * 0.35).fract() as f32;
            let bend = 0.10 * k * pc("bend");
            let (bw, linesq, noise, dark) = (pc("bw"), pc("lines") * ((h / 180.0 - 1.0) / 1.5).clamp(0.0, 1.0), pc("noise"), pc("shade"));
            // (numa imagem pequena as linhas não cabem e virariam ondas)
            let tone: C = [[0.94, 1.02, 0.97], [1.12, 0.98, 0.76], [0.62, 1.18, 0.66], [0.80, 0.98, 1.22]][(e.v("tone") as usize).min(3)];
            let src = &img;
            render(img.w, img.h, |x, y| {
                let (u, v) = (x / w * 2.0 - 1.0, y / h * 2.0 - 1.0);
                let (u2, v2) = (u * (1.0 + bend * v * v), v * (1.0 + bend * u * u));
                let (sx, sy) = ((u2 + 1.0) / 2.0 * w, (v2 + 1.0) / 2.0 * h);
                // canto arredondado do tubo
                let d = sd_box(u2, v2, 1.0, 1.0, bend + 1e-3);
                let edge = 1.0 - (1.0 - step(0.012, -0.02, d)) * (bend * 60.0).min(1.0);
                let c = sample(src, sx, sy);
                let g = lum(c);
                let gray = mix(c, [g; 3], (k * 1.35).min(1.0) * bw.min(1.0));
                let mut o = mix(c, [gray[0] * tone[0], gray[1] * tone[1], gray[2] * tone[2]], (k * 1.35).min(1.0));
                let q = 1.0 + 0.25 * k;
                o = [(o[0] - 128.0) * q + 128.0, (o[1] - 128.0) * q + 128.0, (o[2] - 128.0) * q + 128.0];
                let lines = 1.0 - (0.30 * k * linesq).min(0.9) * (0.5 + 0.5 * (sy / h * 180.0 * pi * 2.0).cos());
                let bar = 1.0 + 0.16 * k * pc("flicker") * (1.0 - ((v * 0.5 + 0.5 - roll).rem_euclid(1.0) * 5.0).min(1.0));
                let n = (hash((x * 480.0 / h) as u32, (y * 480.0 / h) as u32, frame) - 0.5) * 46.0 * k * noise;
                let r = (u * u + v * v).sqrt() / 1.414;
                let shade = 1.0 - (0.6 * k * dark).min(1.0) * step(0.45, 1.05, r);
                let q = lines * bar * flick * shade * edge;
                [(o[0] + n) * q, (o[1] + n) * q, (o[2] + n) * q]
            })
        }
        // os de som não mexem na imagem
        _ => img,
    }
}

/// Como uma forma é pintada: cor, opacidade, sombra (0 a 2), contorno em volta (pixels) e o tamanho da sombra.
#[derive(Clone, Copy)]
struct Ink {
    color: [u8; 3],
    alpha: f32,
    shadow: f32,
    outline: f32,
    size: f32,
}

/// Pinta uma forma (distância com sinal), com uma sombra embaixo e um contorno, para aparecer em qualquer fundo.
fn ink(img: &mut Frame, y0: f32, y1: f32, k: Ink, d: impl Fn(f32, f32) -> f32 + Sync) {
    if k.alpha <= 0.0 {
        return;
    }
    let col = rgb(k.color);
    // o contorno contrasta com a cor
    let edge = if lum(col) > 110.0 { [16.0; 3] } else { [255.0; 3] };
    let size = k.size + k.outline;
    recolor(img, y0 - size, y1 + size * 2.0, |x, y, c| {
        let v = d(x, y);
        if v > size * 2.0 {
            return c;
        }
        let mut o = c;
        if k.shadow > 0.0 {
            let s = d(x, y - k.size * 0.35) - k.outline;
            o = mul(c, 1.0 - (0.5 * k.shadow).min(0.95) * k.alpha * (1.0 - (s / k.size).clamp(0.0, 1.0)).powi(2));
        }
        if k.outline > 0.3 {
            o = mix(o, edge, k.alpha * step(0.75, -0.75, v - k.outline));
        }
        mix(o, col, k.alpha * step(0.75, -0.75, v))
    });
}

/// Faixas fora do lugar, cores separadas e blocos trocados. Com `other`, é a transição: em cada bloco o quadro novo
/// entra num momento diferente de `u`. O fim é quanto vale cada parte: deslocar, separar cores, blocos e linhas.
fn glitch(img: &Frame, other: Option<&Frame>, u: f32, k: f32, tick: u32, [mv, sp, bl, li]: [f32; 4]) -> Frame {
    let (w, h) = (img.w as f32, img.h as f32);
    // alguns instantes falham forte, outros quase nada
    let burst = if other.is_some() { 1.0 } else { [0.15, 1.0, 0.5, 0.85][(hash(tick, 5, 1) * 3.99) as usize] };
    let k = k * burst;
    // faixas de alturas diferentes
    let mut slices = Vec::new();
    let mut y = 0.0;
    let mut n = 0;
    while y < h {
        let hh = h * (0.015 + 0.12 * hash(tick, n, 11).powi(2));
        let moved = hash(tick, n, 12) < 0.30 + 0.45 * k;
        let off = if moved { (hash(tick, n, 13) - 0.5) * 0.34 * k * w * mv } else { 0.0 };
        let split = (0.004 + if moved { 0.022 * hash(tick, n, 14) } else { 0.0 }) * k * w * sp;
        slices.push((y, y + hh, off, split));
        y += hh;
        n += 1;
    }
    render(img.w, img.h, |x, y| {
        let i = slices.partition_point(|s| s.1 <= y).min(slices.len() - 1);
        let (_, _, off, split) = slices[i];
        let (bx, by) = ((x / w * 9.0) as u32, (y / h * 14.0) as u32);
        let src = match other {
            Some(b) if step(0.25, 0.75, u) > 0.02 + 0.96 * (hash(i as u32, tick / 2, 21) * 0.5 + hash(bx, by, 22) * 0.5) => b,
            _ => img,
        };
        let mut sx = x + off;
        if hash(bx, by, tick) > 1.0 - 0.05 * k * bl {
            sx += (hash(bx, by, tick + 1) - 0.5) * 0.5 * w;
        }
        let c = mirror(src, sx, y);
        let mut o = [mirror(src, sx - split, y)[0], c[1], mirror(src, sx + split, y)[2]];
        if hash(bx, i as u32, tick + 2) > 1.0 - 0.02 * k * bl {
            o = [o[1] * 1.2, o[2] * 0.5, o[0] * 1.3];
        }
        let line = if (y as u32 / ((h / 360.0).max(1.0) as u32 * 2)) % 2 == 0 { 1.0 } else { (1.0 - 0.18 * k * li).max(0.1) };
        mul(o, line)
    })
}

// ------------------------------------------------------------------ transições

/// Acelera e freia.
fn ease(u: f32, p: i32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    let k = 2f32.powi(p - 1);
    if u < 0.5 { k * u.powi(p) } else { 1.0 - k * (1.0 - u).powi(p) }
}

/// Os dois quadros de uma transição que anda. Com borrão, basta o pixel mais perto: a média suaviza.
struct Pair<'a> {
    fa: &'a Frame,
    fb: &'a Frame,
    w: f32,
    h: f32,
    near: bool,
}

impl Pair<'_> {
    #[inline]
    fn pick(&self, f: &Frame, x: f32, y: f32) -> C {
        if !self.near {
            return mirror(f, x, y);
        }
        nearest(f, x, y)
    }
    #[inline]
    fn a(&self, x: f32, y: f32) -> C {
        self.pick(self.fa, x, y)
    }
    #[inline]
    fn b(&self, x: f32, y: f32) -> C {
        self.pick(self.fb, x, y)
    }
    #[inline]
    fn both(&self, pa: (f32, f32), pb: (f32, f32), k: f32) -> C {
        if k <= 0.0 {
            self.a(pa.0, pa.1)
        } else if k >= 1.0 {
            self.b(pb.0, pb.1)
        } else {
            mix(self.a(pa.0, pa.1), self.b(pb.0, pb.1), k)
        }
    }
}

/// Os dois quadros ampliados em volta do meio (1 ÷ ampliação de cada um, e quanto do segundo).
fn zoomed(s: &Pair, (ia, ib, k): (f32, f32, f32), x: f32, y: f32) -> C {
    let (cx, cy) = (s.w / 2.0, s.h / 2.0);
    let at = |i: f32| (cx + (x - cx) * i, cy + (y - cy) * i);
    s.both(at(ia), at(ib), k)
}

/// Metade do tamanho, pela média.
fn half(f: &Frame) -> Frame {
    render(f.w.div_ceil(2), f.h.div_ceil(2), |x, y| {
        let (x, y) = (x as i32 * 2, y as i32 * 2);
        let (a, b) = (mix(get(f, x, y), get(f, x + 1, y), 0.5), mix(get(f, x, y + 1), get(f, x + 1, y + 1), 0.5));
        mix(a, b, 0.5)
    })
}

/// Uma transição que anda: `at` dá a imagem num instante `e` do movimento (com as contas de `prep`), e o borrão de
/// velocidade é a média dos instantes em que o "obturador" ficou aberto. `how`: potência da aceleração, obturador e
/// quantas larguras a imagem anda.
fn moving<P: Copy + Sync + Send>(a: &Frame, b: &Frame, u: f32, how: (i32, f32, f32), prep: impl Fn(f32) -> P, at: impl Fn(&Pair, P, f32, f32) -> C + Sync) -> Frame {
    let (p, shutter, reach) = how;
    let e = ease(u, p);
    let d = (ease(u + 0.01, p) - ease(u - 0.01, p)) / 0.02 * shutter;
    let len = d * reach * a.w as f32;
    // já borrado: metade do tamanho dá o mesmo resultado
    let small = len > 14.0 && a.h >= 300;
    let (ha, hb);
    let (fa, fb) = if small {
        (ha, hb) = (half(a), half(b));
        (&ha, &hb)
    } else {
        (a, b)
    };
    let k = if small { 2.0 } else { 1.0 };
    let taps = (len / k / 4.0).ceil().clamp(1.0, 28.0) as usize;
    let pair = Pair { fa, fb, w: fa.w as f32, h: fa.h as f32, near: taps > 3 };
    if taps == 1 {
        let q = prep(e);
        return render(fa.w, fa.h, |x, y| at(&pair, q, x, y));
    }
    // cada pixel começa num ponto diferente (16 fases), para não ver cópias
    const PHASES: usize = 16;
    let table: Vec<P> = (0..taps * PHASES).map(|n| prep((e + (((n % taps) as f32 + (n / taps) as f32 / PHASES as f32) / taps as f32 - 0.5) * d).clamp(0.0, 1.0))).collect();
    let out = render(fa.w, fa.h, |x, y| {
        let j = (52.982_918 * (0.067_110_56 * x + 0.005_837_15 * y).fract()).fract();
        let ph = ((j * PHASES as f32) as usize).min(PHASES - 1);
        let mut s = [0.0f32; 3];
        for q in &table[ph * taps..(ph + 1) * taps] {
            let c = at(&pair, *q, x, y);
            s[0] += c[0];
            s[1] += c[1];
            s[2] += c[2];
        }
        mul(s, 1.0 / taps as f32)
    });
    if small { render(a.w, a.h, |x, y| sample(&out, x / 2.0, y / 2.0)) } else { out }
}

/// O quadro da passagem de `a` (sai) para `b` (entra) em `u`, de 0 a 1. Os dois quadros têm o mesmo tamanho.
pub fn transition(kind: TransKind, a: &Frame, b: &Frame, u: f32) -> Frame {
    if u <= 0.0 {
        return a.clone();
    }
    if u >= 1.0 {
        return b.clone();
    }
    let (wi, hi) = (a.w, a.h);
    let (w, h) = (wi as f32, hi as f32);
    let pi = std::f32::consts::PI;
    let raw = |f: &Frame, x: f32, y: f32| get(f, x as i32, y as i32);
    match kind {
        TransKind::Dissolver => {
            let k = sm(u);
            render(wi, hi, |x, y| mix(raw(a, x, y), raw(b, x, y), k))
        }
        TransKind::Preto | TransKind::Flash => {
            let c = if kind == TransKind::Preto { [0.0; 3] } else { [255.0; 3] };
            let (f, k) = if u < 0.5 { (a, sm(u * 2.0)) } else { (b, sm(2.0 - u * 2.0)) };
            render(wi, hi, |x, y| mix(raw(f, x, y), c, k))
        }
        TransKind::Desfoque => {
            let k = step(0.2, 0.8, u);
            let m = render(wi, hi, |x, y| mix(raw(a, x, y), raw(b, x, y), k));
            let s = blur(&m, (pi * u).sin().powi(2) * 0.05 * h + 0.05);
            let on = (pi * u).sin().powi(2) * 12.0;
            render(wi, hi, |x, y| mix(raw(&m, x, y), s.at(x, y), on.min(1.0)))
        }
        TransKind::DeslizarEsquerda | TransKind::DeslizarDireita => {
            let left = kind == TransKind::DeslizarEsquerda;
            moving(a, b, u, (4, 0.02, 1.0), |e| e, |s, e, x, y| {
                // o que entra cobre o que sai, que recua um pouco, com uma sombra na borda
                let w = s.w;
                let qx = if left { x } else { w - x };
                let off = (1.0 - e) * w;
                let back = |v: f32| if left { v } else { w - v };
                if qx >= off {
                    s.b(back(qx - off), y)
                } else {
                    let d = (1.0 - (off - qx) / (0.06 * w)).max(0.0);
                    mul(s.a(back(qx + 0.25 * e * w), y), (1.0 - 0.25 * e) * (1.0 - 0.45 * e * d * d))
                }
            })
        }
        TransKind::Empurrar => moving(a, b, u, (4, 0.02, 1.0), |e| e, |s, e, x, y| {
            let v = x + e * s.w;
            if v < s.w { s.a(v, y) } else { s.b(v - s.w, y) }
        }),
        TransKind::Chicote => moving(a, b, u, (5, 0.022, 3.0), |e| e, |s, e, x, y| {
            // a câmera passa por quatro quadros: o que sai, os dois espelhados e o que entra
            let (w, v) = (s.w, x + e * 3.0 * s.w);
            if v < w {
                s.a(v, y)
            } else if v < 2.0 * w {
                s.a(2.0 * w - v, y)
            } else if v < 3.0 * w {
                s.b(3.0 * w - v, y)
            } else {
                s.b(v - 3.0 * w, y)
            }
        }),
        TransKind::Zoom => moving(a, b, u, (3, 0.012, 0.6), |e| (1.0 / (1.7 * e).exp2(), 1.0 / (0.4 * (1.0 - e)).exp2(), step(0.3, 0.7, e)), zoomed),
        TransKind::ZoomDesfoque => moving(a, b, u, (4, 0.05, 0.9), |e| (1.0 / (2.6 * e).exp2(), 1.0 / (-2.2 * (1.0 - e)).exp2(), step(0.42, 0.58, e)), zoomed),
        TransKind::Giro => {
            let prep = |e: f32| {
                let s = 1.0 + 0.5 * (pi * e).sin();
                let turn = |ang: f32| (ang.sin() / s, ang.cos() / s);
                (turn(-e * pi), turn((1.0 - e) * pi), step(0.46, 0.54, e))
            };
            moving(a, b, u, (4, 0.035, 1.6), prep, |s, (ta, tb, k), x, y| {
                let (cx, cy) = (s.w / 2.0, s.h / 2.0);
                let (vx, vy) = (x - cx, y - cy);
                let at = |(sn, cs): (f32, f32)| (cx + vx * cs - vy * sn, cy + vx * sn + vy * cs);
                let (pa, pb) = (at(ta), at(tb));
                s.both(pa, pb, k)
            })
        }
        TransKind::FlashLuz => {
            // a luz estoura, atravessa a tela e, quando baixa, é o outro clipe
            let g = ((pi * u).sin()).powi(3);
            let k = step(0.38, 0.62, u);
            let m = render(wi, hi, |x, y| mix(raw(a, x, y), raw(b, x, y), k));
            let s = blur(&m, 0.03 * h);
            let sweep = -0.2 + 1.4 * u;
            render(wi, hi, |x, y| {
                let c = mix(raw(&m, x, y), s.at(x, y), (g * 0.8).min(1.0));
                let c = mul(c, 1.0 + 0.7 * g);
                let d = (x / w - sweep) + (y / h - 0.5) * 0.25;
                let beam = (-(d * d) * 7.0).exp() * g.powf(0.6);
                let v = g * g * 55.0;
                screen([c[0] + v, c[1] + v * 0.9, c[2] + v * 0.72], mul([255.0, 178.0, 92.0], beam.min(1.0)))
            })
        }
        TransKind::Glitch => glitch(a, Some(b), u, (pi * u).sin(), (u * 11.0) as u32 + 3, [1.0; 4]),
    }
}

// ------------------------------------------------------------------ montar o quadro da prévia

/// Um clipe posto na tela: onde fica (frações da tela), os cantos da imagem de origem e, com o fundo desfocado, onde
/// fica a cópia ampliada.
#[derive(Clone)]
pub struct Placed {
    pub img: std::sync::Arc<Frame>,
    pub place: [f32; 4],
    pub uv: [[f32; 2]; 4],
    pub cover: Option<[f32; 4]>,
    pub alpha: f32,
}

impl PartialEq for Placed {
    fn eq(&self, o: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.img, &o.img) && self.place == o.place && self.uv == o.uv && self.cover == o.cover && self.alpha == o.alpha
    }
}

/// O quadro do projeto com um clipe (a prévia faz aqui o que o ffmpeg faz na exportação).
pub fn compose(s: &Placed, w: u32, h: u32, bg: [u8; 3]) -> Frame {
    let bg = [bg[0] as f32, bg[1] as f32, bg[2] as f32];
    let (wf, hf) = (w as f32, h as f32);
    let (iw, ih) = (s.img.w as f32, s.img.h as f32);
    let [p0, p1, _, p3] = s.uv;
    let at = |r: [f32; 4], x: f32, y: f32| {
        let (u, v) = ((x / wf - r[0]) / r[2], (y / hf - r[1]) / r[3]);
        if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
            return None;
        }
        // os cantos formam um retângulo (recorte, giros de 90° e espelhos)
        let sx = p0[0] + (p1[0] - p0[0]) * u + (p3[0] - p0[0]) * v;
        let sy = p0[1] + (p1[1] - p0[1]) * u + (p3[1] - p0[1]) * v;
        Some(sample(&s.img, sx * iw, sy * ih))
    };
    render(w, h, |x, y| {
        let c = at(s.place, x, y).or_else(|| s.cover.and_then(|r| at(r, x, y)).map(|c| mul(c, 0.47))).unwrap_or(bg);
        if s.alpha < 1.0 { mix(bg, c, s.alpha) } else { c }
    })
}
