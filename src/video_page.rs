//! Tela do editor de vídeo (layout "prévia em primeiro lugar"): barra de cima, barra lateral de gavetas (mídia,
//! texto, legendas, efeitos, transições, automático), a prévia no meio (textos e camadas se mexem
//! direto nela; com um clipe escolhido, arrastar e a roda enquadram), os ajustes do que está escolhido à direita e a
//! linha do tempo embaixo (faixa principal magnética, camadas por cima, áudio embaixo).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Align, Align2, Color32, CursorIcon, FontId, Key as K, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, Ui, pos2, vec2};

use crate::i18n::tr;
use crate::job::{Job, LogKind};
use crate::theme::{Palette, bold};
use crate::vedit::*;
use crate::vfx::{self, Aim, Effect, FxKind};
use crate::vmedia;
use crate::vplay::{Frame, Player, Want};
use crate::widgets;

/// O que foi copiado (Ctrl+C).
#[derive(Clone)]
enum Copied {
    Clip(Clip),
    Item(Item),
    Audio(AudioClip),
    Fx(Effect),
    /// Vários, com o tempo em que cada um estava.
    Many(Vec<(Copied, f64)>),
}

/// Faixas em que os blocos andam soltos (a principal é magnética).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Track {
    Item,
    Audio,
    Fx,
}

/// Um quadro da faixa principal pronto para desenhar: textura, onde fica no projeto, os cantos da textura (recorte,
/// giro e espelho) e, com o fundo desfocado, onde fica a cópia ampliada.
struct Shot {
    tex: TextureHandle,
    place: Rect,
    uv: [Pos2; 4],
    blur: Option<Rect>,
    /// Os pixels da textura, para os efeitos e as transições.
    px: Option<Arc<Frame>>,
}

/// O quadro com efeito ou transição que está na tela, para não refazer quando nada mudou.
struct FxShot {
    key: FxKey,
    tex: TextureHandle,
}

#[derive(PartialEq)]
struct FxKey {
    layers: Vec<vfx::Placed>,
    trans: Option<(TransKind, f32)>,
    fx: Vec<Effect>,
    t: f64,
    size: (u32, u32),
    bg: [u8; 3],
}

/// Cantos da textura (sup. esq., sup. dir., inf. dir., inf. esq. da tela) para o recorte, o giro e os espelhos do
/// clipe, na mesma ordem da exportação (recorte, giro, espelho na horizontal, na vertical).
fn corner_uvs(c: &Clip) -> [Pos2; 4] {
    let [l, t, r, b] = c.crop;
    let src = [pos2(l, t), pos2(1.0 - r, t), pos2(1.0 - r, 1.0 - b), pos2(l, 1.0 - b)];
    let shift = match c.rotate % 360 {
        90 => 3,
        180 => 2,
        270 => 1,
        _ => 0,
    };
    let mut d = [src[shift % 4], src[(shift + 1) % 4], src[(shift + 2) % 4], src[(shift + 3) % 4]];
    if c.flip_h {
        d = [d[1], d[0], d[3], d[2]];
    }
    if c.flip_v {
        d = [d[3], d[2], d[1], d[0]];
    }
    d
}

fn draw_quad(painter: &egui::Painter, tex: egui::TextureId, r: Rect, uv: [Pos2; 4], tint: Color32) {
    let mut mesh = egui::Mesh::with_texture(tex);
    for (pos, uv) in [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].into_iter().zip(uv) {
        mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: tint });
    }
    mesh.indices = vec![0, 1, 2, 0, 2, 3];
    painter.add(egui::Shape::mesh(mesh));
}

/// Nome das camadas de texto criadas por "Gerar legendas" (para a lista de legendas achá-las).
const CAPTION: &str = "Legenda";

/// Arquivos de legenda que o editor abre.
const SUBS: [&str; 5] = ["srt", "vtt", "ass", "ssa", "sub"];

/// Lê um arquivo de legenda: começo, fim (segundos) e texto. O que não é .srt nem .vtt o ffmpeg converte antes.
fn read_subs(f: &Path) -> Result<Vec<(f64, f64, String)>, String> {
    let bytes = if matches!(crate::tools::ext_lower(f).as_str(), "srt" | "vtt") {
        std::fs::read(f).map_err(|e| e.to_string())?
    } else {
        let ff = crate::tools::find_tool("ffmpeg").ok_or("ffmpeg não encontrado.")?;
        crate::tools::command(&ff).args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"]).arg(f).args(["-f", "srt", "-"]).output().map_err(|e| e.to_string())?.stdout
    };
    // arquivos antigos vêm em UTF-16 ou na codificação do Windows
    let text = match bytes.as_slice() {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        [0xFE, 0xFF, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        b => String::from_utf8(b.to_vec()).unwrap_or_else(|_| b.iter().map(|c| *c as char).collect()),
    };
    let mut v: Vec<(f64, f64, String)> = crate::captions::parse_subtitle(&text).into_iter().filter(|c| c.end > c.start).map(|c| (c.start, c.end, c.text)).collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(v)
}

fn caption_text(i: &Item) -> Option<String> {
    let Visual::Text(l) = &i.visual else { return None };
    match &l.content {
        crate::photo::Content::Text { text, .. } if !text.trim().is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// Tempo com centésimos, para digitar: `1:02.35`.
fn clock(t: f64) -> String {
    let c = (t.max(0.0) * 100.0).round() as u64;
    let (h, m, s, c) = (c / 360_000, c / 6000 % 60, c / 100 % 60, c % 100);
    if h > 0 { format!("{h}:{m:02}:{s:02}.{c:02}") } else { format!("{m}:{s:02}.{c:02}") }
}

fn parse_clock(s: &str) -> Option<f64> {
    s.trim().replace(',', ".").split(':').try_fold(0.0, |acc, p| p.trim().parse::<f64>().ok().map(|v| acc * 60.0 + v))
}


fn ib(ui: &mut Ui, g: char, tip: &str, on: bool) -> bool {
    // no toque, sem moldura (com a moldura dos botões de toque, a barra virava uma fila de quadrados grandes)
    let b = egui::Button::image(crate::ico::img(g, if widgets::touch() { 17.0 } else { 15.0 }));
    let b = if widgets::touch() { b.frame(false).min_size(vec2(34.0, 32.0)) } else { b.min_size(vec2(30.0, 28.0)) };
    ui.add_enabled(on, b).on_hover_text(tr(tip)).clicked()
}

fn fmt(t: f64) -> String {
    let t = t.max(0.0);
    let (h, m, s) = ((t / 3600.0) as u64, ((t / 60.0) as u64) % 60, t % 60.0);
    if h > 0 { format!("{h}:{m:02}:{:04.1}", s) } else { format!("{m:02}:{:04.1}", s) }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
enum Sel {
    #[default]
    Nada,
    Clip(u64),
    Item(u64),
    Audio(u64),
    Marker(u64),
    /// Um bloco da faixa de efeitos.
    Fx(u64),
    /// O corte antes deste clipe (o botão entre dois clipes).
    Cut(u64),
}

/// Depois de aceitar descartar as mudanças.
enum VThen {
    New(Option<Project>),
    Open(Vec<PathBuf>),
    Recover,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Drawer {
    Midia,
    Texto,
    Transcricao,
    Efeitos,
    Transicoes,
    Auto,
}

const DRAWERS: [(Drawer, &str, &str, &str); 6] = [
    (Drawer::Midia, "midia", "Mídia", "Mídia"),
    (Drawer::Texto, "texto", "Texto", "Texto"),
    (Drawer::Transcricao, "falas", "Legendas e transcrição", "Legendas"),
    (Drawer::Efeitos, "efeitos", "Efeitos", "Efeitos"),
    (Drawer::Transicoes, "transicoes", "Transições", "Transições"),
    (Drawer::Auto, "ia", "Automático", "Automático"),
];

#[derive(Clone, Copy, Debug)]
enum Drag {
    Seek,
    ClipMove { id: u64 },
    ClipTrim { id: u64, left: bool, acc: f64 },
    ItemMove { id: u64, grab: f64, track: Track },
    ItemTrim { id: u64, left: bool, track: Track },
    KeyMove { clip: u64, idx: usize },
    MarkerMove { id: u64, grab: f64 },
    Move { id: u64, start: Pos2, cx: f32, cy: f32 },
    Resize { id: u64, start: Pos2, w: f32, h: f32, size: f32 },
    /// O quadro do clipe na prévia: mover, ou mudar o tamanho por um canto (em volta do meio, `center` na tela).
    Pan { clip: u64, start: Pos2, v: View },
    Scale { clip: u64, start: Pos2, center: Pos2, v: View },
    /// Recortar: o que o arraste faz (veja `CROP_L`), onde começou (frações do quadro) e o recorte de antes.
    Crop { clip: u64, mode: u8, start: Pos2, crop: [f32; 4] },
    /// Duração de uma transição, pela ponta da faixa dela: o tempo onde começou e a duração de antes.
    Trans { id: u64, left: bool, t0: f64, dur: f64 },
    /// O que o efeito aponta na prévia: o que o arraste faz (veja `AIM_MOVE`), onde começou (0 a 1 da tela), o efeito de
    /// antes e a ampliação da hora (um zoom já aplicado muda o que está embaixo do ponteiro).
    Aim { id: u64, mode: u8, start: Pos2, from: [f32; 4], zoom: f32 },
    View,
    /// Vários blocos soltos de uma vez (os começos de antes ficam em `drag_from`); `s` é o que está na mão.
    GroupMove { s: Sel, grab: f64 },
    /// O quadro que escolhe o que toca: o tempo e a altura (do conteúdo) onde começou.
    Box { t: f64, y: f32 },
    /// Começou num botão: não faz nada.
    Nada,
    /// Toque: um dedo no vazio da linha do tempo rola (no PC, ali começa o quadro de escolher).
    Scroll,
}

/// Palavras de uma mídia (transcrição), guardadas em disco.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct W {
    s: f64,
    e: f64,
    t: String,
}

/// Uma palavra na linha do tempo.
#[derive(Clone, Debug)]
struct TWord {
    a: f64,
    b: f64,
    text: String,
}

type TextJob = (String, f32, f32, Option<(image::RgbaImage, f32, f32)>);

/// Resultado de um trabalho de IA para aplicar no projeto (na thread da tela).
enum AiResult {
    Words(PathBuf, Vec<W>),
    Silences(Vec<(PathBuf, Vec<(f64, f64)>)>),
    Moments(PathBuf, Vec<(f64, f64, String)>),
    Faces(u64, Vec<Key>),
    Beats(u64, crate::beats::Found),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Range {
    #[default]
    Tudo,
    Marcado,
}

struct ExportDlg {
    kind: crate::vexport::OutKind,
    quality: crate::vexport::Quality,
    gpu: bool,
    range: Range,
    out: PathBuf,
    /// Lado menor do vídeo final (`None` = o do projeto).
    short: Option<u32>,
    /// O destino foi escolhido em "Mudar…" (pode ser por cima, a pessoa aceitou no diálogo).
    chosen: bool,
}

/// Abas dos ajustes do clipe.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClipTab {
    Video,
    Audio,
    Velocidade,
    Cor,
}

/// Recorte: bordas que o arraste move (os cantos somam duas), o retângulo inteiro ou um retângulo novo.
const CROP_L: u8 = 1;
const CROP_T: u8 = 2;
const CROP_R: u8 = 4;
const CROP_B: u8 = 8;
const CROP_MOVE: u8 = 16;
const CROP_NEW: u8 = 32;

/// Apontar um efeito na prévia: um canto da área (0 a 3), mover, desenhar de novo, a ponta ou a cauda da seta, o ponto.
const AIM_MOVE: u8 = 4;
const AIM_NEW: u8 = 5;
const AIM_TIP: u8 = 6;
const AIM_TAIL: u8 = 7;
const AIM_POINT: u8 = 8;

pub struct VideoPage {
    p: Project,
    hist: History,
    path: Option<PathBuf>,
    saved: Option<Project>,
    player: Player,
    sel: Sel,
    drawer: Option<Drawer>,
    /// Celular: o painel de baixo mostra os ajustes do escolhido (em vez da gaveta).
    phone_insp: bool,
    /// Toque: o projeto quando o dedo encostou na linha do tempo (um segundo dedo desfaz o que o primeiro começou).
    touch_start: Option<Project>,
    /// Pedido de "descartar as mudanças?" esperando a resposta.
    after_discard: Option<VThen>,
    pps: f64,
    scroll: f64,
    tl_h: f32,
    vscroll: f32,
    drag: Option<Drag>,
    /// Vários escolhidos, e qual era o principal (`sel`). Se ele mudou por fora, a lista não vale mais (veja `picked`).
    group: (Sel, Vec<Sel>),
    /// O que já estava escolhido quando o quadro de escolher começou.
    drag_sel: Vec<Sel>,
    drag_from: Vec<(Sel, f64)>,
    /// Onde os blocos arrastados juntos grudam (sem as pontas deles mesmos).
    drag_snaps: Vec<f64>,
    mark: (Option<f64>, Option<f64>),
    frames: HashMap<u64, (TextureHandle, usize)>,
    images: HashMap<u64, TextureHandle>,
    /// Os pixels das texturas de cima (clipes e imagens).
    frames_px: HashMap<u64, Arc<Frame>>,
    /// O último quadro da faixa principal mostrado: a chave e o tempo do arquivo.
    shown_src: (u64, f64),
    images_px: HashMap<u64, Arc<Frame>>,
    strips_px: HashMap<(u64, usize), Arc<Frame>>,
    fx_shot: Option<FxShot>,
    /// Miniaturas das gavetas Efeitos e Transições: de que quadros foram feitas, o quadro pequeno e as texturas.
    /// Gaveta Efeitos: os de som (ou os de vídeo).
    fx_sound: bool,
    fx_cards: Option<(u64, Arc<Frame>, HashMap<FxKind, TextureHandle>)>,
    tr_cards: Option<([u64; 2], [Arc<Frame>; 2], HashMap<TransKind, TextureHandle>)>,
    /// Textos prontos: chave (conteúdo e largura, sem a posição), textura, canto em relação ao centro e o tamanho da
    /// letra com que foram desenhados.
    texts: HashMap<u64, (String, TextureHandle, f32, f32, f32)>,
    /// Textos sendo desenhados numa thread: chave, centro do pedido e o resultado.
    text_jobs: Arc<Mutex<HashMap<u64, TextJob>>>,
    thumbs: HashMap<(u64, usize), TextureHandle>,
    job: Job,
    ai: Job,
    ai_out: Arc<Mutex<Vec<AiResult>>>,
    words: HashMap<PathBuf, Vec<W>>,
    tw_cache: Option<(Vec<Clip>, Vec<TWord>)>,
    wsel: Option<(usize, usize)>,
    wmodel: crate::transcribe::WModel,
    /// Idioma da fala (índice em `transcribe::LANGS`) e se o som é nivelado antes (voz baixa).
    wlang: usize,
    wquiet: bool,
    /// Os ajustes para transcrever de novo estão abertos.
    redo_words: bool,
    /// Legenda carregada de um arquivo, esperando saber de onde são os tempos dela, e o nome.
    loaded_subs: Option<(Vec<(f64, f64, String)>, String)>,
    /// A legenda que acabou de entrar: o campo dela na lista recebe o foco.
    cap_focus: Option<u64>,
    export: Option<ExportDlg>,
    template_name: Option<String>,
    /// Modelo esperando a resposta de "substituir?".
    template_pending: Option<PathBuf>,
    msg: Option<(bool, String)>,
    last_save: std::time::Instant,
    recovery: Option<bool>,
    sil_db: f32,
    sil_min: f32,
    trans_kind: TransKind,
    trans_dur: f64,
    clip_tab: ClipTab,
    /// Aba da gaveta Mídia.
    media_tab: MediaKind,
    /// Ímã da linha do tempo: a agulha e o que é arrastado grudam em cortes, marcadores e pontas.
    magnet: bool,
    /// Onde o ímã grudou agora (uma linha mostra).
    snapped: Option<f64>,
    /// Marcador sendo renomeado na linha do tempo, o texto e se o campo já recebeu o foco.
    rename: Option<(u64, String, bool)>,
    /// O que estava embaixo do ponteiro quando o menu do botão direito abriu.
    menu_on: Sel,
    /// Proporção do recorte (largura ÷ altura do resultado); `None` = livre.
    crop_ratio: Option<f32>,
    /// Largura da linha do tempo no último quadro (para o zoom pelo teclado).
    tl_w: f32,
    /// Miniaturas dos filtros: (mídia, quadro, brilho/contraste/saturação), uma por filtro, e a proporção.
    fx_thumbs: Option<((u64, usize, [u32; 3]), Vec<TextureHandle>, f32)>,
    /// Um quadro para abrir no editor de imagens (o main.rs leva).
    pub to_photo: Option<PathBuf>,
    /// Ajustar a linha do tempo ao projeto no próximo quadro (projeto aberto).
    fit: bool,
    /// Última posição da agulha desenhada (para a linha do tempo ir até ela quando muda por fora).
    shown_t: f64,
    /// Modo Recortar: o quadro inteiro do clipe da agulha com alças para recortar.
    cropping: bool,
    clip_board: Option<Copied>,
    /// O som tocando foi feito com este áudio do projeto; mudou (volume, corte), o som é refeito.
    audio_sig: String,
    audio_changed: Option<std::time::Instant>,
    /// Onde a prévia foi desenhada (para os testes com o mouse).
    #[cfg(test)]
    pv_area: Rect,
    #[cfg(test)]
    cards: HashMap<u64, Rect>,
    #[cfg(test)]
    fx_rects: HashMap<FxKind, Rect>,
    /// Zoom da prévia (1 = caber) e deslocamento, para ver detalhes; não muda o vídeo.
    pv_zoom: f32,
    pv_pan: egui::Vec2,
    /// Dois cliques num texto: o campo de texto dos ajustes recebe o foco.
    focus_text: bool,
    /// Altura de tudo o que a linha do tempo tem (ela não cresce além disso: o resto fica para a prévia).
    tl_content_h: f32,
}

impl Default for VideoPage {
    fn default() -> Self {
        Self {
            p: Project::default(),
            hist: History::default(),
            path: None,
            saved: Some(Project::default()),
            player: Player::default(),
            sel: Sel::Nada,
            drawer: if widgets::compact() { None } else { Some(Drawer::Midia) },
            phone_insp: false,
            template_pending: None,
            touch_start: None,
            after_discard: None,
            pps: 40.0,
            scroll: 0.0,
            tl_h: 340.0,
            vscroll: 0.0,
            drag: None,
            group: (Sel::Nada, Vec::new()),
            drag_sel: Vec::new(),
            drag_from: Vec::new(),
            drag_snaps: Vec::new(),
            mark: (None, None),
            frames: HashMap::new(),
            images: HashMap::new(),
            frames_px: HashMap::new(),
            shown_src: (0, 0.0),
            images_px: HashMap::new(),
            strips_px: HashMap::new(),
            fx_shot: None,
            fx_sound: false,
            fx_cards: None,
            tr_cards: None,
            texts: HashMap::new(),
            text_jobs: Arc::default(),
            thumbs: HashMap::new(),
            job: Job::default(),
            ai: Job::default(),
            ai_out: Arc::default(),
            words: HashMap::new(),
            tw_cache: None,
            wsel: None,
            wmodel: crate::transcribe::WModel::Equilibrado,
            wlang: 0,
            wquiet: false,
            redo_words: false,
            loaded_subs: None,
            cap_focus: None,
            export: None,
            template_name: None,
            msg: None,
            last_save: std::time::Instant::now(),
            recovery: None,
            sil_db: -32.0,
            sil_min: 0.6,
            trans_kind: TransKind::Dissolver,
            trans_dur: 0.5,
            clip_tab: ClipTab::Video,
            media_tab: MediaKind::Video,
            magnet: true,
            snapped: None,
            rename: None,
            menu_on: Sel::Nada,
            crop_ratio: None,
            tl_w: 800.0,
            fx_thumbs: None,
            to_photo: None,
            fit: true,
            shown_t: 0.0,
            cropping: false,
            clip_board: None,
            audio_sig: String::new(),
            audio_changed: None,
            #[cfg(test)]
            pv_area: Rect::NOTHING,
            #[cfg(test)]
            cards: HashMap::new(),
            #[cfg(test)]
            fx_rects: HashMap::new(),
            pv_zoom: 1.0,
            pv_pan: egui::Vec2::ZERO,
            focus_text: false,
            tl_content_h: 400.0,
        }
    }
}

impl VideoPage {
    pub fn playing(&self) -> bool {
        self.player.playing
    }

    /// Tudo do projeto que muda o som (para refazer o som quando muda tocando).
    fn audio_signature(&self) -> String {
        let main: Vec<_> = self.p.main.iter().map(|c| (c.media, c.src_in, c.src_out, c.speed, c.volume, c.mute, c.fade_in, c.fade_out, c.transition.map(|t| t.dur))).collect();
        let audio: Vec<_> = self.p.audio.iter().map(|a| (a.media, a.start, a.src_in, a.src_out, a.volume, a.fade_in, a.fade_out, a.duck)).collect();
        let pip: Vec<_> = self.p.items.iter().filter_map(|i| if let Visual::Video { media, src_in, volume } = &i.visual { Some((*media, *src_in, *volume, i.start, i.dur)) } else { None }).collect();
        let fx: Vec<_> = self.p.effects.iter().filter(|e| e.kind.is_sound()).map(|e| (e.kind, e.start, e.dur, e.strength, e.ease_in, e.ease_out, e.alt, e.lane, &e.adjust)).collect();
        format!("{main:?}{audio:?}{pip:?}{fx:?}{}", self.p.duck_db)
    }

    /// Tocando: se o áudio do projeto mudou, refaz o som daqui (logo depois da última mudança).
    fn live_audio(&mut self) {
        if !self.player.playing {
            self.audio_sig.clear();
            self.audio_changed = None;
            return;
        }
        let sig = self.audio_signature();
        if self.audio_sig.is_empty() {
            self.audio_sig = sig;
            return;
        }
        if sig != self.audio_sig {
            self.audio_sig = sig;
            self.audio_changed = Some(std::time::Instant::now());
        }
        if self.audio_changed.is_some_and(|t| t.elapsed().as_millis() > 120) && self.drag.is_none() {
            self.audio_changed = None;
            self.player.restart_audio(&self.p);
        }
    }

    pub fn accepts(p: &Path) -> bool {
        vmedia::accepts(p) || crate::tools::ext_lower(p) == EXT
    }

    pub(crate) fn dirty(&self) -> bool {
        self.saved.as_ref() != Some(&self.p)
    }

    /// Guarda o estado para desfazer (antes de mudar).
    fn snap(&mut self) {
        self.hist.push(&self.p);
    }

    fn say(&mut self, ok: bool, text: impl Into<String>) {
        self.msg = Some((ok, text.into()));
    }

    // ------------------------------------------------------------- abrir

    /// Arquivos soltos na janela ou vindos de outras telas: projeto abre; mídias vão para a biblioteca (e para a
    /// linha do tempo, se ela estiver vazia). Um vídeo com `<nome>.cortes.json` ao lado já entra cortado.
    pub fn open(&mut self, paths: Vec<PathBuf>) {
        self.fit = true;
        if let Some(f) = paths.iter().find(|f| crate::tools::ext_lower(f) == EXT) {
            // trocar o projeto com mudanças não salvas só com a confirmação da pessoa
            if self.dirty() {
                self.discard_then(VThen::Open(paths.clone()));
                return;
            }
            match Project::load(f) {
                Ok(p) => {
                    self.player.pause();
                    self.p = p;
                    self.hist.clear();
                    self.saved = Some(self.p.clone());
                    self.path = Some(f.clone());
                    self.sel = Sel::Nada;
                    for m in &self.p.media {
                        vmedia::request(m);
                    }
                }
                Err(e) => self.say(false, format!("✖ {e}")),
            }
            return;
        }
        if let Some(f) = paths.iter().find(|f| Self::is_subtitle(f)).cloned() {
            let rest: Vec<PathBuf> = paths.into_iter().filter(|f| !Self::is_subtitle(f)).collect();
            if !rest.is_empty() {
                self.open(rest);
            } else {
                self.fit = false;
            }
            self.load_subs(&f);
            return;
        }
        let empty = self.p.main.is_empty();
        let before = self.p.clone();
        let mut added = 0;
        // todos os arquivos lidos ao mesmo tempo: a tela espera o mais lento, não a soma
        let files: Vec<PathBuf> = paths.into_iter().filter(|f| vmedia::accepts(f)).collect();
        let probed: Vec<Result<Media, String>> = std::thread::scope(|sc| {
            let hs: Vec<_> = files.iter().map(|f| sc.spawn(move || vmedia::probe(f))).collect();
            hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("não foi possível ler o arquivo.".into()))).collect()
        });
        for res in probed {
            match res {
                Ok(m) => {
                    // o primeiro vídeo de um projeto vazio decide o formato
                    if empty && added == 0 && m.kind == MediaKind::Video && self.p.media.is_empty() && m.w > 0 {
                        self.p.width = m.w & !1;
                        self.p.height = m.h & !1;
                        self.p.fps = if m.fps > 0.0 && m.fps <= 120.0 { m.fps } else { 30.0 };
                    }
                    vmedia::request(&m);
                    let kind = m.kind;
                    if added == 0 {
                        self.media_tab = kind;
                    }
                    let id = self.p.add_media(m);
                    if empty {
                        match kind {
                            MediaKind::Audio => self.add_audio(id, self.p.main_end()),
                            _ => {
                                let ranges = self.cuts_beside(id);
                                if ranges.is_empty() {
                                    self.p.insert_clip(id, usize::MAX, None, 5.0);
                                } else {
                                    for r in ranges {
                                        self.p.insert_clip(id, usize::MAX, Some(r), 5.0);
                                    }
                                }
                            }
                        }
                    }
                    added += 1;
                }
                Err(e) => self.say(false, format!("✖ {e}")),
            }
        }
        if self.p != before {
            self.hist.push(&before);
        }
    }

    /// Resultado de outra tela: num projeto vazio abre como projeto novo; senão entra no fim da faixa principal.
    pub fn open_external(&mut self, f: PathBuf) {
        if self.p.main.is_empty() && self.p.items.is_empty() {
            self.open(vec![f]);
            return;
        }
        match vmedia::probe(&f) {
            Ok(m) => {
                self.snap();
                vmedia::request(&m);
                let kind = m.kind;
                let id = self.p.add_media(m);
                if kind == MediaKind::Audio {
                    let end = self.p.main_end();
                    self.add_audio(id, end);
                } else {
                    let ranges = self.cuts_beside(id);
                    if ranges.is_empty() {
                        self.p.insert_clip(id, usize::MAX, None, 5.0);
                    }
                    for r in ranges {
                        self.p.insert_clip(id, usize::MAX, Some(r), 5.0);
                    }
                }
                self.say(true, "✔ Adicionado no fim da linha do tempo.");
            }
            Err(e) => self.say(false, format!("✖ {e}")),
        }
    }

    /// Trechos de `<vídeo>.cortes.json` (Cortar, Melhores momentos) para já entrar cortado.
    fn cuts_beside(&self, media: u64) -> Vec<(f64, f64)> {
        let Some(m) = self.p.media(media) else { return Vec::new() };
        let Some(f) = crate::cut_preset::beside(&m.path) else { return Vec::new() };
        let Ok(pre) = crate::cut_preset::read(&f) else { return Vec::new() };
        crate::media::plan_cuts(&pre.cuts, m.dur, true).map(|v| v.into_iter().flatten().collect()).unwrap_or_default()
    }

    fn add_audio(&mut self, media: u64, at: f64) {
        let Some(m) = self.p.media(media).cloned() else { return };
        let lane = self.p.free_lane(at, m.dur, true);
        let id = self.p.new_id();
        // música abaixa sozinha durante a fala
        let duck = self.p.main.iter().any(|c| self.p.media(c.media).is_some_and(|m| m.audio));
        self.p.audio.push(AudioClip { id, lane, media, start: at, src_in: 0.0, src_out: m.dur, volume: 1.0, fade_in: 0.0, fade_out: 0.0, duck });
        self.sel = Sel::Audio(id);
    }

    fn add_visual(&mut self, media: u64, at: f64) {
        let Some(m) = self.p.media(media).cloned() else { return };
        let (pw, ph) = (self.p.width as f32, self.p.height as f32);
        let k = (pw * 0.4 / m.w.max(1) as f32).min(ph * 0.4 / m.h.max(1) as f32);
        let dur = if m.kind == MediaKind::Image { 5.0 } else { m.dur };
        let lane = self.p.free_lane(at, dur, false);
        let id = self.p.new_id();
        let visual = if m.kind == MediaKind::Image { Visual::Image { media } } else { Visual::Video { media, src_in: 0.0, volume: 0.0 } };
        self.p.items.push(Item { id, lane, start: at, dur, visual, cx: pw * 0.72, cy: ph * 0.3, w: m.w as f32 * k, h: m.h as f32 * k, opacity: 1.0, anim_in: Anim::Aparecer, anim_out: Anim::Aparecer, name: m.name() });
        self.sel = Sel::Item(id);
    }

    fn add_text(&mut self, style: Option<&crate::photo::TextStyle>) {
        let (pw, ph) = (self.p.width as f32, self.p.height as f32);
        let size = (ph * 0.075).round();
        let mut l = new_text_layer(&tr("Seu texto aqui"), size);
        if let Some(st) = style {
            let mut s = st.clone();
            s.size = 100.0;
            if let crate::photo::Content::Text { size: sz, .. } = &mut l.content {
                *sz = size;
            }
            s.apply(&mut l);
        }
        let t = self.player.t;
        let lane = self.p.free_lane(t, 3.0, false);
        let id = self.p.new_id();
        self.snap();
        self.p.items.push(Item { id, lane, start: t, dur: 3.0, visual: Visual::Text(Box::new(l)), cx: pw / 2.0, cy: ph * 0.8, w: pw * 0.8, h: size * 1.3, opacity: 1.0, anim_in: Anim::Subir, anim_out: Anim::Aparecer, name: tr("Texto") });
        self.sel = Sel::Item(id);
    }

    fn new_project(&mut self, from: Option<Project>) {
        self.fit = true;
        self.player.pause();
        self.p = from.unwrap_or_default();
        self.hist.clear();
        self.saved = Some(self.p.clone());
        self.path = None;
        self.sel = Sel::Nada;
        self.mark = (None, None);
        for m in &self.p.media {
            vmedia::request(m);
        }
    }

    /// Pergunta se pode descartar as mudanças (sem mudanças, não pergunta) e faz `then` no "sim" (`answers`).
    fn discard_then(&mut self, then: VThen) {
        self.after_discard = Some(then);
        crate::picker::confirm_unless(!self.dirty(), "video_descartar", "O projeto tem mudanças que não foram salvas. Continuar mesmo assim?");
    }

    /// Respostas do seletor de arquivos e das perguntas (no toque, chegam num quadro depois do pedido).
    fn answers(&mut self) {
        use crate::picker::{confirmed, got, got_one};
        if confirmed("video_descartar") {
            match self.after_discard.take() {
                Some(VThen::New(from)) => self.new_project(from),
                Some(VThen::Open(paths)) => {
                    // a pessoa aceitou perder as mudanças
                    self.saved = Some(self.p.clone());
                    self.open(paths);
                }
                Some(VThen::Recover) => {
                    if let Ok(pr) = Project::load(&pending_path()) {
                        self.new_project(Some(pr));
                        self.saved = None;
                        let _ = std::fs::remove_file(pending_path());
                    }
                    self.recovery = Some(false);
                }
                None => {}
            }
        }
        if let Some(f) = got_one("video_abrir_projeto") {
            self.discard_then(VThen::Open(vec![f]));
        }
        if let Some(files) = got("video_importar") {
            self.open(files);
        }
        if let Some(f) = got_one("video_legendas") {
            self.load_subs(&f);
        }
        if let Some(f) = got_one("video_salvar_legendas") {
            self.save_subs_to(f);
        }
        if let Some(f) = got_one("video_salvar") {
            self.save_to(f);
        }
        if let Some(f) = got_one("video_destino") {
            if let Some(d) = self.export.as_mut() {
                d.out = f;
                d.chosen = true;
            }
        }
        if confirmed("video_substituir_modelo") {
            if let Some(file) = self.template_pending.take() {
                match self.p.save(&file) {
                    Ok(()) => self.say(true, "✔ Modelo salvo."),
                    Err(e) => self.say(false, format!("✖ {e}")),
                }
            }
        }
    }

    fn save(&mut self, ask: bool) {
        match (&self.path, ask) {
            (Some(p), false) => self.save_to(p.clone()),
            _ => crate::picker::Dialog::new("video_salvar").title("Salvar projeto de vídeo").filter("Projeto de vídeo do Conver", &[EXT]).name(format!("{}.{EXT}", tr("projeto"))).save_file(),
        }
    }

    fn save_to(&mut self, path: PathBuf) {
        match self.p.save(&path) {
            Ok(()) => {
                self.path = Some(path);
                self.saved = Some(self.p.clone());
                let _ = std::fs::remove_file(recovery_path());
                self.say(true, "✔ Projeto salvo.");
            }
            Err(e) => self.say(false, format!("✖ {e}")),
        }
    }

    /// Na primeira vez da sessão: a cópia deixada pela anterior vira a pendente, para o salvamento automático desta
    /// sessão não gravar por cima dela.
    fn take_recovery(&mut self) {
        // as capturas não tocam na recuperação de quem usa o app
        if crate::captura::active() {
            self.recovery = Some(false);
            return;
        }
        if self.recovery.is_none() {
            if recovery_path().is_file() {
                let _ = std::fs::rename(recovery_path(), pending_path());
            }
            self.recovery = Some(pending_path().is_file());
        }
    }

    fn autosave(&mut self) {
        self.take_recovery();
        if crate::captura::active() || self.last_save.elapsed().as_secs() < 15 || !self.dirty() || self.p.main.is_empty() && self.p.items.is_empty() {
            return;
        }
        self.last_save = std::time::Instant::now();
        let _ = std::fs::create_dir_all(dir());
        let _ = self.p.save(&recovery_path());
    }

    // ------------------------------------------------------------- tela

    pub fn ui(&mut self, ui: &mut Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.apply_ai();
        if self.player.tick(self.p.duration()) {
            ctx.request_repaint();
        }
        if self.player.playing {
            ctx.request_repaint();
        }
        self.keys(ui);
        // o Recortar é do clipe escolhido, na agulha: escolher outra coisa ou sair dele conclui
        if self.cropping {
            let at = self.p.at(self.player.t).0.map(|h| self.p.main[h.index].id);
            self.cropping = matches!((self.sel, at), (Sel::Clip(a), Some(b)) if a == b) && !self.player.playing;
        }
        self.live_audio();
        self.autosave();
        if vmedia::pending() > 0 {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
        self.answers();
        self.top_bar(ui, p);
        ui.add_space(6.0);
        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, Sense::hover());
        if widgets::compact() {
            self.phone_layout(ui, p, area);
        } else {
            self.desktop_layout(ui, p, area);
        }
        // tocando e mudou a agulha: volta a tocar dali (depois de soltar, se estava arrastando)
        if self.drag.is_none() && self.player.take_restart() {
            self.player.play(&self.p);
        }
        self.export_modal(&ctx, p);
        self.template_modal(&ctx, p);
        if self.player.playing {
            self.player.gc();
        }
    }

    /// Celular: prévia em cima, linha do tempo no meio e a faixa das gavetas embaixo; uma gaveta (ou os ajustes) aberta
    /// toma o lugar da linha do tempo.
    fn phone_layout(&mut self, ui: &mut Ui, p: &Palette, area: Rect) {
        let strip_h = 56.0;
        let (pw, ph) = (self.p.width.max(1) as f32, self.p.height.max(1) as f32);
        // a prévia fica com o que sobra depois de uma linha do tempo usável (vídeo vertical ganha mais altura); com uma
        // gaveta ou os ajustes abertos, ela divide a tela
        let browsing = self.phone_insp || self.drawer.is_some();
        let share = if browsing { 0.42 } else if ph > pw { 0.62 } else { 0.5 };
        let room = (area.height() - strip_h - 12.0 - if browsing { 220.0 } else { 190.0 }).max(160.0);
        let prev_h = (area.width() * ph / pw + 40.0).min(area.height() * share).min(room).max(160.0);
        let preview = Rect::from_min_size(area.min, vec2(area.width(), prev_h));
        let strip = Rect::from_min_max(pos2(area.min.x, area.max.y - strip_h), area.max);
        let mid = Rect::from_min_max(pos2(area.min.x, preview.max.y + 6.0), pos2(area.max.x, strip.min.y - 6.0));
        self.preview(ui, p, preview);
        if self.phone_insp {
            panel(ui, p, mid);
            widgets::ws_at(ui, mid.shrink(10.0), |ui| {
                egui::ScrollArea::vertical().id_salt("video_ajustes").auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_width(ui.available_width() - 6.0);
                    self.inspector(ui, p);
                });
            });
        } else if self.drawer.is_some() {
            panel(ui, p, mid);
            widgets::ws_at(ui, mid.shrink(10.0), |ui| self.drawer_ui(ui, p));
        } else {
            self.timeline(ui, p, mid);
        }
        self.phone_strip(ui, p, strip);
    }

    /// As gavetas numa faixa que rola, e os ajustes fixos na ponta. Tocar no que está aberto volta à linha do tempo.
    fn phone_strip(&mut self, ui: &mut Ui, p: &Palette, rect: Rect) {
        panel(ui, p, rect);
        let rtl = widgets::rtl();
        let fixed_w = 64.0;
        let (scroll_r, fixed_r) = if rtl {
            (Rect::from_min_max(pos2(rect.min.x + fixed_w, rect.min.y), rect.max), Rect::from_min_max(rect.min, pos2(rect.min.x + fixed_w, rect.max.y)))
        } else {
            (Rect::from_min_max(rect.min, pos2(rect.max.x - fixed_w, rect.max.y)), Rect::from_min_max(pos2(rect.max.x - fixed_w, rect.min.y), rect.max))
        };
        let cell = |ui: &mut Ui, r: Rect, icon: &'static str, name: &str, on: bool| -> bool {
            if on {
                ui.painter().rect_filled(r.shrink(3.0), 8, p.accent_soft);
            }
            let col = if on { p.accent } else { p.text };
            crate::ico::text(ui.painter(), r.center() - vec2(0.0, 8.0), Align2::CENTER_CENTER, icon, 18.0, col);
            let name = tr(name);
            let wide = ui.painter().layout_no_wrap(name.clone(), FontId::proportional(10.5), p.muted).size().x;
            let size = (10.5 * (r.width() - 4.0) / wide.max(1.0)).clamp(8.0, 10.5);
            ui.painter().text(r.center() + vec2(0.0, 13.0), Align2::CENTER_CENTER, name, FontId::proportional(size), if on { p.accent } else { p.muted });
            ui.interact(r, ui.id().with(("faixa_video", icon)), Sense::click()).clicked()
        };
        let mut pick: Option<Drawer> = None;
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(scroll_r.shrink2(vec2(4.0, 3.0))), |ui| {
            let area = egui::ScrollArea::horizontal().id_salt("video_faixa").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
            let out = area.show(ui, |ui| {
                ui.with_layout(widgets::fwd(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for (d, g, _, short) in DRAWERS {
                        let (r, _) = ui.allocate_exact_size(vec2(60.0, 50.0), Sense::hover());
                        if cell(ui, r, g, short, self.drawer == Some(d) && !self.phone_insp) {
                            pick = Some(d);
                        }
                    }
                });
            });
            widgets::scroll_edges(ui, &out, p.card);
        });
        let x = if rtl { fixed_r.max.x } else { fixed_r.min.x };
        ui.painter().line_segment([pos2(x, rect.min.y + 10.0), pos2(x, rect.max.y - 10.0)], Stroke::new(1.0f32, p.border));
        let r = Rect::from_center_size(fixed_r.center(), vec2(58.0, 50.0));
        if cell(ui, r, "ajustes", "Ajustes", self.phone_insp) {
            self.phone_insp = !self.phone_insp;
        }
        if let Some(d) = pick {
            if self.drawer == Some(d) && !self.phone_insp {
                self.drawer = None;
            } else {
                self.drawer = Some(d);
            }
            self.phone_insp = false;
        }
    }

    fn desktop_layout(&mut self, ui: &mut Ui, p: &Palette, area: Rect) {
        let ctx = ui.ctx().clone();
        let tl_h = self.tl_h.min(self.tl_content_h).clamp(190.0, (area.height() - 200.0).max(190.0));
        let top = Rect::from_min_max(area.min, pos2(area.max.x, area.max.y - tl_h - 8.0));
        let tl = Rect::from_min_max(pos2(area.min.x, area.max.y - tl_h), area.max);
        // divisória arrastável
        let split = Rect::from_min_max(pos2(area.min.x, top.max.y), pos2(area.max.x, tl.min.y));
        let sr = ui.interact(split, ui.id().with("divisoria"), Sense::drag());
        if sr.hovered() || sr.dragged() {
            ctx.set_cursor_icon(CursorIcon::ResizeVertical);
        }
        if sr.dragged() {
            self.tl_h = (tl_h - sr.drag_delta().y).clamp(190.0, (area.height() - 200.0).max(190.0)).min(self.tl_content_h.max(190.0));
        }
        // rail | gaveta | prévia | ajustes
        let rail_w = 62.0;
        let drawer_w = if self.drawer.is_some() { 290.0_f32.min(top.width() * 0.26) } else { 0.0 };
        let insp_w = 290.0_f32.min(top.width() * 0.26);
        let mut x = top.min.x;
        let mut take = |w: f32| {
            let r = Rect::from_min_max(pos2(x, top.min.y), pos2(x + w, top.max.y));
            x += w + if w > 0.0 { 8.0 } else { 0.0 };
            r
        };
        let rail = take(rail_w);
        let drawer = take(drawer_w);
        let insp_x = top.max.x - insp_w;
        let preview = Rect::from_min_max(pos2(x, top.min.y), pos2(insp_x - 8.0, top.max.y));
        let insp = Rect::from_min_max(pos2(insp_x, top.min.y), top.max);
        let m = |r: Rect| if widgets::rtl() { widgets::mirror(r, area) } else { r };
        self.rail(ui, p, m(rail));
        if drawer_w > 0.0 {
            panel(ui, p, m(drawer));
            widgets::ws_at(ui, m(drawer).shrink(10.0), |ui| self.drawer_ui(ui, p));
        }
        self.preview(ui, p, m(preview));
        panel(ui, p, m(insp));
        widgets::ws_at(ui, m(insp).shrink(10.0), |ui| {
            egui::ScrollArea::vertical().id_salt("video_ajustes").auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(ui.available_width() - 6.0);
                self.inspector(ui, p);
            });
        });
        self.timeline(ui, p, tl);
    }

    fn top_bar(&mut self, ui: &mut Ui, p: &Palette) {
        let phone = widgets::compact();
        ui.horizontal(|ui| {
            if !phone {
                widgets::vt(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(tr("Editor de vídeo")).family(bold()).size(22.0).color(p.text));
                    let name = self.path.as_ref().map(|f| crate::tools::file_name(f)).unwrap_or_else(|| tr("Sem título"));
                    let mark = if self.dirty() { " •" } else { "" };
                    let info = format!("{name}{mark}   {}×{} • {} • {}", self.p.width, self.p.height, tr(&format!("{} qps", trim_num(self.p.fps))), fmt(self.p.duration()));
                    ui.add(egui::Label::new(RichText::new(info).size(12.5).color(p.muted)).truncate());
                });
            } else {
                // celular: o formato na ponta (o nome do editor já está na barra de baixo)
                self.format_menu(ui, p);
            }
            let mut act = 0u8;
            ui.with_layout(widgets::back(Align::Center), |ui| {
                let running = self.job.state().running;
                if widgets::primary(ui, p, if running { "Exportando…" } else { "Exportar…" }, !self.p.main.is_empty() || !self.p.items.is_empty()) {
                    act = 1;
                }
                ui.add_space(6.0);
                ui.menu_image_button(crate::ico::img('\u{E712}', 16.0), |ui| {
                    ui.set_min_width(230.0);
                    for (k, label) in [(2u8, "Novo projeto"), (3, "Abrir projeto…"), (4, "Salvar"), (5, "Salvar como…"), (6, "Salvar como modelo…")] {
                        if ui.button(tr(label)).clicked() {
                            act = k;
                            ui.close_menu();
                        }
                    }
                    let models = templates();
                    if !models.is_empty() {
                        ui.separator();
                        ui.label(RichText::new(tr("Começar de um modelo")).size(12.0).color(p.muted));
                        for (name, f) in models {
                            if ui.button(&name).clicked() {
                                if let Ok(t) = Project::load(&f) {
                                    self.new_project(Some(t));
                                }
                                ui.close_menu();
                            }
                        }
                    }
                })
                .response
                .on_hover_text(tr("Mais ações"));
                if !phone {
                    self.format_menu(ui, p);
                    if let Some((ok, text)) = &self.msg {
                        ui.add(egui::Label::new(RichText::new(tr(text)).size(12.5).color(if *ok { p.ok } else { p.action })).truncate());
                    }
                }
            });
            match act {
                1 => self.open_export(),
                2 => self.discard_then(VThen::New(None)),
                3 => crate::picker::Dialog::new("video_abrir_projeto").filter("Projeto de vídeo do Conver", &[EXT]).pick_file(),
                4 => self.save(false),
                5 => self.save(true),
                6 => self.template_name = Some(String::new()),
                _ => {}
            }
        });
        if phone {
            if let Some((ok, text)) = &self.msg {
                ui.add(egui::Label::new(RichText::new(tr(text)).size(12.5).color(if *ok { p.ok } else { p.action })).truncate());
            }
        }
        // trabalho do editor salvo sozinho que não chegou a ser salvo (fica à parte até a pessoa decidir)
        self.take_recovery();
        if self.recovery == Some(true) {
            // quebra linha numa tela estreita (numa linha só, passava da borda e empurrava a tela)
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Há um projeto de vídeo que não foi salvo.")).size(13.0).color(p.text));
                if ui.link(tr("Recuperar")).clicked() {
                    self.discard_then(VThen::Recover);
                }
                if ui.link(tr("Descartar")).clicked() {
                    let _ = std::fs::remove_file(pending_path());
                    self.recovery = Some(false);
                }
            });
        }
    }

    fn format_menu(&mut self, ui: &mut Ui, p: &Palette) {
        let label = format!("{} • {}×{}", aspect_name(self.p.width, self.p.height), self.p.width, self.p.height);
        ui.menu_button(RichText::new(label).size(13.0).color(p.text), |ui| {
            ui.set_min_width(240.0);
            ui.label(RichText::new(tr("Formato do vídeo")).size(12.0).color(p.muted));
            let presets: [(&str, u32, u32); 7] = [
                ("YouTube 1080p (16:9)", 1920, 1080),
                ("YouTube 4K (16:9)", 3840, 2160),
                ("720p (16:9)", 1280, 720),
                ("Shorts, Reels, TikTok (9:16)", 1080, 1920),
                ("Quadrado (1:1)", 1080, 1080),
                ("Feed vertical (4:5)", 1080, 1350),
                ("Cinema (21:9)", 2560, 1080),
            ];
            for (name, w, h) in presets {
                if ui.selectable_label(self.p.width == w && self.p.height == h, tr(name)).clicked() {
                    self.snap();
                    self.p.width = w;
                    self.p.height = h;
                    ui.close_menu();
                }
            }
            ui.separator();
            ui.label(RichText::new(tr("Quadros por segundo")).size(12.0).color(p.muted));
            ui.horizontal(|ui| {
                for f in [24.0, 25.0, 30.0, 50.0, 60.0] {
                    if ui.selectable_label((self.p.fps - f).abs() < 0.01, trim_num(f)).clicked() {
                        self.snap();
                        self.p.fps = f;
                    }
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(tr("Fundo"));
                let mut c = self.p.background;
                if ui.color_edit_button_srgb(&mut c).changed() {
                    self.snap();
                    self.p.background = c;
                }
            });
        });
    }

    fn rail(&mut self, ui: &mut Ui, p: &Palette, r: Rect) {
        panel(ui, p, r);
        let mut y = r.min.y + 6.0;
        for (d, g, _, short) in DRAWERS {
            let on = self.drawer == Some(d);
            let cell = Rect::from_min_size(pos2(r.min.x + 3.0, y), vec2(r.width() - 6.0, 46.0));
            let resp = ui.interact(cell, ui.id().with(("gaveta_botao", d as u8)), Sense::click());
            if on || resp.hovered() {
                ui.painter().rect_filled(cell, 6, if on { p.accent_soft } else { p.input });
            }
            let col = if on { p.accent } else { p.text };
            crate::ico::text(ui.painter(), cell.center() - vec2(0.0, 7.0), Align2::CENTER_CENTER, g, 17.0, col);
            // nomes mais compridos em outros idiomas: a letra diminui até caber
            let name = tr(short);
            let wide = ui.painter().layout_no_wrap(name.clone(), FontId::proportional(10.0), p.muted).size().x;
            let size = (10.0 * (cell.width() - 2.0) / wide.max(1.0)).clamp(7.5, 10.0);
            ui.painter().text(cell.center() + vec2(0.0, 13.0), Align2::CENTER_CENTER, name, FontId::proportional(size), if on { p.accent } else { p.muted });
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.drawer = if on { None } else { Some(d) };
            }
            y += 50.0;
        }
    }

    // ------------------------------------------------------------- gavetas

    fn drawer_ui(&mut self, ui: &mut Ui, p: &Palette) {
        let Some(d) = self.drawer else { return };
        let title = DRAWERS.iter().find(|x| x.0 == d).map(|x| x.2).unwrap_or("");
        ui.label(RichText::new(tr(title)).family(bold()).size(15.0).color(p.text));
        ui.add_space(4.0);
        egui::ScrollArea::vertical().id_salt(("gaveta", d as u8)).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_width(ui.available_width() - 6.0);
            ui.spacing_mut().slider_width = (ui.available_width() - 90.0).max(60.0);
            match d {
                Drawer::Midia => self.media_drawer(ui, p),
                Drawer::Texto => self.text_drawer(ui, p),
                Drawer::Transcricao => self.transcript_drawer(ui, p),
                Drawer::Efeitos => self.effects_drawer(ui, p),
                Drawer::Transicoes => self.transitions_drawer(ui, p),
                Drawer::Auto => self.ai_drawer(ui, p),
            }
        });
    }

    fn media_drawer(&mut self, ui: &mut Ui, p: &Palette) {
        let mut tab = self.media_tab;
        widgets::segmented(ui, p, &mut tab, &[(MediaKind::Video, "Vídeo"), (MediaKind::Image, "Imagem"), (MediaKind::Audio, "Som")]);
        self.media_tab = tab;
        ui.add_space(4.0);
        let (label, filter, exts, empty) = match tab {
            MediaKind::Video => ("+ Importar vídeo…", "Vídeo", vmedia::VIDEO_EXTS, if widgets::touch() { "Nenhum vídeo ainda." } else { "Nenhum vídeo ainda. Solte arquivos na janela." }),
            MediaKind::Image => ("+ Importar imagem…", "Imagem", vmedia::IMAGE_EXTS, if widgets::touch() { "Nenhuma imagem ainda." } else { "Nenhuma imagem ainda. Solte arquivos na janela." }),
            MediaKind::Audio => ("+ Importar som…", "Som", vmedia::AUDIO_EXTS, if widgets::touch() { "Nenhum som ainda." } else { "Nenhum som ainda. Solte músicas e gravações na janela." }),
        };
        if widgets::secondary(ui, p, label, true) {
            crate::picker::Dialog::new("video_importar").filter(filter, exts).pick_files();
        }
        ui.add_space(6.0);
        let list: Vec<Media> = self.p.media.iter().filter(|m| m.kind == tab).cloned().collect();
        if list.is_empty() {
            ui.add(egui::Label::new(RichText::new(tr(empty)).size(13.0).color(p.muted)).wrap());
        }
        let gap = 8.0;
        let w = ((ui.available_width() - gap) / 2.0).floor().max(60.0);
        for row in list.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for m in row {
                    self.media_card(ui, p, m, w);
                }
            });
            ui.add_space(4.0);
        }
    }

    /// Cartão de uma mídia: miniatura com a duração e o nome. Arrastar leva para a linha do tempo, dois cliques põem no
    /// vídeo, e os botões aparecem com o mouse em cima.
    fn media_card(&mut self, ui: &mut Ui, p: &Palette, m: &Media, w: f32) {
        let ih = (w * 0.5625).round();
        let (r, resp) = ui.allocate_exact_size(vec2(w, ih + 20.0), widgets::drag_or_click());
        #[cfg(test)]
        self.cards.insert(m.id, r);
        let img = Rect::from_min_size(r.min, vec2(w, ih));
        // no toque não há "mouse em cima": os botões ficam sempre à vista
        let hot = widgets::touch() || (ui.rect_contains_pointer(r) && !ui.ctx().dragged_id().is_some_and(|d| d != resp.id));
        // CONVER_VIDEO_BOTOES=1 (captura): o primeiro cartão como se o mouse estivesse nele
        let hot = hot || cfg!(debug_assertions) && std::env::var_os("CONVER_VIDEO_BOTOES").is_some() && self.p.media.first().is_some_and(|x| x.id == m.id);
        let pt = ui.painter_at(r);
        pt.rect_filled(img, 5, Color32::from_gray(18));
        if let Some(t) = self.media_thumb(ui.ctx(), m) {
            let s = t.size_vec2();
            let k = (img.width() / s.x.max(1.0)).min(img.height() / s.y.max(1.0));
            pt.image(t.id(), Rect::from_center_size(img.center(), s * k), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        } else if let Some(wave) = vmedia::wave(&m.path).filter(|_| m.kind == MediaKind::Audio) {
            let per = m.dur.max(0.01) / img.width() as f64;
            draw_wave(&pt, img.shrink2(vec2(0.0, ih * 0.22)), &wave, |x| (x - img.min.x) as f64 * per, per, |_| 1.0, Color32::from_rgb(0x6F, 0xCF, 0xAE), img);
        } else {
            let g = match m.kind {
                MediaKind::Audio => "audio",
                MediaKind::Image => "imagem",
                MediaKind::Video => "video",
            };
            crate::ico::text(&pt, img.center(), Align2::CENTER_CENTER, g, 20.0, Color32::from_gray(140));
        }
        // duração no canto (some com os botões)
        if m.kind != MediaKind::Image && !hot {
            let g = pt.layout_no_wrap(short_time(m.dur.round(), 1.0), FontId::proportional(11.0), Color32::WHITE);
            let b = Rect::from_min_max(img.max - g.size() - vec2(11.0, 6.0), img.max - vec2(4.0, 4.0));
            pt.rect_filled(b, 3, Color32::from_black_alpha(170));
            pt.galley(b.center() - g.size() / 2.0, g, Color32::WHITE);
        }
        // cópia leve sendo feita: um fio embaixo da miniatura
        if let Some(pr) = vmedia::proxy_progress(&m.path) {
            pt.rect_filled(Rect::from_min_size(img.left_bottom() - vec2(0.0, 3.0), vec2(w * pr, 3.0)), 0, p.accent);
        }
        pt.rect_stroke(img, 5, Stroke::new(1.0f32, if hot { p.muted } else { p.border }), StrokeKind::Inside);
        let mut job = egui::text::LayoutJob::simple_singleline(m.name(), FontId::proportional(12.0), p.text);
        job.wrap = egui::text::TextWrapping::truncate_at_width(w - 2.0);
        let g = pt.layout_job(job);
        let x = if widgets::rtl() { r.max.x - 1.0 - g.size().x } else { r.min.x + 1.0 };
        pt.galley(pos2(x, img.max.y + 3.0), g, p.text);

        let audio = m.kind == MediaKind::Audio;
        let mut act = 0u8;
        if hot {
            if !widgets::touch() {
                pt.rect_filled(img, 5, Color32::from_black_alpha(70));
            }
            let mut all = vec![(1u8, "mais", if audio { "Pôr na agulha" } else { "Pôr no fim do vídeo" }), (2, "camada", "Pôr por cima do vídeo, na agulha"), (3, "apagar", "Tirar do projeto (o arquivo continua no computador)")];
            if audio {
                all.remove(1);
            }
            // pôr embaixo à esquerda; tirar no canto oposto, para não clicar sem querer
            for (k, icon, tip) in all {
                let c = if k == 3 { img.right_top() + vec2(-16.0, 16.0) } else { img.left_bottom() + vec2(16.0 + (k - 1) as f32 * 28.0, -16.0) };
                let b = Rect::from_center_size(c, vec2(24.0, 24.0));
                let br = ui.interact(b, resp.id.with(k), Sense::click()).on_hover_text(tr(tip)).on_hover_cursor(CursorIcon::PointingHand);
                pt.rect_filled(b, 4, if br.hovered() { p.action } else { Color32::from_black_alpha(190) });
                crate::ico::text(&pt, c, Align2::CENTER_CENTER, icon, 14.0, Color32::WHITE);
                if br.clicked() {
                    act = k;
                }
            }
        }
        if resp.double_clicked() {
            act = 1;
        }
        resp.dnd_set_drag_payload(m.id);
        if resp.dragged() {
            // a miniatura vai junto com o mouse
            if let Some(q) = ui.ctx().pointer_interact_pos() {
                let top = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, resp.id));
                let g = Rect::from_min_size(q + vec2(10.0, 10.0), vec2(72.0, 40.0));
                top.rect_filled(g, 4, p.card);
                match self.media_thumb(ui.ctx(), m) {
                    Some(t) => {
                        let s = t.size_vec2();
                        top.image(t.id(), Rect::from_center_size(g.center(), widgets::fit((s.x, s.y), g.size())), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::from_white_alpha(220));
                    }
                    None => {
                        crate::ico::text(&top, g.center(), Align2::CENTER_CENTER, if audio { "audio" } else { "video" }, 18.0, p.text);
                    }
                }
                top.rect_stroke(g, 4, Stroke::new(1.0f32, p.accent), StrokeKind::Outside);
            }
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
        resp.on_hover_text(match m.kind {
            MediaKind::Image => format!("{}\n{}×{}", m.name(), m.w, m.h),
            MediaKind::Audio => format!("{}\n{}", m.name(), fmt(m.dur)),
            MediaKind::Video => format!("{}\n{}×{}  {}", m.name(), m.w, m.h, fmt(m.dur)),
        })
        .context_menu(|ui| {
            for (k, t) in [(1u8, if audio { "Pôr na agulha" } else { "Pôr no fim do vídeo" }), (2, "Pôr por cima do vídeo, na agulha"), (3, "Tirar do projeto")] {
                if !(audio && k == 2) && ui.button(tr(t)).clicked() {
                    act = k;
                    ui.close_menu();
                }
            }
        });
        match act {
            1 => {
                self.snap();
                if audio {
                    self.add_audio(m.id, self.player.t);
                } else {
                    self.p.insert_clip(m.id, usize::MAX, None, 5.0);
                }
            }
            2 => {
                self.snap();
                self.add_visual(m.id, self.player.t);
            }
            3 => self.remove_media(m.id),
            _ => {}
        }
    }

    /// Tira uma mídia do projeto, com tudo o que a usa na linha do tempo (o arquivo fica onde está).
    fn remove_media(&mut self, id: u64) {
        let Some(name) = self.p.media(id).map(|m| m.name()) else { return };
        self.snap();
        let before = self.p.main.len() + self.p.audio.len() + self.p.items.len();
        let clips: Vec<u64> = self.p.main.iter().filter(|c| c.media == id).map(|c| c.id).collect();
        for c in clips {
            self.p.delete_clip(c);
        }
        self.p.audio.retain(|a| a.media != id);
        self.p.items.retain(|i| !matches!(i.visual, Visual::Image { media } | Visual::Video { media, .. } if media == id));
        self.p.media.retain(|x| x.id != id);
        self.p.beats.retain(|b| b.media != id);
        let gone = before - (self.p.main.len() + self.p.audio.len() + self.p.items.len());
        self.sel = Sel::Nada;
        self.player.seek(self.player.t.min(self.p.duration()));
        if gone > 0 {
            self.say(true, format!("✔ {name} saiu do projeto e da linha do tempo. Ctrl+Z desfaz."));
        }
    }

    fn media_thumb(&mut self, ctx: &egui::Context, m: &Media) -> Option<TextureHandle> {
        match m.kind {
            MediaKind::Image => self.image_tex(ctx, m),
            MediaKind::Video => self.strip_tex(ctx, m.id, &m.path, m.dur * 0.1),
            MediaKind::Audio => None,
        }
    }

    fn text_drawer(&mut self, ui: &mut Ui, p: &Palette) {
        if widgets::primary(ui, p, "+ Adicionar texto", true) {
            self.add_text(None);
        }
        widgets::hint(ui, p, "Entra na agulha, por 3 segundos. Arraste na prévia para mudar de lugar.");
        ui.add_space(8.0);
        ui.label(RichText::new(tr("Estilos prontos")).size(13.0).color(p.muted));
        for (name, st) in text_presets() {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
            let c = st.fill.main_color();
            let dark_text = (c[0] as u32 * 3 + c[1] as u32 * 6 + c[2] as u32) / 10 < 110;
            let base = if dark_text { Color32::from_gray(225) } else { Color32::from_gray(45) };
            ui.painter().rect_filled(r, 6, base);
            if resp.hovered() {
                ui.painter().rect_stroke(r, 6, Stroke::new(2.0f32, p.accent), StrokeKind::Inside);
            }
            let col = Color32::from_rgba_unmultiplied(c[0], c[1], c[2], 255);
            if let Some(o) = &st.outline {
                for d in [vec2(-1.5, 0.0), vec2(1.5, 0.0), vec2(0.0, -1.5), vec2(0.0, 1.5)] {
                    ui.painter().text(r.center() + d, Align2::CENTER_CENTER, tr(name), FontId::new(17.0, bold()), Color32::from_rgb(o.color[0], o.color[1], o.color[2]));
                }
            }
            ui.painter().text(r.center(), Align2::CENTER_CENTER, tr(name), FontId::new(17.0, bold()), col);
            if resp.on_hover_text(tr("Adicionar com este estilo")).clicked() {
                self.add_text(Some(&st));
            }
        }
        if let Sel::Item(id) = self.sel {
            if self.p.items.iter().any(|i| i.id == id && matches!(i.visual, Visual::Text(_))) {
                ui.add_space(8.0);
                widgets::hint(ui, p, "Com um texto escolhido, clique com o botão direito num estilo para aplicar nele.");
            }
        }
    }

    /// Um quadro pequeno do clipe `i` em `local`, como aparece na tela, para as miniaturas das gavetas. O número diz
    /// de onde ele veio.
    fn small_frame(&mut self, ctx: &egui::Context, i: usize, local: f64) -> Option<(u64, Arc<Frame>)> {
        let c = self.p.main.get(i)?.clone();
        let m = self.p.media(c.media)?.clone();
        let (img, n) = if m.kind == MediaKind::Image {
            let _ = self.image_tex(ctx, &m)?;
            (self.images_px.get(&m.id)?.clone(), 0)
        } else {
            let t = c.src_at(local);
            let every = vmedia::strip(&m.path)?.every;
            (self.strip_px(m.id, &m.path, t)?, (t / every) as u64)
        };
        let (pw, ph) = (self.p.width as f32, self.p.height as f32);
        let [x, y, w, h] = c.place((pw, ph), (m.w, m.h), view_at(&c.keys, local), c.fill);
        let k = 168.0 / pw.max(ph);
        let s = vfx::Placed { img, place: [x / pw, y / ph, w / pw, h / ph], uv: corner_uvs(&c).map(|q| [q.x, q.y]), cover: None, alpha: 1.0 };
        let mut f = vfx::compose(&s, (pw * k) as u32, (ph * k) as u32, self.p.background);
        c.color.apply(&mut f.rgba);
        let mut hs = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&(m.id, n, format!("{:?}{:?}{:?}", s.place, s.uv, c.color), f.w, f.h), &mut hs);
        Some((std::hash::Hasher::finish(&hs), Arc::new(f)))
    }

    /// Miniatura na gaveta: a imagem, a moldura e o nome embaixo.
    fn card(ui: &mut Ui, p: &Palette, w: f32, tex: &TextureHandle, label: &str, on: bool, sense: Sense) -> egui::Response {
        // no vertical, mais alta, para a imagem não ficar pequena
        let ih = (w * if tex.size_vec2().x < tex.size_vec2().y * 0.95 { 1.15 } else { 0.56 }).round();
        let (r, resp) = ui.allocate_exact_size(vec2(w, ih + 21.0), sense);
        let img = Rect::from_min_size(r.min, vec2(w, ih));
        Self::card_image(ui, img, tex);
        let st = match (on, resp.hovered()) {
            (true, _) => Stroke::new(2.0f32, p.accent),
            (_, true) => Stroke::new(1.0f32, p.muted),
            _ => Stroke::new(1.0f32, p.border),
        };
        ui.painter().rect_stroke(img, 5, st, StrokeKind::Inside);
        let mut job = egui::text::LayoutJob::simple_singleline(tr(label), FontId::proportional(11.5), if on || resp.hovered() { p.text } else { p.muted });
        job.wrap = egui::text::TextWrapping::truncate_at_width(w - 2.0);
        let g = ui.painter().layout_job(job);
        ui.painter().galley(pos2(img.center().x - g.size().x / 2.0, img.max.y + 3.0), g, p.text);
        resp
    }

    fn card_image(ui: &Ui, img: Rect, tex: &TextureHandle) {
        let pt = ui.painter_at(img);
        pt.rect_filled(img, 5, Color32::from_gray(14));
        let s = tex.size_vec2();
        let k = (img.width() / s.x).min(img.height() / s.y);
        // quase da mesma proporção: preenche
        let k = if s.x >= s.y { (img.width() / s.x).max(img.height() / s.y) } else { k };
        pt.image(tex.id(), Rect::from_center_size(img.center(), s * k), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }

    /// Põe um efeito na linha do tempo em `t` e mostra como ficou.
    fn add_fx(&mut self, kind: FxKind, t: f64) {
        let sound = kind.is_sound();
        if self.p.main.is_empty() && (!sound || self.p.audio.is_empty()) {
            return;
        }
        self.snap();
        let mut e = Effect::new(kind, t.max(0.0));
        // sem som no vídeo, o efeito vale para as faixas de áudio
        e.alt = sound && !self.p.main.iter().any(|c| !c.mute && self.p.media(c.media).is_some_and(|m| m.audio));
        // no vertical, a área nasce com a mesma forma (senão o círculo ficaria esticado)
        let (pw, ph) = (self.p.width as f32, self.p.height as f32);
        if pw < ph && e.kind.aim() == Aim::Area && e.kind != FxKind::MarcaTexto {
            e.w = 0.6;
            e.h = if e.kind == FxKind::Lupa { 0.6 } else { 0.4 } * pw / ph;
        }
        // não passa do fim do vídeo (sem ficar curto demais)
        let last = if sound { self.p.duration() } else { self.p.main_end() };
        if last - e.start < e.dur {
            e.dur = (last - e.start).max(0.3);
            e.start = e.start.min(last - 0.3).max(0.0);
        }
        e.id = self.p.new_id();
        e.lane = self.p.free_fx_lane(e.start, e.dur, sound);
        self.sel = Sel::Fx(e.id);
        self.p.effects.push(e);
        self.play_fx(self.p.effects.len() - 1);
    }

    /// Toca o bloco. O que se aponta na prévia para no meio, com o efeito na tela, para pôr no lugar.
    fn play_fx(&mut self, i: usize) {
        let e = &self.p.effects[i];
        // o de som toca um pouco antes, para comparar, e até o eco sumir
        let (before, after) = if e.kind.is_sound() { (0.7, e.tail().clamp(0.4, 2.5)) } else { (0.0, 0.2) };
        let stop = if e.kind.aim() == Aim::Nada { (e.end() + after).min(self.p.duration() - 0.02) } else { e.best_time() };
        self.player.seek((e.start - before).max(0.0));
        self.player.play(&self.p);
        self.player.stop_at = Some(stop);
    }

    fn effects_drawer(&mut self, ui: &mut Ui, p: &Palette) {
        widgets::segmented(ui, p, &mut self.fx_sound, &[(false, "Vídeo"), (true, "Som")]);
        ui.add_space(6.0);
        if self.fx_sound {
            self.sounds_drawer(ui, p);
            return;
        }
        let ctx = ui.ctx().clone();
        let ready = !self.p.main.is_empty();
        let hint = if ready && widgets::touch() { "Toque para pôr na agulha." } else if ready { "Clique para pôr na agulha, ou arraste para a linha do tempo." } else { "Os efeitos mudam o vídeo: ponha um clipe na linha do tempo primeiro." };
        ui.add(egui::Label::new(RichText::new(tr(hint)).size(12.0).color(p.muted)).wrap());
        // o quadro da agulha; tocando, fica o de antes (as miniaturas não mudam o tempo todo)
        if self.fx_cards.is_none() || !self.player.playing {
            let at = self.p.at(self.player.t).0;
            let f = at.and_then(|h| self.small_frame(&ctx, h.index, h.local)).unwrap_or_else(|| (0, Arc::new(Frame { w: 168, h: 94, rgba: sample_scene(168, 94) })));
            if self.fx_cards.as_ref().is_none_or(|c| c.0 != f.0) {
                self.fx_cards = Some((f.0, f.1, HashMap::new()));
            }
        }
        let (key, base, mut texs) = self.fx_cards.take().unwrap();
        let paint = |ctx: &egui::Context, k: FxKind, t: Option<f64>, old: Option<TextureHandle>| {
            let mut e = Effect::new(k, 0.0);
            // numa miniatura, os efeitos leves precisam aparecer
            e.strength = (e.strength * 1.5).min(1.0);
            e.id = 5;
            let t = t.map_or(e.best_time(), |t| (t * if e.dur > 2.0 { 1.5 } else { 1.0 }) % (e.dur + 0.25));
            let img = vfx::apply((*base).clone(), &vfx::active(std::slice::from_ref(&e), t), t);
            let ci = egui::ColorImage::from_rgba_unmultiplied([img.w as usize, img.h as usize], &img.rgba);
            match old {
                Some(mut x) => {
                    x.set(ci, egui::TextureOptions::LINEAR);
                    x
                }
                None => ctx.load_texture(format!("efeito_{k:?}"), ci, egui::TextureOptions::LINEAR),
            }
        };
        let time = ui.input(|i| i.time);
        let gap = 8.0;
        let w = ((ui.available_width() - gap) / 2.0).floor().max(40.0);
        let mut add = None;
        for (name, kinds) in vfx::GROUPS {
            section(ui, p, name);
            for row in kinds.chunks(2) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for &k in row {
                        let tex = texs.entry(k).or_insert_with(|| paint(&ctx, k, None, None)).clone();
                        let r = ui.add_enabled_ui(ready, |ui| Self::card(ui, p, w, &tex, k.label(), false, widgets::drag_or_click())).inner;
                        #[cfg(test)]
                        self.fx_rects.insert(k, r.rect);
                        // com o mouse em cima, o efeito anda
                        let id = r.id.with("anda");
                        let since: Option<f64> = ui.data(|d| d.get_temp(id)).flatten();
                        if r.hovered() && !widgets::touch() {
                            let t0 = since.unwrap_or(time);
                            ui.data_mut(|d| d.insert_temp(id, Some(t0)));
                            let _ = paint(&ctx, k, Some(time - t0), Some(tex));
                            ctx.request_repaint();
                        } else if since.is_some() {
                            ui.data_mut(|d| d.insert_temp(id, None::<f64>));
                            let _ = paint(&ctx, k, None, Some(tex));
                        }
                        r.dnd_set_drag_payload(k);
                        if r.clicked() {
                            add = Some(k);
                        }
                    }
                });
            }
        }
        self.fx_cards = Some((key, base.clone(), texs));
        if let Some(k) = add {
            self.add_fx(k, self.player.t);
        }
    }

    /// Efeitos na voz e no áudio: um cartão com ícone para cada um.
    fn sounds_drawer(&mut self, ui: &mut Ui, p: &Palette) {
        let ready = !self.p.main.is_empty() || !self.p.audio.is_empty();
        let hint = if ready && widgets::touch() { "Toque para pôr na agulha e ouvir." } else if ready { "Clique para pôr na agulha e ouvir, ou arraste para a linha do tempo." } else { "Os efeitos mudam o som do projeto: ponha um vídeo ou um áudio primeiro." };
        ui.add(egui::Label::new(RichText::new(tr(hint)).size(12.0).color(p.muted)).wrap());
        let gap = 8.0;
        let w = ((ui.available_width() - gap) / 2.0).floor().max(40.0);
        let mut add = None;
        for (name, kinds) in vfx::SOUNDS {
            section(ui, p, name);
            for row in kinds.chunks(2) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for &k in row {
                        let resp = ui.add_enabled_ui(ready, |ui| {
                            let (r, resp) = ui.allocate_exact_size(vec2(w, 58.0), widgets::drag_or_click());
                            let hot = resp.hovered();
                            ui.painter().rect_filled(r, 5, p.input);
                            ui.painter().rect_stroke(r, 5, Stroke::new(1.0f32, if hot { p.muted } else { p.border }), StrokeKind::Inside);
                            crate::ico::text(ui.painter(), r.center() - vec2(0.0, 9.0), Align2::CENTER_CENTER, k.icon(), 21.0, if hot { p.accent } else { p.text });
                            ui.painter().text(r.center() + vec2(0.0, 16.0), Align2::CENTER_CENTER, tr(k.label()), FontId::proportional(11.5), if hot { p.text } else { p.muted });
                            resp
                        });
                        let resp = resp.inner;
                        #[cfg(test)]
                        self.fx_rects.insert(k, resp.rect);
                        resp.dnd_set_drag_payload(k);
                        if resp.clicked() {
                            add = Some(k);
                        }
                    }
                });
                ui.add_space(4.0);
            }
        }
        if let Some(k) = add {
            self.add_fx(k, self.player.t);
        }
    }

    /// O corte escolhido na linha do tempo (o clipe depois dele), ou o corte antes do clipe escolhido.
    fn trans_target(&self) -> Option<usize> {
        match self.sel {
            Sel::Cut(id) | Sel::Clip(id) => self.p.main.iter().position(|c| c.id == id).filter(|i| *i > 0),
            _ => None,
        }
    }

    /// Toca o trecho em volta da transição de entrada do clipe `i` e para logo depois.
    fn play_transition(&mut self, i: usize) {
        let starts = self.p.starts();
        let Some(&s) = starts.get(i) else { return };
        let tl = self.p.trans_len(i);
        self.player.seek((s - 0.8).max(0.0));
        self.player.play(&self.p);
        self.player.stop_at = Some(s + tl + 0.6);
    }

    /// Os quadros das miniaturas: o fim do clipe que sai e o começo do que entra no corte escolhido (sem ele, do
    /// primeiro corte; com um clipe só, o começo e o fim dele).
    fn trans_cards(&mut self, ctx: &egui::Context, target: Option<usize>) {
        let last = self.p.main.len().saturating_sub(1);
        let i = target.or_else(|| self.p.at(self.player.t).0.map(|h| h.index).filter(|i| *i > 0)).unwrap_or(1).min(last);
        let len = |s: &Self, i: usize| s.p.main.get(i).map_or(0.0, |c| c.len());
        let (a, b) = if last == 0 {
            let l = len(self, 0);
            (self.small_frame(ctx, 0, 0.1), self.small_frame(ctx, 0, (l - 0.1).max(0.0)))
        } else {
            let l = len(self, i - 1);
            (self.small_frame(ctx, i - 1, (l - 0.15).max(0.0)), self.small_frame(ctx, i, 0.15))
        };
        let (a, mut b) = match (a, b) {
            (Some(a), Some(b)) => (a, b),
            _ => {
                let s = Frame { w: 168, h: 94, rgba: sample_scene(168, 94) };
                ((1, Arc::new(s.clone())), (1, Arc::new(s)))
            }
        };
        // um corte no meio da mesma cena: os dois quadros são quase iguais, e a miniatura não mostraria nada
        let diff: u64 = a.1.rgba.iter().zip(&b.1.rgba).step_by(7).map(|(x, y)| x.abs_diff(*y) as u64).sum();
        if diff / (a.1.rgba.len() as u64 / 7).max(1) < 14 {
            let mut f = (*b.1).clone();
            let w = f.w as usize * 4;
            for row in f.rgba.chunks_exact_mut(w) {
                for x in 0..w / 8 {
                    for k in 0..4 {
                        row.swap(x * 4 + k, w - (x + 1) * 4 + k);
                    }
                }
            }
            Color { look: Look::Quente, brightness: 0.12, ..Color::default() }.apply(&mut f.rgba);
            b = (b.0 ^ 0x5555, Arc::new(f));
        }
        if self.tr_cards.as_ref().is_none_or(|c| c.0 != [a.0, b.0]) {
            self.tr_cards = Some(([a.0, b.0], [a.1, b.1], HashMap::new()));
        }
    }

    fn transitions_drawer(&mut self, ui: &mut Ui, p: &Palette) {
        let target = self.trans_target();
        let first = matches!(self.sel, Sel::Clip(id) if self.p.main.first().is_some_and(|c| c.id == id));
        let current = target.and_then(|i| self.p.main[i].transition);
        // vários clipes escolhidos: o corte antes de cada um
        let list = self.picked();
        let many: Vec<usize> = if list.len() > 1 { (1..self.p.main.len()).filter(|i| list.contains(&Sel::Clip(self.p.main[*i].id))).collect() } else { Vec::new() };
        let hint = match (target, first) {
            _ if !many.is_empty() => "Clique numa transição: ela entra no corte antes de cada clipe escolhido.",
            (Some(_), _) if matches!(self.sel, Sel::Cut(_)) => "Clique numa transição: ela entra no corte escolhido e toca na prévia.",
            (Some(_), _) => "Clique numa transição: ela entra no corte antes do clipe escolhido e toca na prévia.",
            (None, _) if self.p.main.len() < 2 => "As transições ficam entre dois clipes. Divida o vídeo (S) ou ponha outro clipe depois dele.",
            (None, true) => "O primeiro clipe não tem corte antes dele. Clique no botão entre dois clipes na linha do tempo.",
            (None, false) => "Clique no botão entre dois clipes na linha do tempo e escolha a transição.",
        };
        ui.add(egui::Label::new(RichText::new(tr(hint)).size(12.0).color(p.muted)).wrap());
        ui.add_space(6.0);
        self.trans_cards(ui.ctx(), target);
        let (keys, pair, mut texs) = self.tr_cards.take().unwrap();
        let paint = |ctx: &egui::Context, k: TransKind, u: f32, old: Option<TextureHandle>| {
            let img = vfx::transition(k, &pair[0], &pair[1], u);
            let ci = egui::ColorImage::from_rgba_unmultiplied([img.w as usize, img.h as usize], &img.rgba);
            match old {
                Some(mut x) => {
                    x.set(ci, egui::TextureOptions::LINEAR);
                    x
                }
                None => ctx.load_texture(format!("transicao_{k:?}"), ci, egui::TextureOptions::LINEAR),
            }
        };
        // parada no ponto em que dá para ver o que ela faz
        let rest = |k: TransKind| match k {
            TransKind::Preto | TransKind::Flash => 0.3,
            TransKind::Desfoque | TransKind::FlashLuz => 0.36,
            TransKind::Chicote | TransKind::ZoomDesfoque => 0.33,
            TransKind::Giro => 0.31,
            TransKind::Zoom => 0.42,
            _ => 0.5,
        };
        let gap = 8.0;
        let w = ((ui.available_width() - gap) / 2.0).floor().max(40.0);
        let ctx = ui.ctx().clone();
        let time = ui.input(|i| i.time);
        let mut clicked: Option<Option<TransKind>> = None;
        let none_on = target.is_some() && current.is_none();
        if crate::ico::labeled(ui, "fechar", "Sem transição", none_on).clicked() {
            clicked = Some(None);
        }
        for (name, range) in TransKind::GROUPS {
            section(ui, p, name);
            for row in TransKind::ALL[range].chunks(2) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for &k in row {
                        let on = match target {
                            Some(_) => current.is_some_and(|t| t.kind == k),
                            None => k == self.trans_kind,
                        };
                        let tex = texs.entry(k).or_insert_with(|| paint(&ctx, k, rest(k), None)).clone();
                        let r = Self::card(ui, p, w, &tex, k.label(), on, Sense::click());
                        let id = r.id.with("anda");
                        let since: Option<f64> = ui.data(|d| d.get_temp(id)).flatten();
                        if r.hovered() && !widgets::touch() {
                            let t0 = since.unwrap_or(time);
                            ui.data_mut(|d| d.insert_temp(id, Some(t0)));
                            // para um pouco em cada clipe antes de repetir
                            let u = (((time - t0) % 1.7) as f32 - 0.2) / 0.9;
                            let _ = paint(&ctx, k, u.clamp(0.0, 1.0), Some(tex));
                            ctx.request_repaint();
                        } else if since.is_some() {
                            ui.data_mut(|d| d.insert_temp(id, None::<f64>));
                            let _ = paint(&ctx, k, rest(k), Some(tex));
                        }
                        if r.clicked() {
                            clicked = Some(Some(k));
                        }
                    }
                });
            }
        }
        self.tr_cards = Some((keys, pair.clone(), texs));
        if let Some(o) = clicked {
            if let Some(k) = o {
                self.trans_kind = k;
            }
            if !many.is_empty() {
                self.snap();
                for i in &many {
                    self.p.set_transition(*i, o.map(|kind| Transition { kind, dur: self.trans_dur }));
                }
                if o.is_some() {
                    self.play_transition(many[0]);
                }
            } else if let Some(i) = target {
                self.snap();
                let dur = current.map_or(self.trans_dur, |t| t.dur);
                self.p.set_transition(i, o.map(|kind| Transition { kind, dur }));
                self.sel = Sel::Cut(self.p.main[i].id);
                if o.is_some() {
                    self.play_transition(i);
                }
            }
        }
        ui.add_space(4.0);
        // a duração é a da transição escolhida; sem ela, a das próximas
        match target.and_then(|i| self.p.main[i].transition.map(|t| (i, t))) {
            Some((i, mut t)) => {
                let r = sl(ui, p, "Duração", crate::widgets::Slider::new(&mut t.dur, 0.1..=2.0).suffix(" s").fixed_decimals(1).step_by(0.05));
                self.track(&r);
                if self.p.main[i].transition != Some(t) {
                    self.p.set_transition(i, Some(t));
                    for k in &many {
                        if let Some(o) = self.p.main[*k].transition {
                            self.p.set_transition(*k, Some(Transition { dur: t.dur, ..o }));
                        }
                    }
                    self.trans_dur = t.dur;
                }
                if crate::ico::labeled(ui, "tocar", "Ver a transição", false).clicked() {
                    self.play_transition(i);
                }
            }
            None => {
                sl(ui, p, "Duração", crate::widgets::Slider::new(&mut self.trans_dur, 0.1..=2.0).suffix(" s").fixed_decimals(1).step_by(0.05));
            }
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if widgets::secondary(ui, p, "Aplicar em todos os cortes", self.p.main.len() > 1) {
                self.snap();
                let t = Transition { kind: self.trans_kind, dur: self.trans_dur };
                for i in 1..self.p.main.len() {
                    self.p.set_transition(i, Some(t));
                }
            }
            if widgets::secondary(ui, p, "Tirar todas", self.p.main.iter().any(|c| c.transition.is_some())) {
                self.snap();
                for i in 1..self.p.main.len() {
                    self.p.set_transition(i, None);
                }
            }
        });
    }

    /// Região (marcador com fim) do trecho marcado com I e O.
    fn add_region(&mut self) {
        let (Some(a), Some(b)) = self.mark else { return };
        if b <= a {
            return;
        }
        self.snap();
        let id = self.p.new_id();
        let n = self.p.markers.len() + 1;
        self.p.markers.push(Marker { id, t: a, end: Some(b), name: format!("{} {n}", tr("Região")) });
        self.sel = Sel::Marker(id);
    }

    fn add_marker(&mut self) {
        self.snap();
        let id = self.p.new_id();
        let n = self.p.markers.len() + 1;
        self.p.markers.push(Marker { id, t: self.player.t, end: None, name: format!("{} {n}", tr("Marcador")) });
        self.sel = Sel::Marker(id);
    }

    // ------------------------------------------------------------- transcrição e IA

    /// Palavras da linha do tempo, na ordem (recalcula só quando a faixa principal muda).
    fn timeline_words(&mut self) -> Vec<TWord> {
        if let Some((main, w)) = &self.tw_cache {
            if *main == self.p.main {
                return w.clone();
            }
        }
        let mut out = Vec::new();
        for (s, c) in self.p.starts().iter().zip(&self.p.main) {
            let Some(m) = self.p.media(c.media) else { continue };
            let Some(ws) = self.words.get(&m.path) else { continue };
            for w in ws.iter().filter(|w| w.s >= c.src_in - 0.05 && w.e <= c.src_out + 0.05) {
                out.push(TWord { a: s + (w.s - c.src_in).max(0.0) / c.speed, b: s + (w.e.min(c.src_out) - c.src_in) / c.speed, text: w.t.clone() });
            }
        }
        self.tw_cache = Some((self.p.main.clone(), out.clone()));
        out
    }

    fn words_file(path: &Path) -> PathBuf {
        let k = format!("{:x}", crate::tools::file_size(path) ^ path.to_string_lossy().len() as u64 * 2654435761);
        vmedia::cache_dir().join(format!("{}_{k}.palavras.json", crate::tools::file_name(path).replace(['.', ' '], "_")))
    }

    fn load_words(&mut self) {
        for m in self.p.media.clone() {
            if m.audio && !self.words.contains_key(&m.path) {
                if let Some(w) = std::fs::read_to_string(Self::words_file(&m.path)).ok().and_then(|t| serde_json::from_str::<Vec<W>>(&t).ok()) {
                    self.words.insert(m.path.clone(), w);
                    self.tw_cache = None;
                }
            }
        }
    }

    fn transcript_drawer(&mut self, ui: &mut Ui, p: &Palette) {
        self.load_words();
        let used: Vec<PathBuf> = {
            let mut v: Vec<PathBuf> = self.p.main.iter().filter_map(|c| self.p.media(c.media)).filter(|m| m.audio).map(|m| m.path.clone()).collect();
            v.dedup();
            v
        };
        let running = self.ai.state().running;
        self.captions_bar(ui, p);
        self.captions_editor(ui, p);
        if used.is_empty() {
            return;
        }
        section(ui, p, "Transcrição");
        // ainda não feita, ou feita e sem achar fala
        let pending: Vec<PathBuf> = used.iter().filter(|f| self.words.get(*f).is_none_or(|w| w.is_empty())).cloned().collect();
        let tried = pending.iter().any(|f| self.words.contains_key(f));
        if pending.is_empty() && !self.redo_words {
            if crate::ico::labeled(ui, "refazer", "Transcrever de novo", false).clicked() {
                self.redo_words = true;
            }
        } else {
            let hint = if tried { "Nenhuma fala encontrada. Escolha o idioma, um modelo mais preciso ou marque a voz baixa e tente de novo." } else { "Transcreva a fala para cortar pelo texto e gerar legendas. Fica guardado para a próxima vez." };
            ui.add(egui::Label::new(RichText::new(tr(hint)).size(12.0).color(if tried { p.text } else { p.muted })).wrap());
            ui.add_space(4.0);
            let w = ui.available_width() - 8.0;
            egui::ComboBox::from_id_salt("modelo_whisper").wrap_mode(egui::TextWrapMode::Truncate).width(w).selected_text(tr(self.wmodel.label())).show_ui(ui, |ui| {
                for m in crate::transcribe::WModel::ALL {
                    ui.selectable_value(&mut self.wmodel, m, tr(m.label()));
                }
            });
            egui::ComboBox::from_id_salt("idioma_whisper").wrap_mode(egui::TextWrapMode::Truncate).width(w).selected_text(tr(crate::transcribe::LANGS[self.wlang].1)).show_ui(ui, |ui| {
                for (i, (_, n)) in crate::transcribe::LANGS.iter().enumerate() {
                    ui.selectable_value(&mut self.wlang, i, tr(n));
                }
            });
            crate::widgets::check(ui, &mut self.wquiet, tr("Voz baixa: aumentar o som antes"));
            ui.add_space(2.0);
            let files = if pending.is_empty() { used.clone() } else { pending };
            ui.horizontal(|ui| {
                if widgets::primary(ui, p, if tried { "Tentar de novo" } else if self.redo_words { "Transcrever de novo" } else { "Transcrever" }, !running) {
                    self.transcribe(ui.ctx(), files);
                }
                if self.redo_words && !tried && widgets::secondary(ui, p, "Cancelar", !running) {
                    self.redo_words = false;
                }
            });
        }
        job_line(ui, p, &self.ai);
        ui.add_space(8.0);
        let words = self.timeline_words();
        if words.is_empty() {
            return;
        }
        // seleção e ações
        let sel = self.wsel.map(|(a, b)| (a.min(b), a.max(b)));
        ui.horizontal_wrapped(|ui| {
            if widgets::secondary(ui, p, "Apagar a seleção", sel.is_some()) {
                if let Some((a, b)) = sel {
                    let (t0, t1) = (words[a].a, words[b.min(words.len() - 1)].b);
                    self.snap();
                    self.p.remove_range(t0, t1 + 0.04);
                    self.wsel = None;
                }
            }
            if widgets::secondary(ui, p, "Gerar legendas", true) {
                self.make_captions(&words);
            }
        });
        widgets::hint(ui, p, "Clique numa palavra para ir até ela; Shift+clique escolhe um trecho.");
        ui.add_space(4.0);
        // em linhas de até 7 palavras, para a lista rolar leve mesmo com horas de fala
        let rows: Vec<(usize, usize)> = {
            let mut v = Vec::new();
            let mut i = 0;
            while i < words.len() {
                let mut j = i + 1;
                while j < words.len() && j - i < 7 && words[j].a - words[j - 1].b < 0.8 {
                    j += 1;
                }
                v.push((i, j));
                i = j;
            }
            v
        };
        let now = self.player.t;
        let mut click: Option<(usize, bool)> = None;
        egui::ScrollArea::vertical().id_salt("transcricao").max_height(ui.available_height().max(200.0)).auto_shrink([false, false]).show_rows(ui, 22.0, rows.len(), |ui, range| {
            for &(i, j) in &rows[range] {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    ui.label(RichText::new(fmt(words[i].a)).size(10.5).color(p.muted).monospace());
                    for k in i..j {
                        let w = &words[k];
                        let inside = sel.is_some_and(|(a, b)| k >= a && k <= b);
                        let current = now >= w.a && now < w.b;
                        let mut rt = RichText::new(w.text.trim()).size(13.0).color(p.text);
                        if current {
                            rt = rt.color(p.accent).strong();
                        }
                        let r = ui.add(egui::Label::new(rt).sense(Sense::click()));
                        if inside {
                            ui.painter().rect_filled(r.rect.expand(1.0), 3, p.accent.gamma_multiply(0.3));
                        }
                        if r.clicked() {
                            click = Some((k, ui.input(|i| i.modifiers.shift)));
                        }
                    }
                });
            }
        });
        if let Some((k, shift)) = click {
            match (shift, self.wsel) {
                (true, Some((a, _))) => self.wsel = Some((a, k)),
                _ => self.wsel = Some((k, k)),
            }
            self.player.seek(words[k].a);
        }
    }

    /// Transcreve os arquivos (de novo, se já estavam feitos: o resultado velho fica até o novo chegar).
    fn transcribe(&mut self, ctx: &egui::Context, files: Vec<PathBuf>) {
        let (model, out, lang, quiet) = (self.wmodel, self.ai_out.clone(), crate::transcribe::LANGS[self.wlang].0, self.wquiet);
        self.ai.start(ctx, move |ctl| {
            let n = files.len();
            for (i, f) in files.iter().enumerate() {
                ctl.status(format!("{} {}…", tr("Transcrevendo"), crate::tools::file_name(f)));
                match crate::transcribe::word_timestamps_with(f, model, lang, quiet, &|x| ctl.progress((i as f32 + x) / n as f32), &|| ctl.cancelled()) {
                    Ok(words) => {
                        let w: Vec<W> = words.into_iter().map(|w| W { s: w.start, e: w.end, t: w.text }).collect();
                        let _ = std::fs::create_dir_all(vmedia::cache_dir());
                        let _ = std::fs::write(Self::words_file(f), serde_json::to_string(&w).unwrap_or_default());
                        out.lock().unwrap().push(AiResult::Words(f.clone(), w));
                    }
                    Err(e) => {
                        ctl.log(LogKind::Err, format!("✖ {e}"));
                        ctl.status("Erro.");
                        return;
                    }
                }
            }
            ctl.status("Pronto.");
            ctl.progress(1.0);
        });
    }

    /// Escrever uma legenda, carregar ou salvar um arquivo.
    fn captions_bar(&mut self, ui: &mut Ui, p: &Palette) {
        let any = self.p.items.iter().any(|i| i.name == CAPTION);
        ui.horizontal_wrapped(|ui| {
            if widgets::primary(ui, p, "+ Legenda", true) {
                self.add_caption();
            }
            if widgets::secondary(ui, p, "Carregar…", true) {
                crate::picker::Dialog::new("video_legendas").filter("Legendas", &SUBS).pick_file();
            }
            if any && widgets::secondary(ui, p, "Salvar…", true) {
                self.save_subs();
            }
        });
        // a legenda foi feita para o vídeo inteiro ou para o que está montado aqui?
        if let Some((cues, name)) = self.loaded_subs.clone() {
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(format!("{name}: {} {}", cues.len(), tr("legendas"))).color(p.text)).wrap());
            ui.add(egui::Label::new(RichText::new(tr("Os tempos dela são de qual vídeo?")).size(12.0).color(p.muted)).wrap());
            ui.horizontal_wrapped(|ui| {
                if widgets::secondary(ui, p, "Do original, antes dos cortes", true) {
                    let cues = self.subs_from_source(&cues, &name);
                    self.loaded_subs = None;
                    self.put_captions(cues);
                }
                if widgets::secondary(ui, p, "Deste projeto", true) {
                    self.loaded_subs = None;
                    self.put_captions(cues.clone());
                }
            });
        }
        if !any && self.loaded_subs.is_none() {
            ui.add(egui::Label::new(RichText::new(tr("Escreva na agulha, carregue um arquivo .srt, .vtt ou .ass, ou gere pela transcrição.")).size(12.0).color(p.muted)).wrap());
        }
        ui.add_space(4.0);
    }

    pub fn is_subtitle(f: &Path) -> bool {
        SUBS.contains(&crate::tools::ext_lower(f).as_str())
    }

    /// Lê um arquivo de legenda. Se os cortes mudaram os tempos do vídeo, pergunta de qual deles é a legenda.
    pub fn load_subs(&mut self, f: &Path) {
        let cues = match read_subs(f) {
            Ok(c) if !c.is_empty() => c,
            Ok(_) => return self.say(false, format!("✖ {}", tr("Não achei legendas nesse arquivo."))),
            Err(e) => return self.say(false, format!("✖ {e}")),
        };
        self.drawer = Some(Drawer::Transcricao);
        let moved = self.p.starts().iter().zip(&self.p.main).any(|(s, c)| (s - c.src_in).abs() > 0.05 || c.speed != 1.0);
        if moved {
            self.loaded_subs = Some((cues, crate::tools::file_name(f)));
        } else {
            self.put_captions(cues);
        }
    }

    /// Passa os tempos do arquivo original para a linha do tempo: cada legenda vai para onde aquele trecho está agora, e
    /// o que foi cortado some.
    fn subs_from_source(&self, cues: &[(f64, f64, String)], name: &str) -> Vec<(f64, f64, String)> {
        let stem = |s: &str| s.rsplit_once('.').map_or(s, |x| x.0).to_lowercase();
        // o vídeo com o mesmo nome da legenda; senão, o que ocupa mais tempo
        let media = self.p.main.iter().filter_map(|c| self.p.media(c.media)).find(|m| stem(name).starts_with(&stem(&m.name()))).map(|m| m.id).or_else(|| {
            let mut time: HashMap<u64, f64> = HashMap::new();
            for c in &self.p.main {
                *time.entry(c.media).or_default() += c.len();
            }
            time.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
        });
        let mut out = Vec::new();
        for (s, c) in self.p.starts().iter().zip(&self.p.main).filter(|(_, c)| Some(c.media) == media) {
            for (a, b, text) in cues {
                let (x, y) = (a.max(c.src_in), b.min(c.src_out));
                // só um restinho da frase ficou deste lado do corte: não aparece
                if y - x > 0.15 && (y - x) / (b - a) > 0.25 {
                    out.push((s + (x - c.src_in) / c.speed, s + (y - c.src_in) / c.speed, text.clone()));
                }
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    fn save_subs(&mut self) {
        let name = self.path.as_ref().and_then(|f| f.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| tr("Legendas"));
        crate::picker::Dialog::new("video_salvar_legendas").filter("SRT", &["srt"]).name(format!("{name}.srt")).save_file();
    }

    fn save_subs_to(&mut self, f: PathBuf) {
        let mut cues: Vec<crate::captions::Cue> = self.p.items.iter().filter(|i| i.name == CAPTION).filter_map(|i| caption_text(i).map(|t| crate::captions::Cue { start: i.start, end: i.end(), text: t.replace('*', ""), words: Vec::new() })).collect();
        cues.sort_by(|a, b| a.start.total_cmp(&b.start));
        match std::fs::write(&f, crate::captions::to_srt(&cues)) {
            Ok(()) => self.say(true, format!("✔ {}", crate::tools::file_name(&f))),
            Err(e) => self.say(false, format!("✖ {e}")),
        }
    }

    /// Uma legenda nova na agulha, com o estilo das que já existem, pronta para escrever.
    fn add_caption(&mut self) {
        self.player.pause();
        let t = self.player.t;
        let caps: Vec<&Item> = self.p.items.iter().filter(|i| i.name == CAPTION).collect();
        // em cima de outra: começa quando ela acaba
        let t = caps.iter().find(|i| t >= i.start - 0.02 && t < i.end() - 0.02).map_or(t, |i| i.end());
        let next = caps.iter().map(|i| i.start).filter(|s| *s > t + 1e-3).fold(f64::MAX, f64::min);
        let dur = (next - t).min(2.5).max(0.3);
        self.snap();
        let id = self.new_caption(t, dur, "");
        self.sel = Sel::Item(id);
        self.cap_focus = Some(id);
        self.player.seek(t + 0.01);
    }

    /// Cria uma legenda (sem passo para desfazer). Segue o estilo, o lugar e a faixa das outras.
    fn new_caption(&mut self, start: f64, dur: f64, text: &str) -> u64 {
        let (pw, ph) = (self.p.width as f32, self.p.height as f32);
        let like = self.p.items.iter().find(|i| i.name == CAPTION).cloned();
        let id = self.p.new_id();
        let mut it = like.unwrap_or_else(|| {
            let vertical = ph > pw;
            let size = (ph.min(pw * 1.2) * if vertical { 0.045 } else { 0.058 }).round();
            let mut l = new_text_layer("", size);
            if let Some((_, mut s)) = text_presets().into_iter().find(|(n, _)| *n == "Legenda") {
                s.size = 100.0;
                s.apply(&mut l);
            }
            let lane = self.p.items.iter().map(|i| i.lane + 1).max().unwrap_or(0);
            Item { id, lane, start, dur, visual: Visual::Text(Box::new(l)), cx: pw / 2.0, cy: ph * if vertical { 0.7 } else { 0.86 }, w: pw * 0.86, h: size * 1.3, opacity: 1.0, anim_in: Anim::Nenhuma, anim_out: Anim::Nenhuma, name: CAPTION.into() }
        });
        (it.id, it.start, it.dur) = (id, start, dur);
        if let Visual::Text(l) = &mut it.visual {
            if let crate::photo::Content::Text { text: t, .. } = &mut l.content {
                *t = text.to_string();
            }
        }
        self.p.items.push(it);
        id
    }

    /// Troca as legendas do projeto por estas.
    fn put_captions(&mut self, cues: Vec<(f64, f64, String)>) {
        if cues.is_empty() {
            return self.say(false, format!("✖ {}", tr("Nenhuma legenda cai nos trechos que ficaram no projeto.")));
        }
        self.snap();
        // o estilo das antigas continua nas novas
        let like = self.p.items.iter().find(|i| i.name == CAPTION).cloned();
        let replaced = self.p.items.iter().any(|i| i.name == CAPTION);
        self.p.items.retain(|i| i.name != CAPTION);
        self.p.items.extend(like.clone());
        for (a, b, text) in &cues {
            self.new_caption(*a, (b - a).max(0.3), text.trim());
        }
        if let Some(l) = like {
            self.p.items.retain(|i| i.id != l.id);
        }
        self.say(true, format!("✔ {} {}{}", cues.len(), tr("legendas no projeto."), if replaced { format!(" {}", tr("As antigas saíram (Ctrl+Z traz de volta).")) } else { String::new() }));
    }

    /// As legendas, uma por linha, para corrigir o texto e mudar o estilo de todas de uma vez.
    fn captions_editor(&mut self, ui: &mut Ui, p: &Palette) {
        let mut ids: Vec<(u64, f64)> = self.p.items.iter().filter(|i| i.name == CAPTION).map(|i| (i.id, i.start)).collect();
        if ids.is_empty() {
            return;
        }
        ids.sort_by(|a, b| a.1.total_cmp(&b.1));
        section(ui, p, "Legendas");
        ui.label(RichText::new(format!("{} {}", ids.len(), tr("legendas • clique no tempo para ir até ela"))).size(12.0).color(p.muted));
        let mut chosen = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Estilo")).size(12.0).color(p.muted));
            egui::ComboBox::from_id_salt("estilo_legendas").wrap_mode(egui::TextWrapMode::Truncate).selected_text(tr("Aplicar em todas…")).show_ui(ui, |ui| {
                for (name, st) in text_presets() {
                    if ui.selectable_label(false, tr(name)).clicked() {
                        chosen = Some(st);
                    }
                }
            });
        });
        if let Some(st) = chosen {
            self.snap();
            for it in self.p.items.iter_mut().filter(|i| i.name == CAPTION) {
                if let Visual::Text(l) = &mut it.visual {
                    let mut s = st.clone();
                    s.size = 100.0;
                    s.apply(l);
                }
            }
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr("Posição")).size(12.0).color(p.muted));
            let ph = self.p.height as f32;
            for (label, y) in [("Em cima", 0.14), ("Meio", 0.5), ("Embaixo", if ph > self.p.width as f32 { 0.7 } else { 0.86 })] {
                if ui.small_button(tr(label)).clicked() {
                    self.snap();
                    for it in self.p.items.iter_mut().filter(|i| i.name == CAPTION) {
                        it.cy = ph * y;
                    }
                }
            }
        });
        // tamanho de todas (pelo da primeira)
        let first = self.p.items.iter().find(|i| i.name == CAPTION).and_then(|i| if let Visual::Text(l) = &i.visual { Some(text_size(l)) } else { None }).unwrap_or(40.0);
        let mut size = first;
        let r = sl(ui, p, "Tamanho", crate::widgets::Slider::new(&mut size, 10.0..=200.0).fixed_decimals(0));
        self.track(&r);
        if size != first {
            let f = size / first.max(1.0);
            for it in self.p.items.iter_mut().filter(|i| i.name == CAPTION) {
                if let Visual::Text(l) = &mut it.visual {
                    if let crate::photo::Content::Text { size: s, .. } = &mut l.content {
                        *s = (*s * f).clamp(6.0, 400.0);
                    }
                    if let Some(o) = &mut l.outline {
                        o.width *= f;
                    }
                }
            }
        }
        ui.add_space(4.0);
        let now = self.player.t;
        let mut seek = None;
        let mut del = None;
        self.caption_times(ui, p);
        // a que acabou de entrar aparece na lista, com o cursor nela
        let jump = self.cap_focus.and_then(|id| ids.iter().position(|x| x.0 == id));
        let list_h = (ids.len() as f32 * 32.0).min(ui.available_height().max(180.0) - 50.0).max(64.0);
        let mut area = egui::ScrollArea::vertical().id_salt("legendas_lista");
        if let Some(n) = jump {
            area = area.vertical_scroll_offset((n as f32 - 2.0).max(0.0) * 32.0);
        }
        area.max_height(list_h).auto_shrink([false, true]).show_rows(ui, 30.0, ids.len(), |ui, range| {
            for &(id, start) in &ids[range] {
                let Some(i) = self.p.items.iter().position(|x| x.id == id) else { continue };
                ui.horizontal(|ui| {
                    let it = &self.p.items[i];
                    let on = now >= it.start && now < it.end() || self.sel == Sel::Item(id);
                    if ui.selectable_label(on, RichText::new(fmt(start)).monospace().size(11.0)).clicked() {
                        seek = Some((id, start));
                    }
                    if let Visual::Text(l) = &mut self.p.items[i].visual {
                        if let crate::photo::Content::Text { text, .. } = &mut l.content {
                            let before = text.clone();
                            let r = ui.add(egui::TextEdit::singleline(text).hint_text(tr("Escreva a legenda")).desired_width((ui.available_width() - 54.0).max(60.0)));
                            if self.cap_focus == Some(id) {
                                // o passo para desfazer é o de pôr a legenda
                                if r.has_focus() {
                                    self.cap_focus = None;
                                } else {
                                    r.request_focus();
                                }
                            } else if r.gained_focus() {
                                self.hist.push(&self.p_before_edit(i, &before));
                                seek = Some((id, start));
                            }
                        }
                    }
                    if crate::ico::button(ui, "fechar", "Apagar esta legenda", true) {
                        del = Some(id);
                    }
                });
            }
        });
        if let Some((id, t)) = seek {
            self.sel = Sel::Item(id);
            self.player.seek(t + 0.01);
        }
        if let Some(id) = del {
            self.snap();
            self.p.items.retain(|x| x.id != id);
        }
        if widgets::secondary(ui, p, "Apagar todas as legendas", true) {
            self.snap();
            self.p.items.retain(|x| x.name != CAPTION);
        }
        ui.add_space(8.0);
    }

    /// Começo e fim da legenda escolhida, digitando, arrastando ou pela agulha.
    fn caption_times(&mut self, ui: &mut Ui, p: &Palette) {
        let Sel::Item(id) = self.sel else { return };
        let Some(i) = self.p.items.iter().position(|x| x.id == id && x.name == CAPTION) else { return };
        let (a0, b0) = (self.p.items[i].start, self.p.items[i].end());
        let (mut a, mut b) = (a0, b0);
        let now = self.player.t;
        for (label, v, tip) in [("Começo", &mut a, "Começar na agulha"), ("Fim", &mut b, "Terminar na agulha")] {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(60.0, 24.0), widgets::fwd(Align::Center), |ui| {
                    ui.set_min_size(vec2(60.0, 24.0));
                    ui.label(RichText::new(tr(label)).color(p.muted));
                });
                let r = ui.add(egui::DragValue::new(v).speed(0.02).range(0.0..=86400.0).custom_formatter(|v, _| clock(v)).custom_parser(parse_clock));
                self.track(&r);
                if crate::ico::button(ui, "dividir", tip, true) {
                    self.snap();
                    *v = now;
                }
            });
        }
        if a != a0 {
            self.p.items[i].start = a.min(b - 0.1).max(0.0);
            self.p.items[i].dur = (b - self.p.items[i].start).max(0.1);
        } else if b != b0 {
            self.p.items[i].dur = (b - a).max(0.1);
        }
        ui.add_space(4.0);
    }

    /// O projeto como estava antes da edição de texto que acabou de começar (o texto já pode ter mudado neste quadro).
    fn p_before_edit(&self, i: usize, before: &str) -> Project {
        let mut p = self.p.clone();
        if let Visual::Text(l) = &mut p.items[i].visual {
            if let crate::photo::Content::Text { text, .. } = &mut l.content {
                *text = before.to_string();
            }
        }
        p
    }

    fn make_captions(&mut self, words: &[TWord]) {
        let ws: Vec<crate::transcribe::Word> = words.iter().map(|w| crate::transcribe::Word { start: w.a, end: w.b, text: w.text.clone() }).collect();
        let cues = crate::captions::cues_from_words(&ws);
        if cues.is_empty() {
            return;
        }
        self.put_captions(cues.into_iter().map(|c| (c.start, c.end, c.text)).collect());
    }

    fn ai_drawer(&mut self, ui: &mut Ui, p: &Palette) {
        let running = self.ai.state().running;
        let main_media: Vec<Media> = {
            let mut v: Vec<Media> = Vec::new();
            for c in &self.p.main {
                if let Some(m) = self.p.media(c.media) {
                    if !v.iter().any(|x| x.id == m.id) {
                        v.push(m.clone());
                    }
                }
            }
            v
        };
        // cortar silêncios
        ui.label(RichText::new(tr("Cortar silêncios")).family(bold()).color(p.text));
        widgets::hint(ui, p, "Tira as pausas da faixa principal; o resto encosta.");
        sl_w(ui, p, "Silêncio abaixo de", 118.0, crate::widgets::Slider::new(&mut self.sil_db, -50.0..=-15.0).suffix(" dB").step_by(1.0));
        sl_w(ui, p, "Pausas maiores que", 118.0, crate::widgets::Slider::new(&mut self.sil_min, 0.2..=3.0).suffix(" s").fixed_decimals(1).step_by(0.1));
        if widgets::secondary(ui, p, "Cortar silêncios", !running && !main_media.is_empty()) {
            let (db, min, out) = (self.sil_db as f64, self.sil_min as f64, self.ai_out.clone());
            let files: Vec<PathBuf> = main_media.iter().filter(|m| m.audio).map(|m| m.path.clone()).collect();
            self.ai.start(ui.ctx(), move |ctl| {
                ctl.status("Procurando pausas…");
                let mut all = Vec::new();
                for f in files {
                    match crate::media::find_silences(&f, db, min) {
                        Ok(v) => all.push((f, v)),
                        Err(e) => ctl.log(LogKind::Err, format!("✖ {e}")),
                    }
                }
                out.lock().unwrap().push(AiResult::Silences(all));
                ctl.status("Pronto.");
                ctl.progress(1.0);
            });
        }
        ui.add_space(10.0);
        // melhores momentos
        ui.label(RichText::new(tr("Melhores momentos")).family(bold()).color(p.text));
        widgets::hint(ui, p, "A IA lê a fala e marca os trechos que funcionam sozinhos, como regiões.");
        if widgets::secondary(ui, p, "Achar os melhores momentos", !running && main_media.iter().any(|m| m.audio)) {
            let src = main_media.iter().find(|m| m.audio).map(|m| m.path.clone()).unwrap();
            let out = self.ai_out.clone();
            self.ai.start(ui.ctx(), move |ctl| {
                ctl.status("Procurando os melhores momentos…");
                let o = crate::highlights::Opts::default();
                match crate::highlights::find(&src, None, o, &|x| ctl.progress(x), &|| ctl.cancelled()) {
                    Ok((_, json)) => {
                        let moments = crate::cut_preset::read(&json).map(|pre| pre.cuts.iter().filter(|c| c.keep).enumerate().map(|(i, c)| (c.start, c.end.unwrap_or(c.start + 30.0), format!("{} {}", tr("Momento"), i + 1))).collect()).unwrap_or_default();
                        out.lock().unwrap().push(AiResult::Moments(src, moments));
                        ctl.status("Pronto.");
                    }
                    Err(e) => {
                        ctl.log(LogKind::Err, format!("✖ {e}"));
                        ctl.status("Erro.");
                    }
                }
                ctl.progress(1.0);
            });
        }
        ui.add_space(10.0);
        // vertical automático
        ui.label(RichText::new(tr("Seguir o rosto")).family(bold()).color(p.text));
        widgets::hint(ui, p, "Enquadra o clipe escolhido no rosto principal, com pontos a cada segundo. Ótimo em projetos 9:16.");
        let clip = match self.sel {
            Sel::Clip(id) => self.p.main.iter().find(|c| c.id == id).cloned(),
            _ => None,
        };
        if widgets::secondary(ui, p, "Seguir o rosto no clipe escolhido", !running && clip.as_ref().is_some_and(|c| self.p.media(c.media).is_some_and(|m| m.kind == MediaKind::Video))) {
            let c = clip.unwrap();
            let m = self.p.media(c.media).unwrap().clone();
            let (pw, ph) = (self.p.width as f64, self.p.height as f64);
            let out = self.ai_out.clone();
            self.ai.start(ui.ctx(), move |ctl| {
                ctl.status("Procurando o rosto…");
                match follow_face(&m, &c, pw, ph, &|x| ctl.progress(x), &|| ctl.cancelled()) {
                    Ok(keys) => {
                        out.lock().unwrap().push(AiResult::Faces(c.id, keys));
                        ctl.status("Pronto.");
                    }
                    Err(e) => {
                        ctl.log(LogKind::Err, format!("✖ {e}"));
                        ctl.status("Erro.");
                    }
                }
                ctl.progress(1.0);
            });
        }
        // batidas: da música escolhida, senão da primeira faixa de áudio
        let song = match self.sel {
            Sel::Audio(id) => self.p.audio.iter().find(|a| a.id == id).map(|a| a.media),
            _ => None,
        }
        .or_else(|| self.p.audio.first().map(|a| a.media));
        match song {
            Some(m) => {
                let name = self.p.media(m).map(|m| m.name()).unwrap_or_default();
                let Some(bpm) = self.p.beats.iter().find(|b| b.media == m).map(|b| b.bpm) else {
                    self.beats_panel(ui, p, m);
                    // o andamento já aparece junto do botão
                    return;
                };
                // os ajustes ficam no painel da música, à direita
                section(ui, p, "Batidas");
                ui.add(egui::Label::new(RichText::new(format!("{name}: {bpm:.0} BPM")).size(12.0).color(p.muted)).truncate());
                let id = self.p.audio.iter().find(|a| a.media == m).map(|a| a.id);
                if let Some(id) = id.filter(|id| self.sel != Sel::Audio(*id)) {
                    if widgets::secondary(ui, p, "Ajustar as batidas", true) {
                        self.sel = Sel::Audio(id);
                    }
                }
            }
            None => {
                section(ui, p, "Batidas");
                ui.add(egui::Label::new(RichText::new(tr("Ponha uma música na faixa de áudio para marcar o ritmo dela.")).size(12.0).color(p.muted)).wrap());
            }
        }
        ui.add_space(6.0);
        job_line(ui, p, &self.ai);
    }

    fn apply_ai(&mut self) {
        let list = std::mem::take(&mut *self.ai_out.lock().unwrap());
        for r in list {
            self.apply_one(r);
        }
    }

    fn apply_one(&mut self, r: AiResult) {
        match r {
            AiResult::Beats(media, f) => {
                // a mídia pode ter saído do projeto enquanto isso
                let Some(name) = self.p.media(media).map(|m| m.name()) else { return };
                self.snap();
                self.p.beats.retain(|b| b.media != media);
                let (bpm, n, clear) = (f.bpm, f.times.len(), f.clear);
                self.p.beats.push(Beats { media, bpm, times: f.times, first: f.first, every: 1, shift: 0.0 });
                if clear < crate::beats::CLEAR {
                    self.say(false, format!("{name}: {}", tr("o ritmo não é claro neste som. Confira as marcas antes de usar.")));
                } else {
                    self.say(true, format!("✔ {name}: {n} {}, {bpm:.0} BPM.", tr("batidas")));
                }
            }
            AiResult::Words(f, w) => {
                if w.is_empty() {
                    self.say(false, format!("A transcrição não achou fala em {}.", crate::tools::file_name(&f)));
                } else {
                    self.redo_words = false;
                }
                self.words.insert(f, w);
                self.tw_cache = None;
            }
            AiResult::Silences(all) => {
                // cada pausa vira intervalos da linha do tempo onde aquele trecho do arquivo aparece
                let mut ranges: Vec<(f64, f64)> = Vec::new();
                let pad = 0.12;
                for (i, c) in self.p.main.iter().enumerate() {
                    let Some(m) = self.p.media(c.media) else { continue };
                    let Some((_, sil)) = all.iter().find(|(f, _)| *f == m.path) else { continue };
                    for &(a, b) in sil {
                        let (a, b) = ((a + pad).max(c.src_in), (b - pad).min(c.src_out));
                        if b - a > 0.15 {
                            ranges.push((self.p.timeline_of(i, a), self.p.timeline_of(i, b)));
                        }
                    }
                }
                if ranges.is_empty() {
                    self.say(true, "Nenhuma pausa encontrada com esses ajustes.");
                    return;
                }
                self.snap();
                let before = self.p.duration();
                ranges.sort_by(|a, b| b.0.total_cmp(&a.0));
                for (a, b) in ranges.iter() {
                    self.p.remove_range(*a, *b);
                }
                self.say(true, format!("✔ {} pausas cortadas ({} a menos).", ranges.len(), fmt(before - self.p.duration())));
            }
            AiResult::Moments(src, list) => {
                self.snap();
                let mut n = 0;
                for (a, b, name) in list {
                    // do arquivo para a linha do tempo (o primeiro clipe que mostra esse trecho)
                    let hit = self.p.main.iter().enumerate().find(|(_, c)| self.p.media(c.media).is_some_and(|m| m.path == src) && a >= c.src_in && a < c.src_out).map(|(i, _)| i);
                    if let Some(i) = hit {
                        let (t0, t1) = (self.p.timeline_of(i, a), self.p.timeline_of(i, b.min(self.p.main[i].src_out)));
                        let id = self.p.new_id();
                        self.p.markers.push(Marker { id, t: t0, end: Some(t1), name });
                        n += 1;
                    }
                }
                self.say(true, format!("✔ {n} momentos marcados como regiões."));
            }
            AiResult::Faces(id, keys) => {
                if let Some(c) = self.p.main.iter().position(|c| c.id == id) {
                    self.snap();
                    self.p.main[c].keys = keys;
                    self.p.main[c].free = false;
                    self.say(true, "✔ Enquadramento seguindo o rosto.");
                }
            }
        }
    }

    // ------------------------------------------------------------- prévia

    fn image_tex(&mut self, ctx: &egui::Context, m: &Media) -> Option<TextureHandle> {
        if let Some(t) = self.images.get(&m.id) {
            return Some(t.clone());
        }
        let img = vmedia::image_rgba(&m.path).ok()?;
        let img = if img.width() > 1920 || img.height() > 1920 { image::DynamicImage::ImageRgba8(img).thumbnail(1920, 1920).to_rgba8() } else { img };
        let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
        let t = ctx.load_texture(format!("video_img_{}", m.id), ci, egui::TextureOptions::LINEAR);
        self.images.insert(m.id, t.clone());
        self.images_px.insert(m.id, Arc::new(Frame { w: img.width(), h: img.height(), rgba: img.into_raw() }));
        Some(t)
    }

    /// Miniatura da linha do tempo do arquivo `path` em `t` segundos.
    fn strip_tex(&mut self, ctx: &egui::Context, media: u64, path: &Path, t: f64) -> Option<TextureHandle> {
        let s = vmedia::strip(path)?;
        if s.frames.is_empty() {
            return None;
        }
        let i = (t / s.every) as usize;
        // a última miniatura vale até o fim do arquivo
        let i = if s.done { i.min(s.frames.len() - 1) } else { i };
        if i >= s.frames.len() {
            // ainda sendo feitas (vídeo longo): sem miniatura aqui por enquanto
            return None;
        }
        if let Some(t) = self.thumbs.get(&(media, i)) {
            return Some(t.clone());
        }
        if self.thumbs.len() > 900 {
            self.thumbs.clear();
        }
        let ci = egui::ColorImage::from_rgb([s.w as usize, s.h as usize], &s.frames[i]);
        let tex = ctx.load_texture(format!("mini_{media}_{i}"), ci, egui::TextureOptions::LINEAR);
        self.thumbs.insert((media, i), tex.clone());
        Some(tex)
    }

    /// Os pixels da miniatura do arquivo em `t`.
    fn strip_px(&mut self, media: u64, path: &Path, t: f64) -> Option<Arc<Frame>> {
        let s = vmedia::strip(path)?;
        let i = ((t / s.every).max(0.0) as usize).min(s.frames.len().checked_sub(1)?);
        if self.strips_px.len() > 60 {
            self.strips_px.clear();
        }
        let f = self.strips_px.entry((media, i)).or_insert_with(|| Arc::new(Frame { w: s.w, h: s.h, rgba: s.frames[i].chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect() }));
        Some(f.clone())
    }

    fn frame_tex(&mut self, ctx: &egui::Context, key: u64, f: &Arc<Frame>) -> TextureHandle {
        // com muitos clipes, só os últimos ficam na memória
        if self.frames.len() > 24 && !self.frames.contains_key(&key) {
            self.frames.clear();
            self.frames_px.clear();
        }
        self.frames_px.insert(key, f.clone());
        let ptr = Arc::as_ptr(f) as usize;
        let ci = || egui::ColorImage::from_rgba_unmultiplied([f.w as usize, f.h as usize], &f.rgba);
        match self.frames.get_mut(&key) {
            Some((t, p)) if *p == ptr => t.clone(),
            Some((t, p)) => {
                t.set(ci(), egui::TextureOptions::LINEAR);
                *p = ptr;
                t.clone()
            }
            None => {
                let t = ctx.load_texture(format!("quadro_{key}"), ci(), egui::TextureOptions::LINEAR);
                self.frames.insert(key, (t.clone(), ptr));
                t
            }
        }
    }

    /// Onde o quadro de origem fica no projeto (x, y, largura, altura), com o enquadramento `v` (como na exportação).
    fn placement(&self, m: &Media, c: &Clip, v: View) -> Rect {
        self.placement_fill(m, c, v, c.fill)
    }

    fn placement_fill(&self, m: &Media, c: &Clip, v: View, fill: bool) -> Rect {
        let [x, y, w, h] = c.place((self.p.width as f32, self.p.height as f32), (m.w, m.h), v, fill);
        Rect::from_min_size(pos2(x, y), vec2(w, h))
    }

    /// O pedido ao decodificador para o clipe (tamanho de acordo com a prévia e o zoom máximo do clipe).
    fn want_for(&self, path: PathBuf, m: &Media, src0: f64, speed: f64, color: Color, screen_w: f32, max_zoom: f32) -> Want {
        let (sw, sh) = (m.w.max(2) as f32, m.h.max(2) as f32);
        let target = (screen_w * max_zoom.max(1.0)).clamp(160.0, 1920.0);
        let w = ((target.min(sw) / 32.0).round() * 32.0).max(64.0);
        let h = ((w * sh / sw / 2.0).round() * 2.0).max(2.0);
        let hw = path == m.path && m.w * m.h > 1920 * 1088;
        Want { path, src0, speed, fps: self.p.fps.min(30.0), w: w as u32, h: h as u32, color, hw }
    }

    /// De onde saem os quadros do clipe `idx`: a chave do decodificador, o pedido e onde o clipe começa nele. Clipes que
    /// só foram divididos saem todos do mesmo, que assim não para nos cortes.
    fn clip_want(&self, idx: usize, m: &Media, screen_w: f32) -> (u64, Want, f64) {
        let first = self.p.run_start(idx);
        let head = &self.p.main[first];
        // largura do quadro inteiro (sem recorte) na tela, para decodificar no tamanho certo: a do clipe que pede mais
        let width = |c: &Clip| {
            let zoom = c.keys.iter().map(|k| k.zoom).fold(1.0, f32::max);
            let v = view_at(&c.keys, 0.0);
            let cut = (1.0 - c.crop[0] - c.crop[2]).max(0.02);
            let turned = if c.rotate % 180 == 90 { m.w as f32 / m.h.max(1) as f32 * (1.0 - c.crop[1] - c.crop[3]).max(0.02) / cut } else { 1.0 };
            self.placement(m, c, v).width() / v.zoom / cut * turned * zoom
        };
        let mut top = width(head);
        let mut i = first + 1;
        while i < self.p.main.len() && self.p.follows(i) && self.p.main[i].color == head.color {
            top = top.max(width(&self.p.main[i]));
            i += 1;
        }
        let want = self.want_for(vmedia::playable(&m.path), m, head.src_in, head.speed, head.color, screen_w * top / self.p.width as f32, 1.0);
        (head.id, want, (self.p.main[idx].src_in - head.src_in) / head.speed)
    }

    fn clip_frame(&mut self, ctx: &egui::Context, idx: usize, local: f64, screen_w: f32) -> Option<Shot> {
        let c = self.p.main.get(idx)?.clone();
        let m = self.p.media(c.media)?.clone();
        let v = view_at(&c.keys, local);
        let place = self.placement(&m, &c, v);
        let uv = corner_uvs(&c);
        let blur = (c.blur_bg && (!c.fill || c.free)).then(|| {
            let cover = Clip { free: false, ..c.clone() };
            self.placement_fill(&m, &cover, View::default(), true)
        });
        if m.kind == MediaKind::Image {
            let tex = self.image_tex(ctx, &m)?;
            return Some(Shot { tex, place, uv, blur, px: self.images_px.get(&m.id).cloned() });
        }
        let (key, want, at) = self.clip_want(idx, &m, screen_w);
        let src_t = c.src_at(local);
        let f = if self.player.playing {
            self.player.playing_frame(key, &want, at + local)
        } else {
            match self.player.still_at(ctx, key, &want, src_t) {
                // arrastando a agulha: enquanto o quadro exato não sai, a miniatura do ponto certo (na hora)
                Some((_, at)) if (at - src_t).abs() > 0.3 => None,
                other => other.map(|(f, _)| f),
            }
        };
        // tocando: o último quadro nítido até o decodificador alcançar; parado e longe: a miniatura do ponto
        let last = |s: &Self| s.frames.get(&key).map(|(t, _)| (t.clone(), s.frames_px.get(&key).cloned()));
        let mini = |s: &mut Self| s.strip_tex(ctx, m.id, &m.path, src_t).map(|t| (t, s.strip_px(m.id, &m.path, src_t)));
        let (tex, px) = match f {
            Some(f) => {
                self.shown_src = (key, src_t);
                (self.frame_tex(ctx, key, &f), Some(f))
            }
            // acabou de parar: o quadro que estava na tela, até o exato sair
            None if self.player.playing || (self.shown_src.0 == key && (self.shown_src.1 - src_t).abs() < 0.15) => last(self).or_else(|| mini(self))?,
            None => mini(self).or_else(|| last(self))?,
        };
        Some(Shot { tex, place, uv, blur, px })
    }

    /// Desenha o quadro com a transição e os efeitos de `t` (o mesmo `vfx` da exportação). `false` = faltam os pixels.
    fn draw_fx(&mut self, ctx: &egui::Context, painter: &egui::Painter, fr: Rect, shots: &[(&Shot, f32)], trans: Option<(TransKind, f32)>, fx: Vec<Effect>) -> bool {
        let (pw, ph) = (self.p.width as f32, self.p.height as f32);
        let frac = |r: Rect| [r.min.x / pw, r.min.y / ph, r.width() / pw, r.height() / ph];
        let mut layers = Vec::new();
        for (s, alpha) in shots {
            let Some(img) = s.px.clone() else { return false };
            layers.push(vfx::Placed { img, place: frac(s.place), uv: s.uv.map(|q| [q.x, q.y]), cover: s.blur.map(frac), alpha: *alpha });
        }
        // tocando, um quadro menor; parado, perto do tamanho da tela
        let max = if self.player.playing { 560_000.0 } else { 1_400_000.0 };
        let k = (fr.width() * ctx.pixels_per_point() / self.pv_zoom / pw).min((max / (pw * ph)).sqrt()).min(1.0);
        let size = (((pw * k) as u32).max(16), ((ph * k) as u32).max(16));
        let key = FxKey { layers, trans, fx, t: self.player.t, size, bg: self.p.background };
        if self.fx_shot.as_ref().is_none_or(|s| s.key != key) {
            let mut imgs = key.layers.iter().map(|l| vfx::compose(l, size.0, size.1, key.bg));
            let Some(a) = imgs.next() else { return false };
            let img = match (trans, imgs.next()) {
                (Some((kind, u)), Some(b)) => vfx::transition(kind, &a, &b, u),
                _ => a,
            };
            let img = vfx::apply(img, &key.fx, key.t);
            let ci = egui::ColorImage::from_rgba_unmultiplied([size.0 as usize, size.1 as usize], &img.rgba);
            let tex = match self.fx_shot.take() {
                Some(mut s) => {
                    s.tex.set(ci, egui::TextureOptions::LINEAR);
                    s.tex
                }
                None => ctx.load_texture("quadro_fx", ci, egui::TextureOptions::LINEAR),
            };
            self.fx_shot = Some(FxShot { key, tex });
        }
        let tex = self.fx_shot.as_ref().unwrap().tex.id();
        painter.image(tex, fr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        true
    }

    fn preview(&mut self, ui: &mut Ui, p: &Palette, r: Rect) {
        let ctx = ui.ctx().clone();
        let bar_h = 38.0;
        let area = Rect::from_min_max(r.min, pos2(r.max.x, r.max.y - bar_h));
        #[cfg(test)]
        {
            self.pv_area = area;
        }
        let (pw, ph) = (self.p.width as f32, self.p.height as f32);
        let k0 = ((area.width() - 8.0) / pw).min((area.height() - 8.0) / ph).max(0.01);
        let k = k0 * self.pv_zoom;
        // a vista não sai inteira da área
        let lim = ((vec2(pw * k, ph * k) - area.size()) / 2.0).max(egui::Vec2::ZERO);
        self.pv_pan = self.pv_pan.clamp(-lim, lim);
        let fr = Rect::from_center_size(area.center() + self.pv_pan, vec2(pw * k, ph * k));
        let to_screen = |q: Pos2| pos2(fr.min.x + q.x * k, fr.min.y + q.y * k);
        let painter = ui.painter_at(fr.intersect(area));
        let bg = self.p.background;
        painter.rect_filled(fr, 0, Color32::from_rgb(bg[0], bg[1], bg[2]));
        let t = self.player.t;
        let (cur, out) = self.p.at(t);
        let draw = |painter: &egui::Painter, s: &Shot, alpha: f32| {
            let on_screen = |r: Rect| Rect::from_min_max(to_screen(r.min), to_screen(r.max));
            // caber inteiro com fundo desfocado: o próprio quadro ampliado e escurecido atrás (a exportação desfoca)
            if let Some(cover) = s.blur {
                draw_quad(painter, s.tex.id(), on_screen(cover), s.uv, Color32::from_rgba_unmultiplied(120, 120, 120, (alpha * 255.0) as u8));
            }
            draw_quad(painter, s.tex.id(), on_screen(s.place), s.uv, Color32::from_white_alpha((alpha * 255.0) as u8));
        };
        let fx = vfx::active(&self.p.effects, t);
        // Recortar: o quadro inteiro do clipe na tela (para o arraste, mais abaixo)
        let mut crop_full: Option<Rect> = None;
        // faixa principal (e a transição)
        if let Some(h) = cur {
            let kind = self.p.main[h.index].transition.map(|t| t.kind).unwrap_or_default();
            let fade = |c: &Clip, local: f64| {
                let mut a = 1.0f32;
                if c.fade_in > 0.0 && local < c.fade_in {
                    a = (local / c.fade_in) as f32;
                }
                if c.fade_out > 0.0 && local > c.len() - c.fade_out {
                    a = a.min(((c.len() - local) / c.fade_out) as f32);
                }
                a.clamp(0.0, 1.0)
            };
            let shot = self.clip_frame(&ctx, h.index, h.local, fr.width());
            let a = fade(&self.p.main[h.index], h.local);
            match (out, shot) {
                (_, Some(shot)) if self.cropping && out.is_none() => {
                    // modo Recortar: o quadro inteiro, sem recorte, com o retângulo do recorte por cima
                    crop_full = self.crop_view(p, &painter, &shot, h.index, fr);
                }
                (Some((o, u)), shot) => {
                    let from = self.clip_frame(&ctx, o.index, o.local, fr.width());
                    let ao = fade(&self.p.main[o.index], o.local);
                    match (from, shot) {
                        (Some(x), Some(y)) => {
                            if !self.draw_fx(&ctx, &painter, fr, &[(&x, ao), (&y, a)], Some((kind, u as f32)), fx) {
                                draw(&painter, if u < 0.5 { &x } else { &y }, 1.0);
                            }
                        }
                        (x, y) => {
                            if let Some(s) = x.or(y) {
                                draw(&painter, &s, 1.0);
                            }
                        }
                    }
                }
                (None, Some(shot)) => {
                    if fx.is_empty() || !self.draw_fx(&ctx, &painter, fr, &[(&shot, a)], None, fx) {
                        draw(&painter, &shot, a);
                    }
                }
                _ => {}
            }
            // abre os próximos um pouco antes (pedaços curtos: vários de uma vez)
            if self.player.playing {
                let starts = self.p.starts();
                let mut open = 0;
                for i in h.index + 1..self.p.main.len() {
                    if starts[i] - t > 2.0 || open == 5 {
                        break;
                    }
                    if self.p.run_start(i) != i {
                        continue;
                    }
                    if let Some(m) = self.p.media(self.p.main[i].media).cloned().filter(|m| m.kind == MediaKind::Video) {
                        let (key, want, at) = self.clip_want(i, &m, fr.width());
                        self.player.preload(key, &want, at);
                        open += 1;
                    }
                }
            }
        }
        // camadas de cima (faixas de baixo primeiro)
        let mut items: Vec<Item> = self.p.items.iter().filter(|i| t >= i.start && t < i.end()).cloned().collect();
        items.sort_by_key(|i| i.lane);
        let mut boxes: Vec<(u64, Rect)> = Vec::new();
        for it in &items {
            let (o, dx, dy, s) = it.state_at(t, ph);
            let (tex, rect) = match &it.visual {
                Visual::Text(_) => {
                    let Some((tex, x, y, w, h)) = self.text_tex(&ctx, it) else { continue };
                    (tex, Rect::from_min_size(pos2(x, y), vec2(w, h)))
                }
                Visual::Image { media } => {
                    let Some(m) = self.p.media(*media).cloned() else { continue };
                    let Some(tex) = self.image_tex(&ctx, &m) else { continue };
                    (tex, Rect::from_center_size(pos2(it.cx, it.cy), vec2(it.w, it.h)))
                }
                Visual::Video { media, src_in, .. } => {
                    let Some(m) = self.p.media(*media).cloned() else { continue };
                    let local = t - it.start;
                    let want = self.want_for(vmedia::playable(&m.path), &m, *src_in, 1.0, Color::default(), it.w * k, 1.0);
                    let f = if self.player.playing { self.player.playing_frame(it.id, &want, local) } else { self.player.still(&ctx, it.id, &want, src_in + local) };
                    let tex = match f {
                        Some(f) => self.frame_tex(&ctx, it.id, &f),
                        None => match self.frames.get(&it.id) {
                            Some((t, _)) => t.clone(),
                            None => continue,
                        },
                    };
                    (tex, Rect::from_center_size(pos2(it.cx, it.cy), vec2(it.w, it.h)))
                }
            };
            let rect = Rect::from_center_size(rect.center() + vec2(dx, dy), rect.size() * s);
            let sr = Rect::from_min_max(to_screen(rect.min), to_screen(rect.max));
            painter.image(tex.id(), sr, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::from_white_alpha((o.clamp(0.0, 1.0) * 255.0) as u8));
            // a caixa de escolher é a do texto (largura e linhas), não a imagem com a margem do contorno e da sombra
            let hit = match &it.visual {
                Visual::Text(l) => {
                    let mut l = (**l).clone();
                    l.w = it.w;
                    let tb = Rect::from_center_size(pos2(it.cx + dx, it.cy + dy), vec2(it.w, l.height()) * s);
                    Rect::from_min_max(to_screen(tb.min), to_screen(tb.max))
                }
                _ => sr,
            };
            boxes.push((it.id, hit));
        }
        // seleção e manipulação direta
        let resp = ui.interact(area, ui.id().with("previa_video"), Sense::click_and_drag());
        // zoom da vista: roda, em volta do ponteiro; botão do meio ou espaço+arrastar
        // movem a vista; dois cliques num lugar vazio voltam a caber
        // dois dedos: a pinça vale para onde o gesto começou (a prévia ou a linha do tempo, nunca as duas)
        let mt = ui.input(|i| i.multi_touch());
        let mine = mt.is_none_or(|m| area.contains(m.start_pos));
        if mine && let Some(m) = mt.filter(|_| self.pv_zoom > 1.0) {
            // com zoom, dois dedos também arrastam a vista
            self.pv_pan += m.translation_delta;
        }
        if resp.hovered() && mine {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let mut f = pinch;
            if scroll.abs() > 0.1 {
                f *= (scroll * 0.0025).exp();
            }
            if (f - 1.0).abs() > 1e-4 {
                let z = (self.pv_zoom * f).clamp(1.0, 8.0);
                if let Some(hp) = resp.hover_pos() {
                    let rel = hp - area.center();
                    self.pv_pan = rel - (rel - self.pv_pan) * (z / self.pv_zoom);
                }
                self.pv_zoom = z;
                if z == 1.0 {
                    self.pv_pan = egui::Vec2::ZERO;
                }
            }
        }
        let viewing = resp.dragged_by(egui::PointerButton::Middle) || matches!(self.drag, Some(Drag::View));
        if viewing {
            self.pv_pan += resp.drag_delta();
        }
        let sel_item = if let Sel::Item(id) = self.sel { boxes.iter().find(|b| b.0 == id).copied() } else { None };
        if let Some((_, sr)) = sel_item {
            ui.painter().rect_stroke(sr, 0, Stroke::new(1.5f32, p.accent), StrokeKind::Outside);
            let corner = Rect::from_center_size(sr.max, vec2(12.0, 12.0));
            ui.painter().rect_filled(corner, 2, p.accent);
        }
        // o clipe escolhido, na agulha: moldura para mover e mudar o tamanho (os cantos que saem da vista ficam na borda)
        let frame = match (self.sel, cur) {
            (Sel::Clip(id), Some(h)) if !self.cropping && !self.player.playing && self.p.main[h.index].id == id => {
                let c = &self.p.main[h.index];
                self.p.media(c.media).map(|m| {
                    let pl = self.placement(m, c, view_at(&c.keys, h.local));
                    (h, Rect::from_min_max(to_screen(pl.min), to_screen(pl.max)))
                })
            }
            _ => None,
        };
        let corners = frame.map(|(_, fs)| {
            let v = fs.intersect(area.shrink(7.0));
            if v.is_positive() { [v.left_top(), v.right_top(), v.right_bottom(), v.left_bottom()] } else { [area.center(); 4] }
        });
        if let (Some((_, fs)), Some(cs)) = (frame, corners) {
            let pt = ui.painter_at(area);
            pt.rect_stroke(fs, 0, Stroke::new(1.5f32, p.accent), StrokeKind::Inside);
            for c in cs {
                pt.circle(c, 5.5, Color32::WHITE, Stroke::new(1.5f32, p.accent));
            }
        }
        // um efeito que aponta para algum lugar, escolhido e na agulha: a prévia é dele
        let aiming = !self.cropping && self.aim_ui(ui, p, &resp, fr, area);
        let busy = self.cropping || aiming;
        let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
        let corner_at = |q: Pos2| corners.and_then(|cs| cs.iter().position(|c| (*c - q).length() < 13.0));
        if let Some(q) = resp.hover_pos().filter(|_| !busy && self.drag.is_none()) {
            match corner_at(q) {
                Some(0 | 2) => ctx.set_cursor_icon(CursorIcon::ResizeNwSe),
                Some(_) => ctx.set_cursor_icon(CursorIcon::ResizeNeSw),
                None if boxes.iter().any(|(_, b)| b.contains(q)) || frame.is_some_and(|(_, fs)| fs.contains(q)) => ctx.set_cursor_icon(CursorIcon::Move),
                None => {}
            }
        }
        if let (Some(full), Some(h)) = (crop_full, cur) {
            self.crop_drag(ui, &resp, full, h.index);
        }
        if resp.double_clicked() && !busy {
            let q = resp.interact_pointer_pos().unwrap_or_default();
            match boxes.iter().rev().find(|(_, b)| b.contains(q)) {
                // dois cliques num texto: editar o texto
                Some((id, _)) => {
                    self.sel = Sel::Item(*id);
                    self.focus_text = true;
                }
                None => {
                    self.pv_zoom = 1.0;
                    self.pv_pan = egui::Vec2::ZERO;
                }
            }
        }
        if resp.drag_started() && !viewing && !busy && !resp.dragged_by(egui::PointerButton::Middle) {
            // o ponto onde o clique começou (o arraste só é reconhecido depois de o mouse andar alguns pixels)
            let q = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()).unwrap_or_default();
            let hit_corner = sel_item.filter(|(_, sr)| Rect::from_center_size(sr.max, vec2(18.0, 18.0)).contains(q));
            let hit = boxes.iter().rev().find(|(_, b)| b.contains(q) && corner_at(q).is_none()).map(|b| b.0);
            if let Some((id, _)) = hit_corner {
                let it = self.p.items.iter().find(|i| i.id == id).unwrap().clone();
                let size = match &it.visual {
                    Visual::Text(l) => match &l.content {
                        crate::photo::Content::Text { size, .. } => *size,
                        _ => 0.0,
                    },
                    _ => 0.0,
                };
                self.snap();
                self.drag = Some(Drag::Resize { id, start: q, w: it.w, h: it.h, size });
            } else if let Some(id) = hit {
                let (cx, cy) = self.p.items.iter().find(|i| i.id == id).map(|i| (i.cx, i.cy)).unwrap();
                self.snap();
                self.sel = Sel::Item(id);
                self.drag = Some(Drag::Move { id, start: q, cx, cy });
            } else if let Some((h, fs)) = frame.filter(|(_, fs)| corner_at(q).is_some() || fs.contains(q)) {
                // o quadro do clipe escolhido: um canto muda o tamanho, o resto move
                self.snap();
                let size = self.p.media(self.p.main[h.index].media).map(|m| (m.w, m.h)).unwrap_or((1, 1));
                let c = &mut self.p.main[h.index];
                c.set_free((pw, ph), size);
                let v = view_at(&c.keys, h.local);
                self.drag = Some(if corner_at(q).is_some() { Drag::Scale { clip: c.id, start: q, center: fs.center(), v } } else { Drag::Pan { clip: c.id, start: q, v } });
            } else if self.pv_zoom > 1.0 {
                // com zoom na vista: arrastar um lugar vazio move a vista
                self.drag = Some(Drag::View);
            }
        }
        if resp.clicked() && !busy {
            let q = resp.interact_pointer_pos().unwrap_or_default();
            if let Some((id, _)) = boxes.iter().rev().find(|(_, b)| b.contains(q)) {
                self.sel = Sel::Item(*id);
            } else if let Some(h) = cur {
                self.sel = Sel::Clip(self.p.main[h.index].id);
            }
        }
        if resp.dragged() && !viewing {
            if let Some(q) = pointer {
                match self.drag {
                    Some(Drag::Move { id, start, cx, cy }) => {
                        let d = (q - start) / k;
                        let (mut nx, mut ny) = (cx + d.x, cy + d.y);
                        // gruda no meio e nas margens de 5%
                        for (v, targets) in [(&mut nx, [pw / 2.0]), (&mut ny, [ph / 2.0])] {
                            for tg in targets {
                                if (*v - tg).abs() * k < 6.0 {
                                    *v = tg;
                                }
                            }
                        }
                        if let Some(it) = self.p.items.iter_mut().find(|i| i.id == id) {
                            it.cx = nx;
                            it.cy = ny;
                        }
                    }
                    Some(Drag::Resize { id, start, w, h, size }) => {
                        let d = (q - start) / k;
                        let f = ((w + d.x * 2.0) / w.max(1.0)).max(0.05);
                        if let Some(it) = self.p.items.iter_mut().find(|i| i.id == id) {
                            it.w = (w * f).max(20.0);
                            it.h = (h * f).max(10.0);
                            if let Visual::Text(l) = &mut it.visual {
                                if let crate::photo::Content::Text { size: s, .. } = &mut l.content {
                                    *s = (size * f).clamp(6.0, 2000.0);
                                }
                            }
                        }
                    }
                    Some(Drag::Pan { clip, start, v }) => {
                        if let Some(h) = cur.filter(|h| self.p.main[h.index].id == clip) {
                            let c = &self.p.main[h.index];
                            if let Some(m) = self.p.media(c.media) {
                                let pl = self.placement(m, c, v).translate((q - start) / k);
                                // o meio e as bordas do quadro grudam no meio e nas bordas da tela
                                let stick = |a: f32, len: f32, total: f32| {
                                    [(a + len / 2.0, total / 2.0), (a, 0.0), (a + len, total)].into_iter().map(|(x, to)| to - x).filter(|d| d.abs() * k < 7.0).min_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap_or(0.0)
                                };
                                let (x, y) = (pl.min.x + stick(pl.min.x, pl.width(), pw), pl.min.y + stick(pl.min.y, pl.height(), ph));
                                let nv = View { zoom: v.zoom, x: (pw / 2.0 - x) / pl.width(), y: (ph / 2.0 - y) / pl.height() };
                                self.p.main[h.index].set_view(h.local, nv);
                            }
                        }
                    }
                    Some(Drag::Scale { clip, start, center, v }) => {
                        if let Some(h) = cur.filter(|h| self.p.main[h.index].id == clip) {
                            let f = (q - center).length() / (start - center).length().max(8.0);
                            let mut z = (v.zoom * f).clamp(0.1, 6.0);
                            if (z - 1.0).abs() < 0.025 {
                                z = 1.0;
                            }
                            // em volta do meio do quadro, que não sai do lugar
                            let r = v.zoom / z;
                            let nv = View { zoom: z, x: 0.5 + (v.x - 0.5) * r, y: 0.5 + (v.y - 0.5) * r };
                            self.p.main[h.index].set_view(h.local, nv);
                        }
                    }
                    _ => {}
                }
            }
        }
        if resp.drag_stopped() {
            self.drag = None;
        }
        // largar um efeito na prévia: entra na agulha; mídia: vira camada
        if egui::DragAndDrop::has_payload_of_type::<FxKind>(&ctx) {
            if let Some(kind) = resp.dnd_release_payload::<FxKind>() {
                self.add_fx(*kind, t);
            }
        } else if let Some(mid) = resp.dnd_release_payload::<u64>() {
            self.snap();
            let kind = self.p.media(*mid).map(|m| m.kind);
            match kind {
                Some(MediaKind::Audio) => self.add_audio(*mid, t),
                Some(_) => self.add_visual(*mid, t),
                None => {}
            }
        }
        if self.cropping {
            self.crop_bar(ui, p, area);
        }
        if self.p.main.is_empty() && self.p.items.is_empty() {
            let hint = if widgets::touch() { "Toque em Mídia para trazer vídeos, fotos e músicas" } else { "Solte vídeos, fotos e músicas aqui" };
            // quebra a linha numa prévia estreita (celular)
            let mut job = egui::text::LayoutJob::simple(tr(hint), FontId::proportional(16.0), Color32::from_gray(200), (fr.width() - 32.0).max(80.0));
            job.halign = Align::Center;
            let galley = ui.fonts(|f| f.layout_job(job));
            painter.galley(pos2(fr.center().x, fr.center().y - galley.size().y / 2.0), galley, Color32::from_gray(200));
        }
        // barra de transporte
        let bar = Rect::from_min_max(pos2(r.min.x, r.max.y - bar_h + 4.0), r.max);
        widgets::ws_at(ui, bar, |ui| {
            ui.horizontal(|ui| {
                let playing = self.player.playing;
                // celular: sem o "voltar ao começo" e sem o zoom da vista (a pinça faz)
                let tiny = bar.width() < 440.0;
                if !tiny && ib(ui, '\u{E892}', "Voltar ao começo (Home)", true) {
                    self.player.seek(0.0);
                }
                if ib(ui, '\u{E76B}', "Quadro anterior (←)", true) {
                    self.player.seek(t - 1.0 / self.p.fps as f64);
                }
                let g = if playing { '\u{E769}' } else { '\u{E768}' };
                let play = egui::Button::image(crate::ico::img_c(g, 18.0, p.on_accent)).fill(p.action);
                let play = if widgets::touch() { play.corner_radius(16).min_size(vec2(40.0, 32.0)) } else { play.min_size(vec2(40.0, 30.0)) };
                if ui.add(play).on_hover_text(tr("Tocar / pausar (espaço)")).clicked() {
                    self.toggle_play();
                }
                if ib(ui, '\u{E76C}', "Próximo quadro (→)", true) {
                    self.player.seek(t + 1.0 / self.p.fps as f64);
                }
                // estreita: só o tempo da agulha, e o Recortar sem o nome
                let narrow = bar.width() < 560.0;
                let time = if narrow { fmt(t) } else { format!("{} / {}", fmt(t), fmt(self.p.duration())) };
                ui.label(RichText::new(time).monospace().size(13.0).color(p.text));
                ui.with_layout(widgets::back(Align::Center), |ui| {
                    let cb = ui.add_enabled_ui(cur.is_some(), |ui| crate::ico::labeled(ui, "recortar", if narrow { "" } else { "Recortar" }, self.cropping)).inner;
                    if cb.on_hover_text(tr("Tirar as bordas do quadro do clipe na agulha")).clicked() {
                        self.toggle_crop();
                    }
                    // zoom da vista (não muda o vídeo)
                    let z = if self.pv_zoom <= 1.0 { tr("Caber") } else { format!("{:.0}%", self.pv_zoom * 100.0) };
                    if !tiny {
                        egui::ComboBox::from_id_salt("zoom_vista").wrap_mode(egui::TextWrapMode::Truncate).width(72.0f32.min(ui.available_width() - 4.0)).selected_text(z).show_ui(ui, |ui| {
                            for (v, t) in [(1.0f32, tr("Caber")), (1.5, "150%".into()), (2.0, "200%".into()), (3.0, "300%".into()), (5.0, "500%".into())] {
                                if ui.selectable_label((self.pv_zoom - v).abs() < 0.005, t).clicked() {
                                    self.pv_pan *= v / self.pv_zoom;
                                    self.pv_zoom = v;
                                    if v == 1.0 {
                                        self.pv_pan = egui::Vec2::ZERO;
                                    }
                                }
                            }
                        })
                        .response
                        .on_hover_text(tr("Zoom da prévia (roda do mouse); não muda o vídeo"));
                    }
                    if ib(ui, '\u{E722}', "Abrir este quadro no editor de imagens", !self.p.main.is_empty()) {
                        self.frame_to_photo();
                    }
                    let (a, b) = self.mark;
                    if a.is_some() || b.is_some() {
                        let s = format!("[{} → {}]", a.map(fmt).unwrap_or("…".into()), b.map(fmt).unwrap_or("…".into()));
                        ui.label(RichText::new(s).size(12.5).color(p.muted));
                    }
                });
            });
        });
    }

    /// A área, o ponto ou a seta do efeito escolhido, com as alças e o mouse. `true` = a prévia está com o efeito.
    fn aim_ui(&mut self, ui: &mut Ui, p: &Palette, resp: &egui::Response, fr: Rect, area: Rect) -> bool {
        let Sel::Fx(id) = self.sel else { return false };
        let t = self.player.t;
        let Some(i) = self.p.effects.iter().position(|e| e.id == id && t >= e.start - 1e-6 && t < e.end()) else { return false };
        let e = self.p.effects[i].clone();
        let aim = e.kind.aim();
        if aim == Aim::Nada || self.player.playing {
            return false;
        }
        let scr = |x: f32, y: f32| pos2(fr.min.x + x * fr.width(), fr.min.y + y * fr.height());
        let frac = |q: Pos2| pos2((q.x - fr.min.x) / fr.width(), (q.y - fr.min.y) / fr.height());
        // a lupa é redonda: a largura acompanha a altura
        let ew = if e.kind == FxKind::Lupa { e.h * self.p.height as f32 / self.p.width as f32 } else { e.w };
        let tip = scr(e.x, e.y);
        let tail = scr(e.x + e.w, e.y + e.h);
        let bx = Rect::from_center_size(tip, vec2(ew.abs() * fr.width(), e.h.abs() * fr.height()));
        let cs = [bx.left_top(), bx.right_top(), bx.right_bottom(), bx.left_bottom()];
        let near = |a: Pos2, q: Pos2| (a - q).length() < 13.0;
        let hit = |q: Pos2| match aim {
            Aim::Ponto => AIM_POINT,
            Aim::Seta if near(tip, q) => AIM_TIP,
            Aim::Seta if near(tail, q) => AIM_TAIL,
            Aim::Seta => {
                let d = tail - tip;
                let k = ((q - tip).dot(d) / d.length_sq().max(1.0)).clamp(0.0, 1.0);
                if (tip + d * k - q).length() < 12.0 { AIM_MOVE } else { AIM_NEW }
            }
            _ => cs.iter().position(|c| near(*c, q)).map(|c| c as u8).unwrap_or(if bx.contains(q) { AIM_MOVE } else { AIM_NEW }),
        };
        // alças
        let pt = ui.painter_at(area);
        let dot = |q: Pos2| {
            pt.circle(q, 5.5, Color32::WHITE, Stroke::new(1.5f32, p.accent));
        };
        match aim {
            Aim::Ponto => {
                for (r, w, c) in [(13.0, 3.5f32, Color32::from_black_alpha(120)), (13.0, 1.8, Color32::WHITE)] {
                    pt.circle_stroke(tip, r, Stroke::new(w, c));
                }
                pt.circle(tip, 3.5, p.accent, Stroke::new(1.0f32, Color32::WHITE));
            }
            Aim::Seta => {
                dot(tip);
                dot(tail);
            }
            _ => {
                let pts = [cs[0], cs[1], cs[2], cs[3], cs[0]];
                pt.add(egui::Shape::line(pts.to_vec(), Stroke::new(1.5f32, Color32::from_black_alpha(130))));
                pt.extend(egui::Shape::dashed_line(&pts, Stroke::new(1.5f32, Color32::WHITE), 6.0, 5.0));
                cs.iter().for_each(|c| dot(*c));
            }
        }
        if let Some(q) = resp.hover_pos().filter(|_| self.drag.is_none()) {
            ui.ctx().set_cursor_icon(match hit(q) {
                0 | 2 => CursorIcon::ResizeNwSe,
                1 | 3 => CursorIcon::ResizeNeSw,
                AIM_MOVE => CursorIcon::Move,
                AIM_TIP | AIM_TAIL => CursorIcon::PointingHand,
                _ => CursorIcon::Crosshair,
            });
        }
        let primary = resp.dragged_by(egui::PointerButton::Primary);
        if resp.drag_started() && primary {
            let q = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()).unwrap_or_default();
            self.snap();
            self.drag = Some(Drag::Aim { id, mode: hit(q), start: frac(q), from: [e.x, e.y, e.w, e.h], zoom: e.zoom_at(t) });
        }
        // num clique, o efeito vem para cá
        if resp.clicked() {
            if let Some(q) = resp.interact_pointer_pos().map(frac) {
                self.snap();
                let z = e.zoom_at(t);
                let f = &mut self.p.effects[i];
                (f.x, f.y) = match aim {
                    Aim::Ponto => (e.x + (q.x - e.x) / z, e.y + (q.y - e.y) / z),
                    _ => (q.x, q.y),
                };
                (f.x, f.y) = (f.x.clamp(0.0, 1.0), f.y.clamp(0.0, 1.0));
            }
        }
        if let (true, Some(Drag::Aim { id: di, mode, start, from, zoom }), Some(q)) = (primary, self.drag, resp.interact_pointer_pos().map(frac)) {
            if di == id {
                let d = q - start;
                let [x, y, w, h] = from;
                let f = &mut self.p.effects[i];
                match mode {
                    AIM_POINT => (f.x, f.y) = ((x + (q.x - x) / zoom).clamp(0.0, 1.0), (y + (q.y - y) / zoom).clamp(0.0, 1.0)),
                    AIM_MOVE => (f.x, f.y) = ((x + d.x).clamp(0.0, 1.0), (y + d.y).clamp(0.0, 1.0)),
                    // a ponta anda e a cauda fica
                    AIM_TIP => (f.x, f.y, f.w, f.h) = (q.x, q.y, x + w - q.x, y + h - q.y),
                    AIM_TAIL => (f.w, f.h) = (q.x - x, q.y - y),
                    AIM_NEW if aim == Aim::Seta => (f.x, f.y, f.w, f.h) = (q.x, q.y, start.x - q.x, start.y - q.y),
                    _ => {
                        // um canto (o oposto fica parado) ou uma área nova
                        let fixed = match mode {
                            AIM_NEW => start,
                            c => {
                                let sx = if matches!(c, 0 | 3) { 0.5 } else { -0.5 };
                                let sy = if c < 2 { 0.5 } else { -0.5 };
                                pos2(x + sx * ew_of(&e, w, h, self.p.width, self.p.height), y + sy * h)
                            }
                        };
                        let (mut nw, mut nh) = ((q.x - fixed.x).abs(), (q.y - fixed.y).abs());
                        if e.kind == FxKind::Lupa {
                            let k = self.p.width as f32 / self.p.height as f32;
                            nh = nh.max(nw * k);
                            nw = nh / k;
                        }
                        (nw, nh) = (nw.max(0.02), nh.max(0.02));
                        f.x = fixed.x + nw / 2.0 * (q.x - fixed.x).signum();
                        f.y = fixed.y + nh / 2.0 * (q.y - fixed.y).signum();
                        f.h = nh;
                        if e.kind != FxKind::Lupa {
                            f.w = nw;
                        }
                    }
                }
            }
        }
        true
    }

    /// Entra no Recortar (com o clipe da agulha escolhido) ou sai dele.
    fn toggle_crop(&mut self) {
        if self.cropping {
            self.cropping = false;
            return;
        }
        if let Some(h) = self.p.at(self.player.t).0 {
            self.player.pause();
            self.sel = Sel::Clip(self.p.main[h.index].id);
            self.clip_tab = ClipTab::Video;
            self.cropping = true;
            self.crop_ratio = None;
        }
    }

    /// Modo Recortar: o quadro inteiro (sem recorte nem giro) cabendo na prévia, o fora do recorte escurecido e alças nas
    /// bordas e nos cantos. Devolve onde o quadro inteiro ficou na tela.
    fn crop_view(&self, p: &Palette, painter: &egui::Painter, shot: &Shot, idx: usize, fr: Rect) -> Option<Rect> {
        let c = &self.p.main[idx];
        let m = self.p.media(c.media)?;
        let (sw, sh) = (m.w.max(1) as f32, m.h.max(1) as f32);
        let kk = (fr.width() / sw).min(fr.height() / sh);
        let full = Rect::from_center_size(fr.center(), vec2(sw * kk, sh * kk));
        painter.image(shot.tex.id(), full, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        let cr = crop_rect(full, c.crop);
        let shade = Color32::from_black_alpha(160);
        painter.rect_filled(Rect::from_min_max(full.min, pos2(full.max.x, cr.min.y)), 0, shade);
        painter.rect_filled(Rect::from_min_max(pos2(full.min.x, cr.max.y), full.max), 0, shade);
        painter.rect_filled(Rect::from_min_max(pos2(full.min.x, cr.min.y), pos2(cr.min.x, cr.max.y)), 0, shade);
        painter.rect_filled(Rect::from_min_max(pos2(cr.max.x, cr.min.y), pos2(full.max.x, cr.max.y)), 0, shade);
        // terços
        for i in 1..3 {
            let fx = cr.min.x + cr.width() * i as f32 / 3.0;
            let fy = cr.min.y + cr.height() * i as f32 / 3.0;
            painter.line_segment([pos2(fx, cr.min.y), pos2(fx, cr.max.y)], Stroke::new(1.0f32, Color32::from_white_alpha(70)));
            painter.line_segment([pos2(cr.min.x, fy), pos2(cr.max.x, fy)], Stroke::new(1.0f32, Color32::from_white_alpha(70)));
        }
        painter.rect_stroke(cr, 0, Stroke::new(1.5f32, Color32::WHITE), StrokeKind::Inside);
        // cantos em L e um traço no meio de cada lado
        let (l, w) = (22.0f32.min(cr.width() / 3.0).min(cr.height() / 3.0), Stroke::new(4.0f32, p.accent));
        for (x, y, dx, dy) in [(cr.min.x, cr.min.y, 1.0, 1.0), (cr.max.x, cr.min.y, -1.0, 1.0), (cr.min.x, cr.max.y, 1.0, -1.0), (cr.max.x, cr.max.y, -1.0, -1.0)] {
            let q = pos2(x + 2.0 * dx, y + 2.0 * dy);
            painter.line_segment([q - vec2(2.0 * dx, 0.0), q + vec2(l * dx, 0.0)], w);
            painter.line_segment([q - vec2(0.0, 2.0 * dy), q + vec2(0.0, l * dy)], w);
        }
        for (a, d) in [(cr.center_top() + vec2(0.0, 2.0), vec2(l / 2.0, 0.0)), (cr.center_bottom() - vec2(0.0, 2.0), vec2(l / 2.0, 0.0)), (cr.left_center() + vec2(2.0, 0.0), vec2(0.0, l / 2.0)), (cr.right_center() - vec2(2.0, 0.0), vec2(0.0, l / 2.0))] {
            painter.line_segment([a - d, a + d], w);
        }
        Some(full)
    }

    /// O arraste do Recortar: qualquer ponto da borda ou um canto, o meio (move) ou um retângulo novo.
    fn crop_drag(&mut self, ui: &Ui, resp: &egui::Response, full: Rect, idx: usize) {
        let c = &self.p.main[idx];
        let (id, crop, turned) = (c.id, c.crop, c.rotate % 180 == 90);
        let cr = crop_rect(full, crop);
        let norm = |q: Pos2| pos2((q.x - full.min.x) / full.width(), (q.y - full.min.y) / full.height());
        // a proporção escolhida é a do resultado: no clipe deitado pelo giro, é a inversa no quadro de origem
        let ratio = self.crop_ratio.map(|r| (if turned { 1.0 / r } else { r }) * full.height() / full.width());
        if resp.drag_started_by(egui::PointerButton::Primary) {
            let q = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()).unwrap_or_default();
            self.snap();
            self.drag = Some(Drag::Crop { clip: id, mode: crop_hit(cr, full, q), start: norm(q), crop });
        }
        if let (true, Some(Drag::Crop { clip, mode, start, crop }), Some(q)) = (resp.dragged(), self.drag, resp.interact_pointer_pos()) {
            let n = drag_crop(crop, mode, start, norm(q), ratio);
            if let Some(cc) = self.p.main.iter_mut().find(|x| x.id == clip) {
                cc.crop = n;
            }
        }
        if let Some(q) = resp.hover_pos() {
            let mode = if let Some(Drag::Crop { mode, .. }) = self.drag { mode } else { crop_hit(cr, full, q) };
            ui.ctx().set_cursor_icon(match mode {
                CROP_L | CROP_R => CursorIcon::ResizeHorizontal,
                CROP_T | CROP_B => CursorIcon::ResizeVertical,
                CROP_MOVE => CursorIcon::Move,
                CROP_NEW => CursorIcon::Crosshair,
                m if m == CROP_L | CROP_T || m == CROP_R | CROP_B => CursorIcon::ResizeNwSe,
                _ => CursorIcon::ResizeNeSw,
            });
        }
    }

    /// Barra do Recortar, embaixo da imagem: proporção, desfazer e concluir.
    fn crop_bar(&mut self, ui: &mut Ui, p: &Palette, area: Rect) {
        let Some(h) = self.p.at(self.player.t).0 else { return };
        let w = 470.0f32.min(area.width() - 12.0);
        let r = Rect::from_min_size(pos2(area.center().x - w / 2.0, area.max.y - 48.0), vec2(w, 42.0));
        ui.interact(r, ui.id().with("barra_recorte"), Sense::click_and_drag());
        panel(ui, p, r);
        widgets::ws_at(ui, r.shrink2(vec2(8.0, 7.0)), |ui| {
            ui.horizontal_centered(|ui| {
                let before = self.crop_ratio;
                widgets::segmented(ui, p, &mut self.crop_ratio, &[(None, "Livre"), (Some(16.0 / 9.0), "16:9"), (Some(9.0 / 16.0), "9:16"), (Some(1.0), "1:1")]);
                if let (true, Some(r)) = (self.crop_ratio != before, self.crop_ratio) {
                    let c = &self.p.main[h.index];
                    if let Some((mw, mh)) = self.p.media(c.media).map(|m| (m.w.max(1) as f32, m.h.max(1) as f32)) {
                        let rn = (if c.rotate % 180 == 90 { 1.0 / r } else { r }) * mh / mw;
                        let n = ratio_crop(c.crop, rn);
                        self.snap();
                        self.p.main[h.index].crop = n;
                    }
                }
                ui.with_layout(widgets::back(Align::Center), |ui| {
                    if widgets::primary(ui, p, "Concluir", true) {
                        self.cropping = false;
                    }
                    if widgets::secondary(ui, p, "Redefinir", self.p.main[h.index].crop != [0.0; 4]) {
                        self.snap();
                        self.p.main[h.index].crop = [0.0; 4];
                        self.crop_ratio = None;
                    }
                });
            });
        });
    }

    /// O texto pronto para a prévia: (textura, x, y, largura, altura) na tela do projeto. Mover não redesenha (a posição
    /// não faz parte da chave); mudar o texto, o tamanho ou a largura redesenha numa thread, e até lá a imagem
    /// anterior aparece na escala nova (nada trava enquanto arrasta ou digita).
    fn text_tex(&mut self, ctx: &egui::Context, it: &Item) -> Option<(TextureHandle, f32, f32, f32, f32)> {
        let key = serde_json::to_string(&(&it.visual, it.w)).ok()?;
        let size = match &it.visual {
            Visual::Text(l) => text_size(l),
            _ => return None,
        };
        // resultado da thread
        let done = {
            let mut jobs = self.text_jobs.lock().unwrap();
            match jobs.get(&it.id) {
                Some((_, _, _, Some(_))) => jobs.remove(&it.id),
                _ => None,
            }
        };
        if let Some((k, cx, cy, Some((img, x, y)))) = done {
            let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
            let tex = ctx.load_texture(format!("texto_{}", it.id), ci, egui::TextureOptions::LINEAR);
            let job_size = serde_json::from_str::<(Visual, f32)>(&k).ok().and_then(|(v, _)| if let Visual::Text(l) = v { Some(text_size(&l)) } else { None }).unwrap_or(size);
            self.texts.insert(it.id, (k, tex, x - cx, y - cy, job_size));
        }
        let have = self.texts.get(&it.id).cloned();
        let fresh = have.as_ref().is_some_and(|h| h.0 == key);
        if !fresh {
            let busy = self.text_jobs.lock().unwrap().contains_key(&it.id);
            if have.is_none() {
                // a primeira vez desenha na hora (sem buraco na tela)
                let (img, x, y) = crate::vexport::render_text(&self.p, it)?;
                let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                let tex = ctx.load_texture(format!("texto_{}", it.id), ci, egui::TextureOptions::LINEAR);
                self.texts.insert(it.id, (key, tex, x - it.cx, y - it.cy, size));
            } else if !busy {
                let (p, item, jobs, ctx2) = (Project::new(self.p.width, self.p.height, self.p.fps), it.clone(), self.text_jobs.clone(), ctx.clone());
                jobs.lock().unwrap().insert(it.id, (key.clone(), it.cx, it.cy, None));
                std::thread::spawn(move || {
                    let r = crate::vexport::render_text(&p, &item);
                    let mut j = jobs.lock().unwrap();
                    match r {
                        Some(r) => {
                            if let Some(e) = j.get_mut(&item.id) {
                                e.3 = Some(r);
                            }
                        }
                        None => {
                            j.remove(&item.id);
                        }
                    }
                    ctx2.request_repaint();
                });
            }
        }
        let (_, tex, dx, dy, rsize) = self.texts.get(&it.id)?.clone();
        let k = if fresh { 1.0 } else { size / rsize.max(1.0) };
        let s = tex.size_vec2() * k;
        Some((tex, it.cx + dx * k, it.cy + dy * k, s.x, s.y))
    }

    fn frame_to_photo(&mut self) {
        let t = self.player.t;
        let Some(h) = self.p.at(t).0 else { return };
        let c = &self.p.main[h.index];
        let Some(m) = self.p.media(c.media) else { return };
        if m.kind == MediaKind::Image {
            self.to_photo = Some(m.path.clone());
            return;
        }
        match crate::video::frame_at(&m.path, c.src_at(h.local), None) {
            Ok(img) => {
                let dir = dirs_pictures().join("Conver").join("Quadros");
                let _ = std::fs::create_dir_all(&dir);
                let f = crate::tools::unique_path(dir.join(format!("{}_{}.png", m.path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), fmt(c.src_at(h.local)).replace([':', '.'], "-"))));
                if img.save(&f).is_ok() {
                    self.to_photo = Some(f);
                }
            }
            Err(e) => self.say(false, format!("✖ {e}")),
        }
    }

    fn toggle_play(&mut self) {
        if self.player.playing {
            self.player.pause();
        } else {
            self.player.play(&self.p);
        }
    }

    // ------------------------------------------------------------- ajustes

    fn inspector(&mut self, ui: &mut Ui, p: &Palette) {
        let list = self.picked();
        if list.len() > 1 {
            return self.group_inspector(ui, p, &list);
        }
        self.one_inspector(ui, p);
    }

    /// Vários escolhidos: o que o painel do principal mudar vale também para os outros do mesmo tipo.
    fn group_inspector(&mut self, ui: &mut Ui, p: &Palette, list: &[Sel]) {
        let same = list.iter().all(|s| std::mem::discriminant(s) == std::mem::discriminant(&self.sel));
        // efeitos diferentes têm ajustes diferentes
        let kind = |x: &Sel| self.p.effects.iter().find(|e| Sel::Fx(e.id) == *x).map(|e| e.kind);
        let same = same && list.iter().all(|x| kind(x) == kind(&self.sel));
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr(&format!("{} escolhidos", list.len()))).family(bold()).size(15.0).color(p.text));
            ui.with_layout(widgets::back(Align::Center), |ui| {
                if crate::ico::button(ui, "apagar", "Apagar (Delete)", true) {
                    self.delete_sel();
                }
                if crate::ico::button(ui, "copiar", "Duplicar (Ctrl+D)", true) {
                    self.duplicate_sel();
                }
            });
        });
        if self.picked() != list {
            return;
        }
        if !same {
            widgets::hint(ui, p, "Mova, duplique ou apague todos juntos. Para mudar os ajustes, escolha só os do mesmo tipo.");
            self.group_volume(ui, p, list);
            return;
        }
        widgets::hint(ui, p, "O que mudar aqui vale para todos.");
        ui.add_space(6.0);
        let ids: Vec<u64> = list.iter().map(|s| if let Sel::Clip(id) | Sel::Item(id) | Sel::Audio(id) | Sel::Fx(id) = s { *id } else { 0 }).collect();
        macro_rules! follow {
            ($list:ident, $id:expr, [$($f:ident),*]) => {{
                let before = self.p.$list.iter().find(|x| x.id == $id).cloned();
                let count = self.p.$list.len();
                self.one_inspector(ui, p);
                let after = self.p.$list.iter().find(|x| x.id == $id).cloned();
                if let (Some(a), Some(b), true) = (before, after, count == self.p.$list.len()) {
                    for x in self.p.$list.iter_mut().filter(|x| ids.contains(&x.id)) {
                        $(if a.$f != b.$f {
                            x.$f = b.$f.clone();
                        })*
                    }
                }
            }};
        }
        match self.sel {
            Sel::Clip(id) => follow!(main, id, [speed, volume, mute, fade_in, fade_out, color, keys, animate, fill, blur_bg, crop, rotate, flip_h, flip_v, free]),
            Sel::Audio(id) => follow!(audio, id, [volume, fade_in, fade_out, duck]),
            Sel::Fx(id) => follow!(effects, id, [strength, color, alt, bpm, ease_in, ease_out, adjust, tint]),
            Sel::Item(id) => follow!(items, id, [opacity, anim_in, anim_out]),
            _ => {}
        }
    }

    /// Tipos misturados: o volume é o que os clipes e os áudios têm em comum.
    fn group_volume(&mut self, ui: &mut Ui, p: &Palette, list: &[Sel]) {
        let of = |s: &Self, x: &Sel| match *x {
            Sel::Clip(id) => s.p.main.iter().find(|c| c.id == id).map(|c| c.volume),
            Sel::Audio(id) => s.p.audio.iter().find(|c| c.id == id).map(|c| c.volume),
            _ => None,
        };
        let Some(v) = list.iter().find_map(|x| of(self, x)) else { return };
        section(ui, p, "Volume");
        let v0 = (v * 100.0).round();
        let mut v = v0;
        let r = sl(ui, p, "Volume", crate::widgets::Slider::new(&mut v, 0.0..=300.0).suffix(" %").fixed_decimals(0));
        self.track(&r);
        if v != v0 {
            self.p.main.iter_mut().filter(|c| list.contains(&Sel::Clip(c.id))).for_each(|c| c.volume = v / 100.0);
            self.p.audio.iter_mut().filter(|c| list.contains(&Sel::Audio(c.id))).for_each(|c| c.volume = v / 100.0);
        }
    }

    fn one_inspector(&mut self, ui: &mut Ui, p: &Palette) {
        match self.sel {
            Sel::Clip(id) => {
                if let Some(i) = self.p.main.iter().position(|c| c.id == id) {
                    self.clip_inspector(ui, p, i);
                    return;
                }
            }
            Sel::Item(id) => {
                if let Some(i) = self.p.items.iter().position(|c| c.id == id) {
                    self.item_inspector(ui, p, i);
                    return;
                }
            }
            Sel::Audio(id) => {
                if let Some(i) = self.p.audio.iter().position(|c| c.id == id) {
                    self.audio_inspector(ui, p, i);
                    return;
                }
            }
            Sel::Cut(id) => {
                if let Some(i) = self.p.main.iter().position(|c| c.id == id).filter(|i| *i > 0) {
                    let name = |i: usize| self.p.media(self.p.main[i].media).map(|m| m.name()).unwrap_or_default();
                    ui.label(RichText::new(tr("Corte")).family(bold()).size(15.0).color(p.text));
                    for n in [name(i - 1), name(i)] {
                        ui.add(egui::Label::new(RichText::new(n).size(12.5).color(p.muted)).truncate());
                    }
                    ui.add_space(6.0);
                    let t = tr(self.p.main[i].transition.map_or("Sem transição", |t| t.kind.label()));
                    ui.label(RichText::new(t).color(p.text));
                    if self.drawer != Some(Drawer::Transicoes) && widgets::secondary(ui, p, "Escolher a transição", true) {
                        self.drawer = Some(Drawer::Transicoes);
                    }
                    return;
                }
            }
            Sel::Fx(id) => {
                if let Some(i) = self.p.effects.iter().position(|e| e.id == id) {
                    self.fx_inspector(ui, p, i);
                    return;
                }
            }
            Sel::Marker(_) => {}
            Sel::Nada => {}
        }
        ui.label(RichText::new(tr("Projeto")).family(bold()).size(15.0).color(p.text));
        widgets::hint(ui, p, "Clique num clipe, texto ou áudio para ver os ajustes dele.");
        ui.add_space(8.0);
        let rows = [
            ("Espaço", "tocar / pausar"),
            ("J  K  L", "voltar, pausar, tocar"),
            ("S  ou  Ctrl+B", "dividir na agulha"),
            ("Q  W", "tirar antes, tirar depois"),
            ("N", "ligar e desligar o ímã"),
            ("Delete", "apagar (o resto encosta)"),
            ("←  →", "quadro a quadro (Shift: 1 s)"),
            ("I  O", "marcar começo e fim"),
            ("M", "marcador"),
            ("Ctrl+Z  Ctrl+Y", "desfazer, refazer"),
            ("Ctrl+C  Ctrl+V", "copiar, colar na agulha"),
            ("Ctrl+D", "duplicar"),
            ("Ctrl+clique", "escolher mais um"),
            ("Shift+clique", "escolher até ali"),
            ("Ctrl+A", "escolher tudo"),
            ("Roda", "zoom"),
            ("Shift+roda", "andar na linha do tempo"),
            ("Arrastar o vazio", "mover a prévia com zoom"),
        ];
        egui::Grid::new("atalhos").num_columns(2).spacing(vec2(10.0, 4.0)).show(ui, |ui| {
            for (k, d) in rows {
                ui.label(RichText::new(k).monospace().size(12.0).color(p.text));
                ui.label(RichText::new(tr(d)).size(12.0).color(p.muted));
                ui.end_row();
            }
        });
    }

    /// Mexe num valor com desfazer: guarda o estado quando o controle começa a ser usado.
    fn track(&mut self, r: &egui::Response) {
        if r.drag_started() || (r.changed() && !r.dragged()) || r.gained_focus() {
            self.snap();
        }
    }

    fn clip_inspector(&mut self, ui: &mut Ui, p: &Palette, i: usize) {
        let local = self.p.at(self.player.t).0.filter(|h| h.index == i).map(|h| h.local);
        let media = self.p.media(self.p.main[i].media).cloned();
        let name = media.as_ref().map(|m| m.name()).unwrap_or_default();
        ui.label(RichText::new(tr("Clipe")).family(bold()).size(15.0).color(p.text));
        ui.add(egui::Label::new(RichText::new(&name).size(12.5).color(p.muted)).truncate());
        ui.add_space(6.0);
        let mut tab = self.clip_tab;
        widgets::segmented(ui, p, &mut tab, &[(ClipTab::Video, "Vídeo"), (ClipTab::Audio, "Áudio"), (ClipTab::Velocidade, "Velocidade"), (ClipTab::Cor, "Cor")]);
        if tab != self.clip_tab {
            self.cropping = false;
        }
        self.clip_tab = tab;
        ui.add_space(8.0);
        let mut c = self.p.main[i].clone();
        match tab {
            ClipTab::Video => self.clip_video_tab(ui, p, &mut c, local, media.as_ref()),
            ClipTab::Audio => {
                let vol0 = (c.volume * 100.0).round();
                let mut vol = vol0;
                let r = sl(ui, p, "Volume", crate::widgets::Slider::new(&mut vol, 0.0..=400.0).suffix(" %").fixed_decimals(0));
                self.track(&r);
                if vol != vol0 {
                    c.volume = vol / 100.0;
                }
                let mut mute = c.mute;
                if crate::widgets::check(ui, &mut mute, tr("Sem som")).changed() {
                    self.snap();
                    c.mute = mute;
                }
                ui.add_space(4.0);
                let r = sl(ui, p, "Surgir", crate::widgets::Slider::new(&mut c.fade_in, 0.0..=3.0).suffix(" s").fixed_decimals(1));
                self.track(&r);
                let r = sl(ui, p, "Sumir", crate::widgets::Slider::new(&mut c.fade_out, 0.0..=3.0).suffix(" s").fixed_decimals(1));
                self.track(&r);
                widgets::hint(ui, p, "Surgir e sumir valem para o som e a imagem.");
                ui.add_space(6.0);
                if widgets::secondary(ui, p, "Separar o áudio", media.as_ref().is_some_and(|m| m.audio) && !c.mute) {
                    self.snap();
                    self.detach_audio(i);
                    return;
                }
                if media.as_ref().is_some_and(|m| m.audio) && !c.mute {
                    let id = c.media;
                    if self.beats_panel(ui, p, id) {
                        return;
                    }
                }
            }
            ClipTab::Velocidade => {
                let r = sl(ui, p, "Velocidade", crate::widgets::Slider::new(&mut c.speed, 0.25..=4.0).logarithmic(true).suffix("×"));
                self.track(&r);
                ui.horizontal(|ui| {
                    for s in [0.5, 1.0, 1.5, 2.0] {
                        if ui.selectable_label(c.speed == s, format!("{}×", trim_num(s as f32))).clicked() {
                            self.snap();
                            c.speed = s;
                        }
                    }
                });
                ui.label(RichText::new(format!("{}: {}", tr("Duração"), fmt(c.len()))).size(12.5).color(p.muted));
            }
            ClipTab::Cor => {
                let rs = [
                    sl(ui, p, "Brilho", crate::widgets::Slider::new(&mut c.color.brightness, -1.0..=1.0).fixed_decimals(2)),
                    sl(ui, p, "Contraste", crate::widgets::Slider::new(&mut c.color.contrast, -1.0..=1.0).fixed_decimals(2)),
                    sl(ui, p, "Saturação", crate::widgets::Slider::new(&mut c.color.saturation, -1.0..=1.0).fixed_decimals(2)),
                ];
                for r in &rs {
                    self.track(r);
                }
                if widgets::secondary(ui, p, "Redefinir a cor", !c.color.is_identity()) {
                    self.snap();
                    c.color = Color::default();
                }
                section(ui, p, "Filtros");
                self.look_grid(ui, p, &mut c, local);
            }
        }
        if self.p.main[i] != c {
            self.p.main[i] = c;
        }
    }

    /// Tamanho, posição (com o losango da animação), recorte, giro e fundo.
    fn clip_video_tab(&mut self, ui: &mut Ui, p: &Palette, c: &mut Clip, local: Option<f64>, media: Option<&Media>) {
        let screen = (self.p.width as f32, self.p.height as f32);
        let size = media.map(|m| (m.w, m.h)).unwrap_or((1, 1));
        let label = |ui: &mut Ui, t: &str| {
            ui.allocate_ui_with_layout(vec2(78.0, 24.0), widgets::fwd(Align::Center), |ui| {
                ui.set_min_size(vec2(78.0, 24.0));
                ui.label(RichText::new(tr(t)).color(p.muted));
            });
        };
        match local {
            Some(l) => {
                let mut view = c.clone();
                view.set_free(screen, size);
                let v = view_at(&view.keys, l);
                let [_, _, vw, vh] = view.place(screen, size, v, view.fill);
                // já arredondado: senão o próprio slider arredonda ao ser desenhado, e isso contaria como mudança
                let pct0 = (v.zoom * 100.0).round();
                let mut pct = pct0;
                let r = sl(ui, p, "Tamanho", crate::widgets::Slider::new(&mut pct, 10.0..=600.0).logarithmic(true).suffix(" %").fixed_decimals(0));
                self.track(&r);
                let sized = pct != pct0;
                let (mut x, mut y) = (((0.5 - v.x) * vw).round(), ((0.5 - v.y) * vh).round());
                let mut moved = [false; 2];
                ui.horizontal(|ui| {
                    label(ui, "Posição");
                    for (n, (v, pre)) in [(&mut x, "X "), (&mut y, "Y ")].into_iter().enumerate() {
                        let v0 = *v;
                        let r = ui.add(egui::DragValue::new(v).speed(1.0).fixed_decimals(0).prefix(pre)).on_hover_text(tr("Distância do meio da tela, em pixels. Arraste ou clique para digitar."));
                        self.track(&r);
                        moved[n] = *v != v0;
                    }
                });
                if sized || moved[0] || moved[1] {
                    let z = if sized { (pct / 100.0).clamp(0.1, 6.0) } else { v.zoom };
                    let (nw, nh) = (vw * z / v.zoom, vh * z / v.zoom);
                    // mudar só o tamanho não mexe na posição (e vice-versa)
                    let (px, py) = (if moved[0] { x } else { (0.5 - v.x) * vw }, if moved[1] { y } else { (0.5 - v.y) * vh });
                    c.set_free(screen, size);
                    c.set_view(l, View { zoom: z, x: 0.5 - px / nw, y: 0.5 - py / nh });
                }
                // o losango: anima o tamanho e a posição
                let at = c.key_at(l, self.p.fps);
                ui.horizontal(|ui| {
                    label(ui, "Animar");
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let start = self.player.t - l;
                    let anim = c.animated();
                    let prev = c.keys.iter().rev().find(|k| anim && k.t < l - 0.02).map(|k| k.t);
                    let next = c.keys.iter().find(|k| anim && k.t > l + 0.02).map(|k| k.t);
                    if crate::ico::button(ui, "chevron_esquerda", "Ir ao ponto anterior", prev.is_some()) {
                        self.player.seek(start + prev.unwrap_or(0.0));
                    }
                    let (icon, tip) = if at.is_some() { ("ponto_cheio", "Tirar o ponto da agulha") } else { ("ponto_chave", "Criar um ponto aqui: depois mova a agulha e mude o tamanho ou a posição") };
                    if crate::ico::toggle(ui, icon, tip, at.is_some(), p.accent) {
                        self.snap();
                        match at {
                            Some(k) => c.remove_key(k),
                            None => c.add_key(l, view_at(&c.keys, l)),
                        }
                    }
                    if crate::ico::button(ui, "chevron_direita", "Ir ao próximo ponto", next.is_some()) {
                        self.player.seek(start + next.unwrap_or(0.0));
                    }
                });
                // como vai deste ponto até o próximo
                if let Some(k) = c.key_at(l, self.p.fps).filter(|k| k + 1 < c.keys.len()) {
                    let mut e = c.keys[k].ease;
                    if widgets::segmented(ui, p, &mut e, &[(Ease::Suave, "Suave"), (Ease::Linear, "Linear"), (Ease::Salto, "Salto")]) {
                        self.snap();
                        c.keys[k].ease = e;
                    }
                }
            }
            None => {
                widgets::hint(ui, p, "Ponha a agulha sobre o clipe para mudar o tamanho e a posição.");
            }
        }
        ui.add_space(8.0);
        let mut fill = c.fill;
        if widgets::segmented(ui, p, &mut fill, &[(true, "Preencher"), (false, "Caber inteiro")]) {
            self.snap();
            c.fill = fill;
            // volta ao lugar de fábrica, a não ser que haja uma animação
            if !c.animated() {
                c.free = false;
                c.keys.clear();
            }
        }
        if !c.fill || c.free {
            let mut blur = c.blur_bg;
            if crate::widgets::check(ui, &mut blur, tr("Fundo desfocado")).changed() {
                self.snap();
                c.blur_bg = blur;
            }
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if crate::ico::labeled(ui, "recortar", "Recortar", self.cropping).on_hover_text(tr("Tirar as bordas do quadro, na prévia")).clicked() {
                if local.is_none() {
                    // o recorte é feito no quadro da agulha: leva a agulha ao começo do clipe
                    if let Some(i) = self.p.main.iter().position(|x| x.id == c.id) {
                        self.player.seek(self.p.starts()[i] + 0.01);
                    }
                }
                self.toggle_crop();
            }
            if crate::ico::labeled(ui, "girar", "Girar", false).on_hover_text(tr("Girar 90° no sentido do relógio")).clicked() {
                self.snap();
                c.rotate = (c.rotate + 90) % 360;
            }
            if crate::ico::labeled(ui, "espelhar_h", "Espelhar", c.flip_h).clicked() {
                self.snap();
                c.flip_h = !c.flip_h;
            }
            if crate::ico::labeled(ui, "espelhar_v", "Virar", c.flip_v).on_hover_text(tr("Virar de cabeça para baixo")).clicked() {
                self.snap();
                c.flip_v = !c.flip_v;
            }
        });
        ui.add_space(4.0);
        if widgets::secondary(ui, p, "Redefinir tudo", c.reframed() || !c.keys.is_empty() || c.free) {
            self.snap();
            c.crop = [0.0; 4];
            c.rotate = 0;
            (c.flip_h, c.flip_v, c.free, c.animate) = (false, false, false, false);
            c.keys.clear();
        }
    }

    /// Miniaturas do quadro do clipe com cada filtro (e a cor que ele já tem).
    fn look_thumbs(&mut self, ctx: &egui::Context, c: &Clip, local: Option<f64>) -> Option<(Vec<TextureHandle>, f32)> {
        let strip = self.p.media(c.media).filter(|m| m.kind == MediaKind::Video).and_then(|m| Some((m.id, vmedia::strip(&m.path)?))).filter(|(_, s)| !s.frames.is_empty());
        let bits = [c.color.brightness.to_bits(), c.color.contrast.to_bits(), c.color.saturation.to_bits()];
        // o quadro do clipe; sem as miniaturas do vídeo (ainda), uma cena de exemplo
        let (key, w, h) = match &strip {
            Some((id, s)) => {
                let t = c.src_at(local.unwrap_or(c.len() / 2.0));
                ((*id, ((t / s.every) as usize).min(s.frames.len() - 1), bits), s.w as usize, s.h as usize)
            }
            None => ((0, 0, bits), 96, 54),
        };
        let aspect = h as f32 / w.max(1) as f32;
        if let Some((k, v, _)) = &self.fx_thumbs {
            if *k == key {
                return Some((v.clone(), aspect));
            }
        }
        let rgba: Vec<u8> = match &strip {
            Some((_, s)) => s.frames[key.1].chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
            None => sample_scene(w, h),
        };
        let texs: Vec<TextureHandle> = Look::ALL
            .iter()
            .map(|&l| {
                let mut px = rgba.clone();
                Color { look: l, ..c.color }.apply(&mut px);
                let ci = egui::ColorImage::from_rgba_unmultiplied([w, h], &px);
                ctx.load_texture(format!("filtro_{l:?}"), ci, egui::TextureOptions::LINEAR)
            })
            .collect();
        self.fx_thumbs = Some((key, texs.clone(), aspect));
        Some((texs, aspect))
    }

    fn look_grid(&mut self, ui: &mut Ui, p: &Palette, c: &mut Clip, local: Option<f64>) {
        let thumbs = self.look_thumbs(ui.ctx(), c, local);
        let gap = 8.0;
        let w = ((ui.available_width() - gap) / 2.0).floor().max(40.0);
        let ih = (w * thumbs.as_ref().map_or(0.5625, |(_, a)| *a)).clamp(30.0, w);
        let mut clicked = None;
        for (ri, row) in Look::ALL.chunks(2).enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (ci, &l) in row.iter().enumerate() {
                    let (r, resp) = ui.allocate_exact_size(vec2(w, ih + 22.0), Sense::click());
                    let img = Rect::from_min_size(r.min, vec2(w, ih));
                    let on = c.color.look == l;
                    match &thumbs {
                        Some((t, _)) => {
                            ui.painter().image(t[ri * 2 + ci].id(), img, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        }
                        None => {
                            ui.painter().rect_filled(img, 5, p.border);
                        }
                    }
                    let st = if on {
                        Stroke::new(2.0f32, p.accent)
                    } else if resp.hovered() {
                        Stroke::new(1.0f32, p.muted)
                    } else {
                        Stroke::new(1.0f32, p.border)
                    };
                    ui.painter().rect_stroke(img, 4, st, StrokeKind::Inside);
                    ui.painter().text(pos2(img.center().x, img.max.y + 11.0), Align2::CENTER_CENTER, tr(l.label()), FontId::proportional(12.0), if on { p.text } else { p.muted });
                    if resp.clicked() {
                        clicked = Some(l);
                    }
                }
            });
            ui.add_space(4.0);
        }
        if let Some(l) = clicked {
            if l != c.color.look {
                self.snap();
                c.color.look = l;
            }
        }
    }

    fn item_inspector(&mut self, ui: &mut Ui, p: &Palette, i: usize) {
        let mut it = self.p.items[i].clone();
        let is_text = matches!(it.visual, Visual::Text(_));
        ui.label(RichText::new(tr(match &it.visual {
            Visual::Text(_) => "Texto",
            Visual::Image { .. } => "Imagem",
            Visual::Video { .. } => "Vídeo por cima",
        }))
        .family(bold())
        .size(16.0)
        .color(p.text));
        if let Visual::Text(l) = &mut it.visual {
            section(ui, p, "Texto");
            if let crate::photo::Content::Text { text, font, size, bold: b, fill, accent, .. } = &mut l.content {
                let r = ui.add(egui::TextEdit::multiline(text).desired_rows(3).desired_width(f32::INFINITY));
                if std::mem::take(&mut self.focus_text) {
                    r.request_focus();
                }
                if r.gained_focus() {
                    self.snap();
                }
                widgets::hint(ui, p, "Palavras entre *asteriscos* saem na cor de destaque.");
                egui::ComboBox::from_id_salt(("fonte", it.id)).wrap_mode(egui::TextWrapMode::Truncate).width(ui.available_width() - 8.0).selected_text(font.clone()).show_ui(ui, |ui| {
                    for fam in crate::photo::families() {
                        if ui.selectable_label(*font == fam.name, &fam.name).clicked() {
                            *font = fam.name.clone();
                        }
                    }
                });
                let r = sl(ui, p, "Tamanho", crate::widgets::Slider::new(size, 8.0..=400.0));
                self.track(&r);
                ui.horizontal(|ui| {
                    crate::widgets::check(ui, b, tr("Negrito"));
                    let c = fill.main_color();
                    let mut col = Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
                    if egui::color_picker::color_edit_button_srgba(ui, &mut col, egui::color_picker::Alpha::Opaque).changed() {
                        *fill = crate::photo::Fill::Solid([col.r(), col.g(), col.b(), 255]);
                    }
                    ui.label(tr("Cor"));
                    let a = accent.unwrap_or([255, 214, 0, 255]);
                    let mut ac = Color32::from_rgb(a[0], a[1], a[2]);
                    if egui::color_picker::color_edit_button_srgba(ui, &mut ac, egui::color_picker::Alpha::Opaque).changed() {
                        *accent = Some([ac.r(), ac.g(), ac.b(), 255]);
                    }
                    ui.label(tr("Destaque"));
                });
            }
            let mut outline = l.outline.is_some();
            if crate::widgets::check(ui, &mut outline, tr("Contorno")).changed() {
                let sz = text_size(l);
                l.outline = outline.then_some(crate::photo::Outline { color: [0, 0, 0, 255], width: sz * 0.06 });
            }
            if let Some(o) = &mut l.outline {
                sl(ui, p, "Contorno", crate::widgets::Slider::new(&mut o.width, 0.5..=40.0));
            }
            let mut shadow = l.shadow.is_some();
            if crate::widgets::check(ui, &mut shadow, tr("Sombra")).changed() {
                let sz = text_size(l);
                l.shadow = shadow.then_some(crate::photo::Shadow { color: [0, 0, 0, 150], dx: 0.0, dy: sz * 0.04, blur: sz * 0.08 });
            }
            ui.label(RichText::new(tr("Estilos prontos")).size(12.0).color(p.muted));
            ui.horizontal_wrapped(|ui| {
                for (name, st) in text_presets() {
                    if ui.small_button(tr(name)).clicked() {
                        self.snap();
                        let mut s = st.clone();
                        s.size = 100.0;
                        s.apply(l);
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("Posição"));
                let ph = self.p.height as f32;
                for (label, y) in [("Em cima", 0.14), ("Meio", 0.5), ("Embaixo", 0.84)] {
                    if ui.small_button(tr(label)).clicked() {
                        self.snap();
                        it.cx = self.p.width as f32 / 2.0;
                        it.cy = ph * y;
                    }
                }
            });
        }
        section(ui, p, "Tempo e animação");
        let r = sl(ui, p, "Duração", crate::widgets::Slider::new(&mut it.dur, 0.2..=600.0).logarithmic(true).suffix(" s").fixed_decimals(1));
        self.track(&r);
        for (label, a) in [("Entrada", &mut it.anim_in), ("Saída", &mut it.anim_out)] {
            ui.horizontal(|ui| {
                ui.label(tr(label));
                egui::ComboBox::from_id_salt((label, it.id)).wrap_mode(egui::TextWrapMode::Truncate).selected_text(tr(a.label())).show_ui(ui, |ui| {
                    for x in Anim::ALL {
                        ui.selectable_value(a, x, tr(x.label()));
                    }
                });
            });
        }
        let mut op = it.opacity * 100.0;
        let r = sl(ui, p, "Opacidade", crate::widgets::Slider::new(&mut op, 0.0..=100.0).suffix(" %").fixed_decimals(0));
        self.track(&r);
        it.opacity = op / 100.0;
        if !is_text {
            let mut scale = it.w / self.p.width as f32 * 100.0;
            let before = scale;
            let r = sl(ui, p, "Largura", crate::widgets::Slider::new(&mut scale, 5.0..=200.0).suffix(" %").fixed_decimals(0));
            self.track(&r);
            if scale != before {
                let f = scale / before.max(0.01);
                it.w *= f;
                it.h *= f;
            }
            if widgets::secondary(ui, p, "Tela cheia", true) {
                self.snap();
                let (pw, ph) = (self.p.width as f32, self.p.height as f32);
                let f = (pw / it.w).max(ph / it.h);
                it.w *= f;
                it.h *= f;
                it.cx = pw / 2.0;
                it.cy = ph / 2.0;
            }
        }
        if let Visual::Video { volume, .. } = &mut it.visual {
            let mut v = *volume * 100.0;
            let r = sl(ui, p, "Volume", crate::widgets::Slider::new(&mut v, 0.0..=200.0).suffix(" %").fixed_decimals(0));
            self.track(&r);
            *volume = v / 100.0;
        }
        if self.p.items[i] != it {
            self.p.items[i] = it;
        }
    }

    /// Batidas da música: achar, escolher quais marcar e levar os cortes do vídeo até elas. `true` = mexeu na faixa principal.
    fn beats_panel(&mut self, ui: &mut Ui, p: &Palette, media: u64) -> bool {
        section(ui, p, "Batidas");
        let running = self.ai.state().running;
        let Some(i) = self.p.beats.iter().position(|b| b.media == media) else {
            ui.add(egui::Label::new(RichText::new(tr("Marca o ritmo da música na linha do tempo. O ímã gruda nas marcas.")).size(12.0).color(p.muted)).wrap());
            ui.add_space(2.0);
            if widgets::secondary(ui, p, "Achar as batidas", !running) {
                if let Some(path) = self.p.media(media).map(|m| m.path.clone()) {
                    let out = self.ai_out.clone();
                    self.ai.start(ui.ctx(), move |ctl| {
                        ctl.status("Procurando as batidas…");
                        match crate::beats::find(&path, &|x| ctl.progress(x), &|| ctl.cancelled()) {
                            Ok(f) => {
                                out.lock().unwrap().push(AiResult::Beats(media, f));
                                ctl.status("Pronto.");
                            }
                            Err(e) => {
                                ctl.log(LogKind::Err, format!("✖ {e}"));
                                ctl.status("Erro.");
                            }
                        }
                        ctl.progress(1.0);
                    });
                }
            }
            job_line(ui, p, &self.ai);
            return false;
        };
        let mut b = self.p.beats[i].clone();
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{:.0} BPM", b.bpm)).color(p.text));
            ui.with_layout(widgets::back(Align::Center), |ui| {
                if crate::ico::button(ui, "apagar", "Tirar as batidas", true) {
                    self.snap();
                    self.p.beats.remove(i);
                }
            });
        });
        if self.p.beats.get(i).is_none_or(|x| x.media != media) {
            return false;
        }
        const EVERY: [(u32, &str); 6] = [(0, "Batidas e meios"), (1, "Todas as batidas"), (2, "Uma sim, uma não"), (4, "Só o tempo forte"), (8, "A cada 2 compassos"), (16, "A cada 4 compassos")];
        let row = |ui: &mut Ui, label: &str, add: &mut dyn FnMut(&mut Ui)| {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(78.0, 24.0), widgets::fwd(Align::Center), |ui| {
                    ui.set_min_size(vec2(78.0, 24.0));
                    ui.add(egui::Label::new(RichText::new(tr(label)).color(p.muted)).truncate());
                });
                add(ui);
            });
        };
        let before = b.clone();
        row(ui, "Marcar", &mut |ui| {
            egui::ComboBox::from_id_salt("batidas_marcar").wrap_mode(egui::TextWrapMode::Truncate).width((ui.available_width() - 4.0).max(60.0)).selected_text(tr(EVERY.iter().find(|e| e.0 == b.every).map_or("", |e| e.1))).show_ui(ui, |ui| {
                for (v, t) in EVERY {
                    ui.selectable_value(&mut b.every, v, tr(t));
                }
            });
        });
        row(ui, "Tempo forte", &mut |ui| {
            // a conta de 1 a 4 começa noutra batida
            if crate::ico::button(ui, "chevron_esquerda", "Uma batida antes", true) {
                b.first = (b.first + 3) % 4;
            }
            if crate::ico::button(ui, "chevron_direita", "Uma batida depois", true) {
                b.first = (b.first + 1) % 4;
            }
        });
        if b != before {
            self.snap();
        }
        let s0 = (b.shift * 1000.0).round();
        let mut s = s0;
        let r = sl(ui, p, "Ajuste fino", crate::widgets::Slider::new(&mut s, -250.0..=250.0).suffix(" ms").fixed_decimals(0));
        self.track(&r);
        if s != s0 {
            b.shift = s / 1000.0;
        }
        if self.p.beats[i] != b {
            self.p.beats[i] = b;
        }
        ui.add_space(4.0);
        let marks: Vec<f64> = self.p.beat_marks(Some(media)).into_iter().map(|m| m.0).collect();
        let own = self.p.main.iter().any(|c| c.media == media && !c.mute) && !self.p.audio.iter().any(|a| a.media == media);
        let mut changed = false;
        // os cortes andam até a música; quando ela é o som do próprio vídeo, andariam juntos
        if !own && widgets::secondary(ui, p, "Levar os cortes até as batidas", !marks.is_empty() && !self.p.main.is_empty()) {
            let old = self.p.clone();
            let dur: HashMap<u64, f64> = self.p.media.iter().map(|m| (m.id, if m.kind == MediaKind::Image { 0.0 } else { m.dur })).collect();
            let n = self.p.fit_to_beats(&marks, |m| dur.get(&m).copied().unwrap_or(0.0));
            changed = self.beats_done(old, n, "cortes levados até as batidas.");
        }
        if widgets::secondary(ui, p, "Dividir o vídeo nas batidas", !marks.is_empty() && !self.p.main.is_empty()) {
            let old = self.p.clone();
            let n = self.p.split_on_beats(&marks);
            changed |= self.beats_done(old, n, "cortes nas batidas.");
        }
        changed
    }

    fn beats_done(&mut self, old: Project, n: usize, what: &str) -> bool {
        if n == 0 {
            self.say(true, tr("Os cortes já estão nas batidas."));
            return false;
        }
        self.hist.push(&old);
        self.say(true, format!("✔ {n} {}", tr(what)));
        true
    }

    /// O ritmo da música no trecho do efeito Batida: batidas por minuto e o atraso da primeira.
    fn beat_of(&self, e: &Effect) -> Option<(f32, f32)> {
        let mut full = self.p.clone();
        full.beats.iter_mut().for_each(|b| b.every = 1);
        let v: Vec<f64> = full.beat_marks(None).into_iter().map(|m| m.0).filter(|t| *t >= e.start - 1.0 && *t <= e.end() + 1.0).collect();
        if v.len() < 2 {
            return None;
        }
        let gap = (v[v.len() - 1] - v[0]) / (v.len() - 1) as f64;
        let first = v.iter().find(|t| **t >= e.start - 1e-3)?;
        Some(((60.0 / gap) as f32, ((first - e.start) % gap) as f32))
    }

    /// Marcas de batida em que o ímã gruda: só quando há espaço entre elas (de longe, tudo grudaria em tudo).
    fn beat_snaps(&self) -> Vec<f64> {
        let v = self.p.beat_marks(None);
        let gap = v.windows(2).map(|w| w[1].0 - w[0].0).filter(|g| *g > 0.02).fold(f64::MAX, f64::min);
        if gap * self.pps < 18.0 { Vec::new() } else { v.into_iter().map(|m| m.0).collect() }
    }

    fn audio_inspector(&mut self, ui: &mut Ui, p: &Palette, i: usize) {
        let mut a = self.p.audio[i].clone();
        let name = self.p.media(a.media).map(|m| m.name()).unwrap_or_default();
        ui.label(RichText::new(tr("Áudio")).family(bold()).size(15.0).color(p.text));
        ui.add(egui::Label::new(RichText::new(&name).size(12.5).color(p.muted)).truncate());
        section(ui, p, "Volume");
        let vol0 = (a.volume * 100.0).round();
        let mut vol = vol0;
        let r = sl(ui, p, "Volume", crate::widgets::Slider::new(&mut vol, 0.0..=300.0).suffix(" %").fixed_decimals(0));
        self.track(&r);
        if vol != vol0 {
            a.volume = vol / 100.0;
        }
        let r = sl(ui, p, "Surgir", crate::widgets::Slider::new(&mut a.fade_in, 0.0..=10.0).suffix(" s").fixed_decimals(1));
        self.track(&r);
        let r = sl(ui, p, "Sumir", crate::widgets::Slider::new(&mut a.fade_out, 0.0..=10.0).suffix(" s").fixed_decimals(1));
        self.track(&r);
        section(ui, p, "Abaixar na fala");
        let r = crate::widgets::check(ui, &mut a.duck, tr("Abaixar sozinho quando alguém fala"));
        self.track(&r);
        if a.duck {
            let mut d = self.p.duck_db;
            let r = sl(ui, p, "Quanto", crate::widgets::Slider::new(&mut d, -30.0..=-4.0).suffix(" dB").fixed_decimals(0));
            self.track(&r);
            self.p.duck_db = d;
        }
        let media = a.media;
        if self.p.audio[i] != a {
            self.p.audio[i] = a;
        }
        self.beats_panel(ui, p, media);
    }

    fn fx_inspector(&mut self, ui: &mut Ui, p: &Palette, i: usize) {
        use crate::widgets::Slider;
        let mut e = self.p.effects[i].clone();
        // o nome, e ao lado ver (ou ouvir) e voltar ao padrão, sempre à mão
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr(e.kind.label())).family(bold()).size(15.0).color(p.text));
            ui.with_layout(widgets::back(Align::Center), |ui| {
                if crate::ico::button(ui, "tocar", if e.kind.is_sound() { "Ouvir" } else { "Ver o efeito" }, true) {
                    self.play_fx(i);
                }
                if crate::ico::button(ui, "desfazer", "Voltar os ajustes ao padrão", !e.untouched()) {
                    self.snap();
                    e.reset();
                }
            });
        });
        let hint = match e.kind.aim() {
            Aim::Nada => None,
            Aim::Ponto => Some("Clique na prévia no ponto que vai aproximar."),
            Aim::Area => Some("Na prévia, arraste a área ou desenhe outra."),
            Aim::Seta => Some("Na prévia, arraste a ponta e a cauda, ou desenhe outra seta."),
        };
        if let Some(h) = hint {
            ui.add(egui::Label::new(RichText::new(tr(h)).size(12.0).color(p.muted)).wrap());
        }
        ui.add_space(6.0);
        if let Some((a, b)) = e.kind.options() {
            let mut v = e.alt;
            if widgets::segmented(ui, p, &mut v, &[(false, a), (true, b)]) {
                self.snap();
                e.alt = v;
            }
            ui.add_space(4.0);
        }
        // a força; nas vozes, em semitons
        let semis = match e.kind {
            FxKind::VozGrave => -10.0,
            FxKind::VozFina => 11.0,
            _ => 0.0f32,
        };
        let s0 = if semis != 0.0 { (e.strength * semis * 10.0).round() / 10.0 } else { (e.strength * 100.0).round() };
        let mut s = s0;
        let w = if semis != 0.0 { Slider::new(&mut s, semis.min(0.0)..=semis.max(0.0)).suffix(" st").fixed_decimals(1) } else { Slider::new(&mut s, 0.0..=100.0).suffix(" %").fixed_decimals(0) };
        let r = sl_w(ui, p, e.kind.strength_label(), FX_LABEL, w);
        self.track(&r);
        if s != s0 {
            e.strength = (s / if semis != 0.0 { semis } else { 100.0 }).clamp(0.0, 1.0);
        }
        if e.kind == FxKind::Batida {
            let r = sl_w(ui, p, "Batidas/min", FX_LABEL, Slider::new(&mut e.bpm, 40.0..=220.0).fixed_decimals(0));
            self.track(&r);
            if let Some((bpm, offset)) = self.beat_of(&e) {
                if widgets::secondary(ui, p, "Seguir a música", (e.bpm - bpm).abs() > 0.01 || (e.v("offset") - offset).abs() > 0.004) {
                    self.snap();
                    e.bpm = bpm;
                    if let Some(q) = e.kind.params().iter().find(|q| q.id == "offset") {
                        e.set(q, offset);
                    }
                }
            }
        }
        let params = e.kind.params();
        for q in params {
            self.fx_param(ui, p, &mut e, q);
        }
        if e.shows_color() {
            ui.add_space(4.0);
            let tinted = !e.kind.has_color();
            let mut col = if tinted { e.tint() } else { e.color };
            let before = col;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                for c in [[240u8, 48, 48], [255, 226, 60], [60, 210, 110], [60, 150, 255], [255, 255, 255], [0, 0, 0]] {
                    let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                    ui.painter().circle(r.center(), 8.5, Color32::from_rgb(c[0], c[1], c[2]), Stroke::new(1.0f32, p.border));
                    if col == c || resp.hovered() {
                        ui.painter().circle_stroke(r.center(), 10.5, Stroke::new(if col == c { 2.0f32 } else { 1.0 }, if col == c { p.accent } else { p.muted }));
                    }
                    if resp.clicked() && col != c {
                        self.snap();
                        col = c;
                    }
                }
                let r = egui::color_picker::color_edit_button_srgb(ui, &mut col).on_hover_text(tr("Outra cor"));
                self.track(&r);
            });
            if col != before {
                if tinted {
                    e.tint = Some(col);
                } else {
                    e.color = col;
                }
            }
        }
        section(ui, p, "Entrada e saída");
        // o zoom lento já anda sozinho: só a ponta que volta ao normal tem ajuste
        let (show_in, show_out) = if e.kind == FxKind::ZoomLento { (e.alt, !e.alt) } else { (true, true) };
        if show_in {
            let r = sl_w(ui, p, "Entrada", FX_LABEL, Slider::new(&mut e.ease_in, 0.0..=5.0).suffix(" s").fixed_decimals(2));
            self.track(&r);
        }
        if show_out {
            let r = sl_w(ui, p, "Saída", FX_LABEL, Slider::new(&mut e.ease_out, 0.0..=5.0).suffix(" s").fixed_decimals(2));
            self.track(&r);
        }
        if let Some(q) = e.kind.curve_param() {
            self.fx_param(ui, p, &mut e, q);
        }
        if e.kind.is_sound() {
            section(ui, p, "Volume e tom");
            for q in &vfx::SOUND_FINISH {
                self.fx_param(ui, p, &mut e, q);
            }
        }
        if self.p.effects[i] != e {
            self.p.effects[i] = e;
        }
    }

    /// Um ajuste próprio do efeito: slider, ou menu quando ele tem opções.
    fn fx_param(&mut self, ui: &mut Ui, p: &Palette, e: &mut Effect, q: &'static vfx::Param) {
        if e.hidden(q.id) {
            return;
        }
        let v0 = e.v(q.id);
        if !q.options.is_empty() {
            let mut v = v0 as usize;
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(FX_LABEL, 24.0), widgets::fwd(Align::Center), |ui| {
                    ui.set_min_size(vec2(FX_LABEL, 24.0));
                    ui.add(egui::Label::new(RichText::new(tr(q.label)).color(p.muted)).truncate());
                });
                egui::ComboBox::from_id_salt(("ajuste_efeito", q.id)).wrap_mode(egui::TextWrapMode::Truncate).width((ui.available_width() - 4.0).max(60.0)).selected_text(tr(q.options[v.min(q.options.len() - 1)])).show_ui(ui, |ui| {
                    for (n, o) in q.options.iter().enumerate() {
                        ui.selectable_value(&mut v, n, tr(o));
                    }
                });
            });
            if v != v0 as usize {
                self.snap();
                e.set(q, v as f32);
            }
            return;
        }
        // casas conforme o tamanho do intervalo
        let span = q.max - q.min;
        let dec = if q.id == "turns" || q.id == "lines" && q.unit.is_empty() || q.id == "repeats" || span > 60.0 { 0 } else if span > 3.0 { 1 } else { 2 };
        let k = 10f32.powi(dec);
        let shown = (v0 * k).round() / k;
        let mut v = shown;
        let r = sl_w(ui, p, q.label, FX_LABEL, crate::widgets::Slider::new(&mut v, q.min..=q.max).suffix(q.unit).fixed_decimals(dec as usize));
        self.track(&r);
        if v != shown {
            e.set(q, v);
        }
    }

    // ------------------------------------------------------------- linha do tempo

    fn timeline(&mut self, ui: &mut Ui, p: &Palette, r: Rect) {
        let ctx = ui.ctx().clone();
        panel(ui, p, r);
        let gutter = 34.0;
        let tools_h = 36.0;
        let body = Rect::from_min_max(pos2(r.min.x + gutter, r.min.y + tools_h), pos2(r.max.x - 6.0, r.max.y - 4.0));
        self.tl_w = body.width();
        let dur = self.p.duration().max(5.0);
        let fit_pps = (body.width() as f64 / (dur * 1.05)).max(0.0005);
        self.pps = self.pps.clamp(fit_pps.min(0.5), 2000.0);
        let x_of = |t: f64, s: &Self| body.min.x + ((t - s.scroll) * s.pps) as f32;
        let t_of = |x: f32, s: &Self| s.scroll + ((x - body.min.x) as f64 / s.pps);
        // linhas: régua, marcadores, camadas, principal, áudio
        let item_lanes = self.p.items.iter().map(|i| i.lane + 1).max().unwrap_or(0).max(1) + 1;
        let audio_lanes = self.p.audio.iter().map(|a| a.lane + 1).max().unwrap_or(0).max(1) + 1;
        // a faixa de efeitos, logo acima do vídeo; arrastando um efeito, sobra uma para pôr em cima de outro
        let lanes_of = |s: &Self, sound: bool| s.p.effects.iter().filter(|e| e.kind.is_sound() == sound).map(|e| e.lane + 1).max().unwrap_or(0);
        let fx_used = lanes_of(self, false).max(1);
        let fx_more = matches!(self.drag, Some(Drag::ItemMove { track: Track::Fx, .. })) as u32;
        // a dos efeitos de som fica embaixo do vídeo, e só aparece quando tem algum ou a gaveta deles está aberta
        let sounds_open = self.drawer == Some(Drawer::Efeitos) && self.fx_sound;
        let sfx_used = lanes_of(self, true).max(sounds_open as u32);
        let (ruler_h, mark_h, lane_h, main_h, alane_h) = (22.0, 16.0, 26.0, 80.0, 42.0);
        let fx_h = fx_used as f32 * lane_h;
        let content_h = ruler_h + mark_h + item_lanes as f32 * lane_h + fx_h + sfx_used as f32 * lane_h + main_h + audio_lanes as f32 * alane_h + 8.0;
        self.tl_content_h = content_h + tools_h + 4.0;
        let max_v = (content_h - body.height()).max(0.0);
        self.vscroll = self.vscroll.clamp(0.0, max_v);
        let y0 = body.min.y - self.vscroll;
        let ruler = Rect::from_min_size(pos2(body.min.x, body.min.y), vec2(body.width(), ruler_h));
        let marks = Rect::from_min_size(pos2(body.min.x, y0 + ruler_h), vec2(body.width(), mark_h));
        let lane_rect = |l: u32| Rect::from_min_size(pos2(body.min.x, y0 + ruler_h + mark_h + (item_lanes - 1 - l) as f32 * lane_h), vec2(body.width(), lane_h - 3.0));
        let main_r = Rect::from_min_size(pos2(body.min.x, y0 + ruler_h + mark_h + item_lanes as f32 * lane_h + fx_h + 2.0), vec2(body.width(), main_h - 4.0));
        let fx_rect = |sound: bool, l: u32| {
            let y = if sound { main_r.max.y + 4.0 + l as f32 * lane_h } else { main_r.min.y - 2.0 - (l + 1) as f32 * lane_h };
            Rect::from_min_size(pos2(body.min.x, y), vec2(body.width(), lane_h - 3.0))
        };
        let audio_rect = |l: u32| Rect::from_min_size(pos2(body.min.x, main_r.max.y + 6.0 + sfx_used as f32 * lane_h + l as f32 * alane_h), vec2(body.width(), alane_h - 4.0));
        let painter = ui.painter_at(Rect::from_min_max(pos2(r.min.x, body.min.y), body.max));
        // trocar de faixa desliza (camadas, efeitos e sons), em vez de pular
        let actx = ui.ctx().clone();
        let slide = |kind: &str, id: u64, r: Rect| -> Rect {
            let rel = r.min.y - y0;
            let shown = actx.animate_value_with_time(egui::Id::new(("faixa_y", kind, id)), rel, 0.14);
            r.translate(vec2(0.0, shown - rel))
        };
        // ícones das faixas
        let gp = ui.painter_at(Rect::from_min_max(pos2(r.min.x, body.min.y + ruler_h), pos2(body.min.x, body.max.y)));
        for l in 0..item_lanes {
            crate::ico::text(&gp, pos2(r.min.x + gutter / 2.0, lane_rect(l).center().y), Align2::CENTER_CENTER, '\u{E8D2}', 12.0, p.muted);
        }
        let fx_rows: Vec<(bool, u32)> = (0..fx_used).map(|l| (false, l)).chain((0..sfx_used).map(|l| (true, l))).collect();
        for (sound, l) in fx_rows.iter().copied() {
            crate::ico::text(&gp, pos2(r.min.x + gutter / 2.0, fx_rect(sound, l).center().y), Align2::CENTER_CENTER, if sound { "eco" } else { "efeitos" }, 13.0, p.muted);
        }
        crate::ico::text(&gp, pos2(r.min.x + gutter / 2.0, main_r.center().y), Align2::CENTER_CENTER, '\u{E714}', 14.0, p.text);
        for l in 0..audio_lanes {
            crate::ico::text(&gp, pos2(r.min.x + gutter / 2.0, audio_rect(l).center().y), Align2::CENTER_CENTER, '\u{E8D6}', 12.0, p.muted);
        }
        // interação geral (fundo)
        let resp = ui.interact(body, ui.id().with("linha_tempo"), Sense::click_and_drag());
        let hover = resp.hover_pos();
        // roda: zoom em volta do ponteiro (Ctrl+roda também: o egui entrega como pinça); Shift+roda ou arrastar
        // de lado no touchpad: andar no tempo; Alt+roda: subir e descer nas faixas
        let max_pps = 2000.0;
        self.timeline_bar(ui, p, Rect::from_min_size(r.min, vec2(r.width(), tools_h)), fit_pps, max_pps);
        if self.drag.is_none() {
            self.snapped = None;
        }
        // toque: o projeto de quando o dedo encostou; com dois dedos, o que o primeiro começou é desfeito e eles
        // andam no tempo (de lado), nas faixas (para cima e para baixo) e dão zoom (pinça, logo abaixo)
        if widgets::touch() {
            let down = ui.input(|i| i.pointer.any_down());
            if !down {
                self.touch_start = None;
            } else if self.touch_start.is_none() && resp.is_pointer_button_down_on() {
                self.touch_start = Some(self.p.clone());
            }
            if let Some(mt) = ui.input(|i| i.multi_touch()).filter(|m| r.contains(m.start_pos)) {
                if !matches!(self.drag, None | Some(Drag::Nada)) {
                    if let Some(p0) = self.touch_start.clone() {
                        self.p = p0;
                    }
                }
                if self.drag.is_some() {
                    self.drag = Some(Drag::Nada);
                }
                self.scroll -= mt.translation_delta.x as f64 / self.pps;
                self.vscroll = (self.vscroll - mt.translation_delta.y).clamp(0.0, max_v);
            }
        }
        // a pinça que começou na prévia não mexe aqui
        let pinch_here = ui.input(|i| i.multi_touch()).is_none_or(|m| r.contains(m.start_pos));
        if resp.hovered() && pinch_here {
            let (scroll, pinch, mods) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers));
            let x = hover.map(|h| h.x).unwrap_or(body.center().x);
            let at = t_of(x, self);
            let mut f = pinch as f64;
            if mods.alt {
                self.vscroll = (self.vscroll - scroll.y - scroll.x).clamp(0.0, max_v);
            } else if scroll.x.abs() > scroll.y.abs() {
                self.scroll -= scroll.x as f64 / self.pps;
            } else if scroll.y.abs() > 0.1 {
                f *= (scroll.y as f64 * 0.0025).exp();
            }
            if (f - 1.0).abs() > 1e-4 {
                self.pps = (self.pps * f).clamp(fit_pps.min(0.5), max_pps);
                self.scroll = at - (x - body.min.x) as f64 / self.pps;
            }
        }
        if self.fit {
            self.pps = fit_pps;
            self.scroll = 0.0;
            self.fit = false;
        }
        let visible = body.width() as f64 / self.pps;
        // a agulha mudou por fora (atalho, transcrição, marcador) e saiu da vista: vai até ela
        if self.drag.is_none() && (self.player.t - self.shown_t).abs() > 1e-6 && (self.player.t < self.scroll || self.player.t > self.scroll + visible) {
            self.scroll = self.player.t - visible * 0.3;
        }
        self.shown_t = self.player.t;
        self.scroll = self.scroll.clamp(0.0, (dur * 1.05 - visible).max(0.0));
        // segue a agulha tocando
        if self.player.playing && (self.player.t > self.scroll + visible * 0.92 || self.player.t < self.scroll) {
            self.scroll = (self.player.t - visible * 0.1).max(0.0);
        }
        // régua
        let rp = ui.painter_at(body);
        rp.rect_filled(ruler, 0, p.card);
        let step = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1200.0, 1800.0, 3600.0].into_iter().find(|s| s * self.pps >= 70.0).unwrap_or(7200.0);
        let mut tt = (self.scroll / step).floor() * step;
        while tt < self.scroll + visible {
            let x = x_of(tt, self);
            rp.line_segment([pos2(x, ruler.max.y - 6.0), pos2(x, ruler.max.y)], Stroke::new(1.0f32, p.muted));
            rp.text(pos2(x + 3.0, ruler.min.y + 2.0), Align2::LEFT_TOP, short_time(tt, step), FontId::proportional(10.5), p.muted);
            for k in 1..5 {
                let xx = x_of(tt + step * k as f64 / 5.0, self);
                rp.line_segment([pos2(xx, ruler.max.y - 3.0), pos2(xx, ruler.max.y)], Stroke::new(1.0f32, p.border));
            }
            tt += step;
        }
        if let (Some(a), Some(b)) = self.mark {
            rp.rect_filled(Rect::from_min_max(pos2(x_of(a, self), ruler.min.y), pos2(x_of(b, self), ruler.max.y)), 0, p.accent.gamma_multiply(0.25));
        }
        // marcadores
        let mut hits: Vec<(Rect, Sel)> = Vec::new();
        // faixas das transições (as pontas mudam a duração) e os botões dos cortes
        let mut tbars: Vec<(Rect, u64)> = Vec::new();
        let mut cuts: Vec<(Rect, u64)> = Vec::new();
        let mut mark_ts: Vec<f64> = self.p.markers.iter().map(|m| m.t).collect();
        mark_ts.sort_by(f64::total_cmp);
        for mk in &self.p.markers {
            let x = x_of(mk.t, self);
            let selected = self.sel == Sel::Marker(mk.id);
            let col = if selected { p.accent } else { Color32::from_rgb(0xE0, 0xA0, 0x20) };
            if let Some(e) = mk.end {
                let rr = Rect::from_min_max(pos2(x, marks.min.y + 2.0), pos2(x_of(e, self), marks.max.y - 2.0));
                ui.painter_at(body).rect_filled(rr, 3, col.gamma_multiply(0.45));
                ui.painter_at(rr.intersect(body)).text(rr.min + vec2(4.0, 0.0), Align2::LEFT_TOP, &mk.name, FontId::proportional(10.5), p.text);
                hits.push((rr, Sel::Marker(mk.id)));
            } else {
                let tri = vec![pos2(x - 5.0, marks.min.y + 2.0), pos2(x + 5.0, marks.min.y + 2.0), pos2(x, marks.max.y - 2.0)];
                painter.add(egui::Shape::convex_polygon(tri, col, Stroke::NONE));
                // o nome, até o próximo marcador
                let next = mark_ts.iter().find(|t| **t > mk.t + 1e-6).map(|t| x_of(*t, self) - 8.0).unwrap_or(body.max.x);
                let name = Rect::from_min_max(pos2(x + 8.0, marks.min.y), pos2(next.min(x + 160.0), marks.max.y));
                if name.width() > 24.0 {
                    ui.painter_at(name.intersect(body)).text(pos2(name.min.x, marks.center().y), Align2::LEFT_CENTER, &mk.name, FontId::proportional(10.5), if selected { p.text } else { p.muted });
                }
                hits.push((Rect::from_center_size(pos2(x, marks.center().y), vec2(16.0, mark_h)), Sel::Marker(mk.id)));
            }
        }
        // daqui em diante, só dentro das faixas: nada passa por cima dos ícones da esquerda nem da régua
        let wide = painter;
        let area = Rect::from_min_max(pos2(body.min.x, ruler.max.y), body.max);
        let painter = ui.painter_at(area);
        let picked: std::collections::HashSet<Sel> = self.picked().into_iter().collect();
        // faixas vazias: dizem o que vai nelas
        for l in 0..item_lanes {
            let lr = lane_rect(l);
            painter.rect_filled(lr, 3, p.input.gamma_multiply(0.5));
            if !self.p.items.iter().any(|i| i.lane == l) && l == 0 {
                painter.text(pos2(body.min.x + 10.0, lr.center().y), Align2::LEFT_CENTER, tr("Textos, imagens e vídeos por cima: arraste aqui"), FontId::proportional(11.0), p.muted);
            }
        }
        for l in 0..audio_lanes {
            let ar = audio_rect(l);
            painter.rect_filled(ar, 3, p.input.gamma_multiply(0.5));
            if !self.p.audio.iter().any(|a| a.lane == l) && l == 0 {
                painter.text(pos2(body.min.x + 10.0, ar.center().y), Align2::LEFT_CENTER, tr("Músicas e sons: arraste aqui"), FontId::proportional(11.0), p.muted);
            }
        }
        // camadas
        for it in &self.p.items {
            let lr = slide("camada", it.id, lane_rect(it.lane));
            let rr = Rect::from_min_max(pos2(x_of(it.start, self), lr.min.y), pos2(x_of(it.end(), self).max(x_of(it.start, self) + 3.0), lr.max.y));
            if rr.max.x < body.min.x || rr.min.x > body.max.x {
                continue;
            }
            let col = match it.visual {
                Visual::Text(_) => Color32::from_rgb(0x7F, 0x77, 0xDD),
                Visual::Image { .. } => Color32::from_rgb(0x1D, 0x9E, 0x75),
                Visual::Video { .. } => Color32::from_rgb(0x37, 0x8A, 0xDD),
            };
            let selected = picked.contains(&Sel::Item(it.id));
            painter.rect_filled(rr, 4, col.gamma_multiply(if selected { 1.0 } else { 0.8 }));
            if selected {
                painter.rect_stroke(rr, 4, Stroke::new(2.0f32, p.text), StrokeKind::Inside);
            }
            let label = match &it.visual {
                Visual::Text(l) => match &l.content {
                    crate::photo::Content::Text { text, .. } => text.lines().next().unwrap_or("").to_string(),
                    _ => String::new(),
                },
                _ => it.name.clone(),
            };
            let tp = ui.painter_at(rr.intersect(area));
            tp.text(pos2(rr.min.x.max(area.min.x) + 6.0, rr.center().y), Align2::LEFT_CENTER, label, FontId::proportional(11.5), Color32::WHITE);
            hits.push((rr, Sel::Item(it.id)));
        }
        // efeitos
        for (sound, l) in fx_rows {
            painter.rect_filled(fx_rect(sound, l), 3, p.input.gamma_multiply(0.5));
            if lanes_of(self, sound) == 0 {
                painter.text(pos2(body.min.x + 10.0, fx_rect(sound, l).center().y), Align2::LEFT_CENTER, tr(if sound { "Efeitos de som: arraste aqui" } else { "Efeitos: arraste aqui" }), FontId::proportional(11.0), p.muted);
            }
        }
        for e in &self.p.effects {
            let lr = slide("efeito", e.id, fx_rect(e.kind.is_sound(), e.lane));
            let rr = Rect::from_min_max(pos2(x_of(e.start, self), lr.min.y), pos2(x_of(e.end(), self).max(x_of(e.start, self) + 3.0), lr.max.y));
            if rr.max.x < body.min.x || rr.min.x > body.max.x {
                continue;
            }
            let selected = picked.contains(&Sel::Fx(e.id));
            let col = if e.kind.is_sound() { Color32::from_rgb(0xB0, 0x3F, 0x7A) } else { Color32::from_rgb(0xB8, 0x5C, 0x1E) };
            painter.rect_filled(rr, 4, col.gamma_multiply(if selected { 1.0 } else { 0.8 }));
            let tp = ui.painter_at(rr.intersect(area));
            // a entrada e a saída suaves, como rampas
            for (s, x, d) in [(e.ease_in, rr.min.x, 1.0f32), (e.ease_out, rr.max.x, -1.0)] {
                let w = (s.min(e.dur / 2.0) * self.pps) as f32;
                if w > 2.0 {
                    tp.add(egui::Shape::convex_polygon(vec![pos2(x, rr.min.y), pos2(x + w * d, rr.min.y), pos2(x, rr.max.y)], Color32::from_black_alpha(60), Stroke::NONE));
                }
            }
            if selected {
                painter.rect_stroke(rr, 4, Stroke::new(2.0f32, p.text), StrokeKind::Inside);
            }
            tp.text(pos2(rr.min.x.max(area.min.x) + 6.0, rr.center().y), Align2::LEFT_CENTER, tr(e.kind.label()), FontId::proportional(11.5), Color32::WHITE);
            hits.push((rr, Sel::Fx(e.id)));
        }
        // faixa principal
        painter.rect_filled(main_r, 4, p.input);
        let starts = self.p.starts();
        let clips = self.p.main.clone();
        let mut runs: Vec<usize> = Vec::with_capacity(clips.len());
        for i in 0..clips.len() {
            runs.push(if self.p.follows(i) { runs[i - 1] } else { i });
        }
        for (i, (s, c)) in starts.iter().zip(&clips).enumerate() {
            let rr = Rect::from_min_max(pos2(x_of(*s, self), main_r.min.y), pos2(x_of(s + c.len(), self), main_r.max.y));
            if rr.max.x < body.min.x || rr.min.x > body.max.x {
                hits.push((rr, Sel::Clip(c.id)));
                continue;
            }
            let Some(m) = self.p.media(c.media).cloned() else { continue };
            // estreito, sem a folga entre os clipes: de longe só sobrariam elas
            let thin = rr.width() < 12.0;
            let cp = ui.painter_at(if thin { rr.intersect(area) } else { rr.intersect(area).shrink(1.0) });
            cp.rect_filled(rr, if thin { 0 } else { 4 }, Color32::from_rgb(0x2A, 0x3D, 0x55));
            let wave_h = 32.0;
            let thumb_h = rr.height() - wave_h;
            // miniaturas
            match m.kind {
                MediaKind::Image => {
                    if let Some(tex) = self.image_tex(&ctx, &m) {
                        let s = tex.size_vec2();
                        let tw = thumb_h * s.x / s.y.max(1.0);
                        let mut x = rr.min.x.max(body.min.x - tw);
                        while x < rr.max.x.min(body.max.x) {
                            cp.image(tex.id(), Rect::from_min_size(pos2(x, rr.min.y), vec2(tw, thumb_h)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                            x += tw;
                        }
                    }
                }
                _ => {
                    let mut missing = false;
                    let tw = thumb_h * m.w.max(1) as f32 / m.h.max(1) as f32;
                    // só dividido: as miniaturas seguem as do clipe anterior, sem recomeçar em cada corte
                    let x0 = x_of(starts[runs[i]], self);
                    let first = ((body.min.x.max(rr.min.x) - x0) / tw).floor().max(0.0);
                    let mut x = x0 + first * tw;
                    while x < rr.max.x.min(body.max.x) {
                        let t = c.src_at((x + tw / 2.0 - rr.min.x) as f64 / self.pps).clamp(0.0, (m.dur - 0.01).max(0.0));
                        if let Some(tex) = self.strip_tex(&ctx, m.id, &m.path, t) {
                            cp.image(tex.id(), Rect::from_min_size(pos2(x, rr.min.y), vec2(tw, thumb_h)), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                        } else {
                            missing = true;
                        }
                        x += tw;
                    }
                    if missing && rr.width() > 140.0 {
                        cp.text(pos2(rr.max.x.min(body.max.x) - 8.0, rr.min.y + thumb_h / 2.0), Align2::RIGHT_CENTER, tr("preparando miniaturas…"), FontId::proportional(11.0), Color32::from_gray(170));
                    }
                }
            }
            // onda do som
            let wr = Rect::from_min_max(pos2(rr.min.x, rr.max.y - wave_h), rr.max);
            cp.rect_filled(wr, 0, Color32::from_rgb(0x1A, 0x26, 0x38));
            if m.audio && !c.mute {
                if let Some(w) = vmedia::wave(&m.path) {
                    let at = |x: f32| ((x - rr.min.x) as f64 / self.pps).clamp(0.0, c.len());
                    // nas transições o som de um some enquanto o do outro entra
                    let (tin, tout) = (self.p.trans_len(i), if i + 1 < clips.len() { self.p.trans_len(i + 1) } else { 0.0 });
                    draw_wave(&cp, Rect::from_min_max(wr.min + vec2(0.0, 3.0), wr.max - vec2(0.0, 1.0)), &w, |x| c.src_at(at(x)), c.speed / self.pps, |x| faded(c.volume, c.fade_in.max(tin), c.fade_out.max(tout), c.len(), at(x)), Color32::from_rgb(0x7F, 0xAE, 0xE6), body);
                }
            }
            let selected = picked.contains(&Sel::Clip(c.id));
            if selected {
                cp.rect_filled(rr, if thin { 0 } else { 4 }, p.accent.gamma_multiply(0.2));
            }
            if selected && rr.width() < 16.0 {
                // estreito: a borda inteira cobriria o clipe
                for y in [rr.min.y + 1.25, rr.max.y - 1.25] {
                    cp.line_segment([pos2(rr.min.x, y), pos2(rr.max.x, y)], Stroke::new(2.5f32, p.text));
                }
            } else if selected || !thin {
                cp.rect_stroke(rr, if thin { 0 } else { 4 }, Stroke::new(if selected { 2.5f32 } else { 1.0 }, if selected { p.text } else { Color32::from_gray(20) }), StrokeKind::Inside);
            } else if rr.width() > 3.0 {
                cp.line_segment([rr.left_top(), rr.left_bottom()], Stroke::new(1.0f32, Color32::from_black_alpha((rr.width() * 14.0) as u8)));
            }
            // transição: a sobreposição dos dois clipes, com a faixa que se estica pelas pontas
            if c.transition.is_some() && i > 0 {
                let over = Rect::from_min_max(rr.min, pos2(x_of(s + self.p.trans_len(i), self), rr.max.y));
                cp.rect_filled(over, 0, p.accent.gamma_multiply(0.30));
                let bar = Rect::from_min_max(over.min, pos2(over.max.x, rr.min.y + 11.0));
                cp.rect_filled(bar, 2, p.accent);
                if bar.width() > 26.0 {
                    for x in [bar.min.x + 4.0, bar.max.x - 4.0] {
                        cp.line_segment([pos2(x, bar.min.y + 3.0), pos2(x, bar.max.y - 3.0)], Stroke::new(1.5f32, Color32::WHITE));
                    }
                }
                tbars.push((bar, c.id));
            }
            // pontos da animação
            for kk in c.keys.iter().filter(|_| c.animated()) {
                let x = x_of(s + kk.t, self);
                let y = rr.max.y - 9.0;
                let d = vec![pos2(x, y - 5.5), pos2(x + 5.5, y), pos2(x, y + 5.5), pos2(x - 5.5, y)];
                cp.add(egui::Shape::convex_polygon(d, Color32::from_rgb(0xFA, 0xC7, 0x75), Stroke::new(1.0f32, Color32::BLACK)));
            }
            hits.push((rr, Sel::Clip(c.id)));
        }
        // áudio
        let audio = self.p.audio.clone();
        for a in &audio {
            let ar = slide("som", a.id, audio_rect(a.lane));
            let rr = Rect::from_min_max(pos2(x_of(a.start, self), ar.min.y), pos2(x_of(a.end(), self), ar.max.y));
            if rr.max.x < body.min.x || rr.min.x > body.max.x {
                continue;
            }
            let cp = ui.painter_at(rr.intersect(area));
            cp.rect_filled(rr, 4, Color32::from_rgb(0x12, 0x45, 0x39));
            if let Some(m) = self.p.media(a.media) {
                if let Some(w) = vmedia::wave(&m.path) {
                    let at = |x: f32| ((x - rr.min.x) as f64 / self.pps).clamp(0.0, a.len());
                    draw_wave(&cp, Rect::from_min_max(rr.min + vec2(0.0, 13.0), rr.max - vec2(0.0, 1.0)), &w, |x| a.src_in + at(x), 1.0 / self.pps, |x| faded(a.volume, a.fade_in, a.fade_out, a.len(), at(x)), Color32::from_rgb(0x6F, 0xCF, 0xAE), body);
                }
                cp.text(pos2(rr.min.x.max(area.min.x) + 6.0, rr.min.y + 2.0), Align2::LEFT_TOP, format!("{}{}", m.name(), if a.duck { "  ↓" } else { "" }), FontId::proportional(11.0), Color32::WHITE);
            }
            let selected = picked.contains(&Sel::Audio(a.id));
            cp.rect_stroke(rr, 4, Stroke::new(if selected { 2.0f32 } else { 1.0 }, if selected { p.text } else { Color32::from_gray(20) }), StrokeKind::Inside);
            hits.push((rr, Sel::Audio(a.id)));
        }
        // batidas: um ponto na onda de quem toca e, com espaço, um risco leve no vídeo, onde o corte vai
        if !self.p.beats.is_empty() {
            let gold = Color32::from_rgb(0xFF, 0xD2, 0x4A);
            let (t0, t1) = (self.scroll, self.scroll + visible);
            let mut rows: Vec<(u64, f32, f32, f32)> = audio.iter().map(|a| (a.media, audio_rect(a.lane).max.y - 5.0, x_of(a.start, self), x_of(a.end(), self))).collect();
            rows.extend(starts.iter().zip(&clips).filter(|(_, c)| !c.mute).map(|(s, c)| (c.media, main_r.max.y - 5.0, x_of(*s, self), x_of(s + c.len(), self))));
            let medias: Vec<u64> = self.p.beats.iter().map(|b| b.media).collect();
            for m in medias {
                let marks: Vec<(f64, bool)> = self.p.beat_marks(Some(m)).into_iter().filter(|x| x.0 >= t0 && x.0 <= t1).collect();
                let gap = marks.windows(2).map(|w| (w[1].0 - w[0].0) * self.pps).fold(f64::MAX, f64::min);
                let external = audio.iter().any(|a| a.media == m);
                for (t, strong) in marks {
                    // de longe, só os tempos fortes (e de mais longe, nada)
                    if gap < 5.0 && (!strong || gap < 1.6) {
                        continue;
                    }
                    let x = x_of(t, self);
                    if external && gap >= 9.0 {
                        painter.line_segment([pos2(x, main_r.min.y), pos2(x, main_r.max.y)], Stroke::new(1.0f32, gold.gamma_multiply(if strong { 0.5 } else { 0.22 })));
                    }
                    for (_, y, ..) in rows.iter().filter(|r| r.0 == m && x >= r.2 - 1.0 && x <= r.3 + 1.0) {
                        painter.circle(pos2(x, *y), if strong { 3.2 } else { 2.0 }, gold, Stroke::new(1.0f32, Color32::from_black_alpha(150)));
                    }
                }
            }
        }
        // botão de transição em cada corte; com pouco espaço entre os cortes ele encolhe, e depois some
        for i in 1..clips.len() {
            let mid = |i: usize| x_of(starts[i] + self.p.trans_len(i) / 2.0, self);
            let x = mid(i);
            if x < body.min.x - 14.0 || x > body.max.x + 14.0 {
                continue;
            }
            let before = if i > 1 { x - mid(i - 1) } else { f32::MAX };
            let after = if i + 1 < clips.len() { mid(i + 1) - x } else { f32::MAX };
            let room = before.min(after);
            if room < 14.0 {
                continue;
            }
            let on = clips[i].transition.is_some();
            let selected = self.sel == Sel::Cut(clips[i].id);
            let big = room >= 40.0;
            let b = Rect::from_center_size(pos2(x, main_r.min.y + 25.0), if big { vec2(26.0, 20.0) } else { vec2(10.0, 14.0) });
            let hot = hover.is_some_and(|h| b.expand(2.0).contains(h));
            // cortes perto demais: os botões cobririam as miniaturas, e só aparecem com o mouse em cima (ou em uso)
            if room < 72.0 && !on && !selected && !hot {
                continue;
            }
            let fill = if on { p.accent } else if hot { Color32::from_gray(70) } else { Color32::from_gray(28) };
            painter.rect_filled(b, 4, fill);
            painter.rect_stroke(b, 4, Stroke::new(if selected { 2.0f32 } else { 1.0 }, if selected || hot { Color32::WHITE } else { Color32::from_white_alpha(110) }), StrokeKind::Outside);
            if big {
                crate::ico::text(&painter, b.center(), Align2::CENTER_CENTER, "transicoes", 14.0, Color32::WHITE);
            }
            cuts.push((b.expand(2.0), clips[i].id));
        }
        // agulha
        let px = x_of(self.player.t, self);
        if px >= body.min.x && px <= body.max.x {
            wide.line_segment([pos2(px, ruler.min.y), pos2(px, body.max.y)], Stroke::new(2.0f32, p.action));
            let tri = vec![pos2(px - 6.0, ruler.min.y), pos2(px + 6.0, ruler.min.y), pos2(px, ruler.min.y + 9.0)];
            wide.add(egui::Shape::convex_polygon(tri, p.action, Stroke::NONE));
        }
        // onde o ímã grudou
        if let Some(x) = self.snapped.map(|t| x_of(t, self)) {
            wide.line_segment([pos2(x, ruler.max.y), pos2(x, body.max.y)], Stroke::new(1.0f32, Color32::from_rgb(0xFF, 0xD2, 0x4A)));
        }
        // arrastos
        let snap_px = 8.0;
        let snap = |t: f64, s: &Self, except: Option<u64>| -> f64 {
            if !s.magnet {
                return t;
            }
            let mut best = t;
            let mut bd = snap_px as f64 / s.pps;
            for q in s.p.snap_points(except).into_iter().chain([s.player.t]).chain(s.beat_snaps()) {
                if (q - t).abs() < bd {
                    bd = (q - t).abs();
                    best = q;
                }
            }
            best
        };
        // quanto da ponta serve para aparar (num clipe curto, menos, para sobrar o meio)
        let edge_of = |rr: &Rect| 9.0f32.min(rr.width() / 4.0).max(3.0);
        let at_edge = |rr: &Rect, q: Pos2| {
            let e = edge_of(rr);
            ((q.x - rr.min.x).abs() < e, (q.x - rr.max.x).abs() < e)
        };
        // o que está sob o ponto: a ponta do que o contém, senão uma ponta logo ao lado, senão o corpo
        let pick = |q: Pos2| -> Option<(Rect, Sel)> {
            let trimmable = |s: &Sel| matches!(s, Sel::Clip(_) | Sel::Item(_) | Sel::Audio(_) | Sel::Fx(_));
            let edge = |rr: &Rect| at_edge(rr, q).0 || at_edge(rr, q).1;
            let inside = hits.iter().rev().find(|(rr, _)| rr.contains(q));
            inside
                .filter(|(rr, s)| !trimmable(s) || edge(rr))
                .or_else(|| hits.iter().rev().find(|(rr, s)| inside.is_none() && trimmable(s) && rr.expand2(vec2(edge_of(rr), 0.0)).contains(q) && edge(rr)))
                .or(inside)
                .copied()
        };
        // um ponto da animação sob o ponteiro: (clipe, ponto, tempo na linha)
        let key_under = |q: Pos2, s: &Self| -> Option<(u64, usize, f64)> {
            if (q.y - (main_r.max.y - 9.0)).abs() > 8.0 {
                return None;
            }
            let found = s.p.starts().iter().zip(&s.p.main).filter(|(_, c)| c.animated()).find_map(|(st, c)| c.keys.iter().position(|k| (x_of(st + k.t, s) - q.x).abs() < 7.0).map(|k| (c.id, k, st + c.keys[k].t)));
            found
        };
        // a ponta de uma transição: (clipe, esquerda)
        let trans_under = |q: Pos2| tbars.iter().find(|(b, _)| b.expand2(vec2(3.0, 0.0)).contains(q)).map(|(b, id)| (*id, q.x < b.center().x));
        let cut_under = |q: Pos2| cuts.iter().find(|(b, _)| b.contains(q)).map(|(_, id)| *id);
        // cursor e alças nas pontas
        if let Some(h) = hover.filter(|_| self.drag.is_none()) {
            let tip = |text: String| {
                egui::show_tooltip_at_pointer(&ctx, ui.layer_id(), ui.id().with("dica_linha"), |ui| ui.label(text));
            };
            if ruler.contains(h) {
                ctx.set_cursor_icon(CursorIcon::Default);
            } else if let Some(id) = cut_under(h) {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
                let kind = self.p.main.iter().find(|c| c.id == id).and_then(|c| c.transition).map(|t| t.kind.label());
                tip(tr(kind.unwrap_or("Pôr uma transição neste corte")));
            } else if trans_under(h).is_some() {
                ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
            } else if key_under(h, self).is_some() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            } else if let Some((rr, s)) = pick(h) {
                let (near_l, near_r) = at_edge(&rr, h);
                if let Sel::Marker(id) = s {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                    if let Some(m) = self.p.markers.iter().find(|m| m.id == id) {
                        tip(format!("{}  {}", fmt(m.t), m.name));
                    }
                } else if near_l || near_r {
                    ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
                    let x = if near_l { rr.min.x + 2.0 } else { rr.max.x - 2.0 };
                    painter.rect_filled(Rect::from_center_size(pos2(x, rr.center().y), vec2(4.0, rr.height() - 6.0)), 2, Color32::WHITE);
                }
            }
        }
        if resp.drag_started() {
            // o ponto onde o clique começou: o arraste só é reconhecido depois de o mouse andar alguns pixels
            let q = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos()).unwrap_or_default();
            let hit = pick(q);
            let t = t_of(q.x, self);
            let more = ui.input(|i| i.modifiers.command || i.modifiers.shift);
            let picked = self.picked();
            self.drag = Some(Drag::Seek);
            if !resp.dragged_by(egui::PointerButton::Primary) {
                self.drag = Some(Drag::Nada);
            } else if ruler.contains(q) {
                let t = self.needle_to(t, dur);
                self.player.seek(t);
            } else if !more && widgets::touch() && hit.is_none() && q.y > marks.max.y && cut_under(q).is_none() && trans_under(q).is_none() {
                self.drag = Some(Drag::Scroll);
            } else if more || (hit.is_none() && q.y > marks.max.y && cut_under(q).is_none() && trans_under(q).is_none()) {
                // no vazio (ou em qualquer lugar, com Ctrl ou Shift): um quadro que escolhe o que tocar
                self.drag_sel = if more { picked } else { Vec::new() };
                self.drag = Some(Drag::Box { t, y: q.y + self.vscroll });
            } else if cut_under(q).is_some() {
                self.drag = Some(Drag::Nada);
            } else if let Some((id, left)) = trans_under(q) {
                let d = self.p.main.iter().find(|c| c.id == id).and_then(|c| c.transition).map(|t| t.dur).unwrap_or(0.5);
                let d = self.p.main.iter().position(|c| c.id == id).map(|i| self.p.trans_len(i)).unwrap_or(d);
                self.snap();
                self.sel = Sel::Cut(id);
                self.drag = Some(Drag::Trans { id, left, t0: t, dur: d });
            } else if let Some((id, k, _)) = key_under(q, self) {
                self.snap();
                self.sel = Sel::Clip(id);
                self.drag = Some(Drag::KeyMove { clip: id, idx: k });
            } else if let Some((rr, s)) = hit {
                let (at_left, at_right) = at_edge(&rr, q);
                // um dos vários escolhidos, pelo meio: vão todos; pela ponta, ou outro qualquer: só ele
                let together = picked.len() > 1 && picked.contains(&s) && !at_left && !at_right;
                if !together {
                    self.only(s);
                }
                if together {
                    self.drag_from = picked.iter().filter_map(|x| Some((*x, self.span(*x)?.0))).collect();
                    let mut rest = self.p.clone();
                    rest.items.retain(|x| !picked.contains(&Sel::Item(x.id)));
                    rest.audio.retain(|x| !picked.contains(&Sel::Audio(x.id)));
                    rest.effects.retain(|x| !picked.contains(&Sel::Fx(x.id)));
                    self.drag_snaps = rest.snap_points(None);
                }
                match s {
                    Sel::Clip(id) => {
                        self.snap();
                        self.drag = Some(match (at_left, at_right) {
                            (true, _) => Drag::ClipTrim { id, left: true, acc: 0.0 },
                            (_, true) => Drag::ClipTrim { id, left: false, acc: 0.0 },
                            _ => Drag::ClipMove { id },
                        });
                    }
                    Sel::Item(id) | Sel::Audio(id) | Sel::Fx(id) => {
                        let track = match s {
                            Sel::Audio(_) => Track::Audio,
                            Sel::Fx(_) => Track::Fx,
                            _ => Track::Item,
                        };
                        let start = self.block(id, track).0;
                        self.snap();
                        self.drag = Some(if together { Drag::GroupMove { s, grab: t - start } } else if at_left || at_right { Drag::ItemTrim { id, left: at_left, track } } else { Drag::ItemMove { id, grab: t - start, track } });
                    }
                    Sel::Marker(id) => {
                        let mt = self.p.markers.iter().find(|m| m.id == id).map(|m| m.t).unwrap_or(0.0);
                        self.snap();
                        self.sel = s;
                        self.drag = Some(Drag::MarkerMove { id, grab: t - mt });
                    }
                    Sel::Nada | Sel::Cut(_) => {}
                }
            } else {
                let t = self.needle_to(t, dur);
                self.player.seek(t);
            }
        }
        if resp.dragged() {
            if let Some(q) = resp.interact_pointer_pos() {
                let t = t_of(q.x, self);
                match self.drag {
                    Some(Drag::Seek) => {
                        let t = self.needle_to(t, dur);
                        self.player.seek(t);
                    }
                    Some(Drag::GroupMove { s, grab }) => {
                        let from = self.drag_from.iter().find(|x| x.0 == s).map(|x| x.1).unwrap_or(0.0);
                        let len = self.span(s).map(|x| x.1 - x.0).unwrap_or(0.0);
                        let free = t - grab;
                        // gruda pelo começo ou pelo fim do que está na mão
                        let near = if self.magnet { self.drag_snaps.iter().copied().chain([self.player.t]).chain(self.beat_snaps()).flat_map(|q| [(q, q), (q - len, q)]).filter(|x| (x.0 - free).abs() * self.pps < snap_px as f64).min_by(|a, b| (a.0 - free).abs().total_cmp(&(b.0 - free).abs())) } else { None };
                        self.snapped = near.map(|x| x.1);
                        // os clipes da faixa principal ficam: ela não tem vazios
                        let loose: Vec<(Sel, f64)> = self.drag_from.iter().copied().filter(|x| !matches!(x.0, Sel::Clip(_))).collect();
                        let first = loose.iter().map(|x| x.1).fold(f64::MAX, f64::min);
                        let d = (near.map_or(free, |x| x.0) - from).max(-first);
                        for (x, st) in loose {
                            self.set_start(x, st + d);
                        }
                    }
                    Some(Drag::Scroll) => {
                        let d = resp.drag_delta();
                        self.scroll = (self.scroll - d.x as f64 / self.pps).clamp(0.0, (dur * 1.05 - visible).max(0.0));
                        self.vscroll = (self.vscroll - d.y).clamp(0.0, max_v);
                    }
                    Some(Drag::Box { t: t0, y }) => {
                        // encostou na borda: a linha do tempo anda
                        let push = (q.x - body.max.x + 16.0).max(0.0) - (body.min.x + 16.0 - q.x).max(0.0);
                        if push != 0.0 {
                            self.scroll = (self.scroll + (push.clamp(-30.0, 30.0) * 0.5) as f64 / self.pps).clamp(0.0, (dur * 1.05 - visible).max(0.0));
                            ctx.request_repaint();
                        }
                        let t = t_of(q.x.clamp(body.min.x, body.max.x), self);
                        let bx = Rect::from_two_pos(pos2(x_of(t0, self), y - self.vscroll), pos2(x_of(t, self), q.y));
                        let touch = |rr: Rect, a: f64, b: f64| a < t0.max(t) && b > t0.min(t) && rr.max.y > bx.min.y && rr.min.y < bx.max.y;
                        let mut v = self.drag_sel.clone();
                        v.extend(starts.iter().zip(&self.p.main).filter(|(s, c)| touch(main_r, **s, **s + c.len())).map(|(_, c)| Sel::Clip(c.id)));
                        v.extend(self.p.items.iter().filter(|x| touch(lane_rect(x.lane), x.start, x.end())).map(|x| Sel::Item(x.id)));
                        v.extend(self.p.audio.iter().filter(|x| touch(audio_rect(x.lane), x.start, x.end())).map(|x| Sel::Audio(x.id)));
                        v.extend(self.p.effects.iter().filter(|x| touch(fx_rect(x.kind.is_sound(), x.lane), x.start, x.end())).map(|x| Sel::Fx(x.id)));
                        self.choose(v);
                        painter.rect_filled(bx, 2, p.accent.gamma_multiply(0.15));
                        painter.rect_stroke(bx, 2, Stroke::new(1.0f32, p.accent), StrokeKind::Inside);
                    }
                    Some(Drag::Trans { id, left, t0, dur }) => {
                        // a ponta esquerda puxa o clipe de baixo para trás; a direita aumenta para o outro lado
                        if let Some(i) = self.p.main.iter().position(|c| c.id == id) {
                            let max = (self.p.main[i].len().min(self.p.main[i - 1].len()) / 2.0).min(2.0).max(0.1);
                            let d = if left { dur - (t - t0) } else { dur + (t - t0) }.clamp(0.1, max);
                            if let Some(tr) = self.p.main[i].transition {
                                self.p.set_transition(i, Some(Transition { dur: d, ..tr }));
                                self.trans_dur = d;
                            }
                        }
                    }
                    Some(Drag::ClipTrim { id, left, acc }) => {
                        if let Some(i) = self.p.main.iter().position(|c| c.id == id) {
                            let s0 = self.p.starts()[i];
                            let target = snap(t, self, Some(id));
                            self.snapped = (target != t).then_some(target);
                            let src_max = self.p.media(self.p.main[i].media).map(|m| if m.kind == MediaKind::Image { 0.0 } else { m.dur }).unwrap_or(0.0);
                            if left {
                                // a ponta esquerda não sai do lugar (o conteúdo é que anda): `acc` é o quanto já foi aparado
                                let inc = (target - s0) - acc;
                                if inc.abs() > 1e-4 {
                                    let (before, speed) = (self.p.main[i].src_in, self.p.main[i].speed);
                                    self.p.trim_clip(id, true, inc, src_max);
                                    let applied = (self.p.main[i].src_in - before) / speed;
                                    self.drag = Some(Drag::ClipTrim { id, left, acc: acc + applied });
                                }
                            } else {
                                let delta = target - (s0 + self.p.main[i].len());
                                if delta.abs() > 1e-4 {
                                    self.p.trim_clip(id, false, delta, src_max);
                                }
                            }
                        }
                    }
                    Some(Drag::ClipMove { .. }) => {
                        let idx = self.p.insert_index(t);
                        let st = self.p.starts();
                        let x = st.get(idx).map(|s| x_of(*s, self)).unwrap_or_else(|| x_of(self.p.main_end(), self));
                        painter.line_segment([pos2(x, main_r.min.y - 4.0), pos2(x, main_r.max.y + 4.0)], Stroke::new(3.0f32, p.accent));
                    }
                    Some(Drag::ItemMove { id, grab, track }) => {
                        let mut ns = snap((t - grab).max(0.0), self, Some(id));
                        let len = self.block(id, track).1;
                        // o fim também gruda
                        let ne = snap(ns + len, self, Some(id));
                        let free = (t - grab).max(0.0);
                        self.snapped = (ns != free).then_some(ns);
                        if (ne - (ns + len)).abs() > 1e-6 && (ns - free).abs() < 1e-6 {
                            self.snapped = Some(ne);
                            ns = ne - len;
                        }
                        if track == Track::Fx {
                            let sound = self.p.effects.iter().any(|e| e.id == id && e.kind.is_sound());
                            let lanes = fx_more + if sound { sfx_used } else { fx_used };
                            let lane = (0..lanes).find(|l| fx_rect(sound, *l).expand2(vec2(0.0, 2.0)).y_range().contains(q.y));
                            if let Some(e) = self.p.effects.iter_mut().find(|e| e.id == id) {
                                e.start = ns.max(0.0);
                                if let Some(l) = lane {
                                    e.lane = l;
                                }
                            }
                        } else if track == Track::Audio {
                            let lane = (0..audio_lanes).find(|l| audio_rect(*l).expand2(vec2(0.0, 2.0)).y_range().contains(q.y));
                            if let Some(a) = self.p.audio.iter_mut().find(|a| a.id == id) {
                                a.start = ns.max(0.0);
                                if let Some(l) = lane {
                                    a.lane = l;
                                }
                            }
                        } else {
                            let lane = (0..item_lanes).find(|l| lane_rect(*l).expand2(vec2(0.0, 2.0)).y_range().contains(q.y));
                            if let Some(a) = self.p.items.iter_mut().find(|a| a.id == id) {
                                a.start = ns.max(0.0);
                                if let Some(l) = lane {
                                    a.lane = l;
                                }
                            }
                        }
                    }
                    Some(Drag::ItemTrim { id, left, track }) => {
                        let tt = snap(t, self, Some(id)).max(0.0);
                        self.snapped = (tt != t).then_some(tt);
                        if track == Track::Fx {
                            if let Some(e) = self.p.effects.iter_mut().find(|e| e.id == id) {
                                if left {
                                    let d = (tt - e.start).min(e.dur - 0.1);
                                    e.start += d;
                                    e.dur -= d;
                                } else {
                                    e.dur = (tt - e.start).max(0.1);
                                }
                            }
                        } else if track == Track::Audio {
                            let max = self.p.audio.iter().find(|a| a.id == id).and_then(|a| self.p.media(a.media)).map(|m| if m.dur > 0.0 { m.dur } else { f64::MAX }).unwrap_or(f64::MAX);
                            if let Some(a) = self.p.audio.iter_mut().find(|a| a.id == id) {
                                if left {
                                    let d = (tt - a.start).clamp(-a.src_in, a.len() - 0.1);
                                    a.start += d;
                                    a.src_in += d;
                                } else {
                                    a.src_out = (a.src_in + (tt - a.start)).clamp(a.src_in + 0.1, max.max(a.src_in + 0.1));
                                }
                            }
                        } else if let Some(a) = self.p.items.iter_mut().find(|a| a.id == id) {
                            if left {
                                let d = (tt - a.start).min(a.dur - 0.1);
                                let d = match &mut a.visual {
                                    Visual::Video { src_in, .. } => {
                                        let d = d.max(-*src_in);
                                        *src_in += d;
                                        d
                                    }
                                    _ => d,
                                };
                                a.start += d;
                                a.dur -= d;
                            } else {
                                a.dur = (tt - a.start).max(0.1);
                            }
                        }
                    }
                    Some(Drag::KeyMove { clip, idx }) => {
                        if let Some(i) = self.p.main.iter().position(|c| c.id == clip) {
                            let s0 = self.p.starts()[i];
                            let len = self.p.main[i].len();
                            let tt = snap(t, self, None);
                            if let Some(k) = self.p.main[i].keys.get_mut(idx) {
                                k.t = (tt - s0).clamp(0.0, len);
                            }
                        }
                    }
                    Some(Drag::MarkerMove { id, grab }) => {
                        let nt = snap((t - grab).max(0.0), self, Some(id));
                        self.snapped = (nt != (t - grab).max(0.0)).then_some(nt);
                        if let Some(m) = self.p.markers.iter_mut().find(|m| m.id == id) {
                            let len = m.end.map(|e| e - m.t);
                            m.t = nt;
                            m.end = len.map(|l| nt + l);
                        }
                    }
                    _ => {}
                }
            }
        }
        if resp.drag_stopped() {
            if let (Some(Drag::ClipMove { id }), Some(q)) = (self.drag, resp.interact_pointer_pos()) {
                let mut idx = self.p.insert_index(t_of(q.x, self));
                let picked = self.picked();
                if picked.len() > 1 {
                    let ids: Vec<u64> = self.p.main.iter().map(|c| c.id).filter(|id| picked.contains(&Sel::Clip(*id))).collect();
                    let lead = Sel::Clip(id);
                    let before = self.span(lead).map_or(0.0, |x| x.0);
                    if self.p.move_clips(&ids, idx) {
                        // os blocos escolhidos junto acompanham o clipe que estava na mão
                        let d = self.span(lead).map_or(0.0, |x| x.0) - before;
                        for (x, st) in self.drag_from.clone() {
                            self.set_start(x, st + d);
                        }
                        self.p.settle_fx(0);
                    }
                } else if let Some(cur) = self.p.main.iter().position(|c| c.id == id) {
                    if idx > cur {
                        idx -= 1;
                    }
                    if idx != cur {
                        self.p.move_clip(id, idx);
                    }
                }
            }
            if let Some(Drag::KeyMove { clip, .. }) = self.drag {
                if let Some(c) = self.p.main.iter_mut().find(|c| c.id == clip) {
                    c.keys.sort_by(|a, b| a.t.total_cmp(&b.t));
                }
            }
            if let Some(Drag::GroupMove { .. } | Drag::ItemMove { track: Track::Fx, .. } | Drag::ItemTrim { track: Track::Fx, .. }) = self.drag {
                self.p.settle_fx(match self.sel {
                    Sel::Fx(id) => id,
                    _ => 0,
                });
            }
            self.drag = None;
        }
        // um clique escolhe e não mexe na agulha; ela anda pela régua, pelo vazio, pelos marcadores e pelos pontos
        if resp.clicked() {
            let q = resp.interact_pointer_pos().unwrap_or_default();
            let t = t_of(q.x, self);
            let m = ui.input(|i| i.modifiers);
            if ruler.contains(q) {
                let t = self.needle_to(t, dur);
                self.player.seek(t);
            } else if m.command || m.shift {
                if let Some((_, s)) = hits.iter().rev().find(|(rr, s)| rr.contains(q) && !matches!(s, Sel::Marker(_))) {
                    self.pick_more(*s, m.shift);
                }
            } else if let Some(id) = cut_under(q).or_else(|| trans_under(q).map(|x| x.0)) {
                self.sel = Sel::Cut(id);
                self.drawer = Some(Drawer::Transicoes);
            } else if let Some((id, _, at)) = key_under(q, self) {
                self.sel = Sel::Clip(id);
                self.clip_tab = ClipTab::Video;
                self.player.seek(at);
            } else {
                match hits.iter().rev().find(|(rr, _)| rr.contains(q)) {
                    Some((_, Sel::Marker(id))) => {
                        self.sel = Sel::Marker(*id);
                        if let Some(m) = self.p.markers.iter().find(|m| m.id == *id) {
                            self.player.seek(m.t);
                        }
                    }
                    Some((_, s)) => self.only(*s),
                    None => {
                        self.only(Sel::Nada);
                        let t = self.needle_to(t, dur);
                        self.player.seek(t);
                    }
                }
            }
        }
        if resp.double_clicked() {
            let q = resp.interact_pointer_pos().unwrap_or_default();
            if let Some((_, Sel::Marker(id))) = hits.iter().rev().find(|(rr, _)| rr.contains(q) && !ruler.contains(q)) {
                let name = self.p.markers.iter().find(|m| m.id == *id).map(|m| m.name.clone()).unwrap_or_default();
                self.rename = Some((*id, name, false));
            }
        }
        // menu do botão direito: do que está embaixo do ponteiro
        if resp.secondary_clicked() {
            let q = resp.interact_pointer_pos().or(hover).unwrap_or_default();
            self.menu_on = cut_under(q).map(Sel::Cut).or_else(|| hits.iter().rev().find(|(rr, _)| rr.contains(q) && !ruler.contains(q)).map(|h| h.1)).unwrap_or(Sel::Nada);
            // num dos vários escolhidos, o menu vale para todos
            if self.menu_on != Sel::Nada && !self.picked().contains(&self.menu_on) {
                self.sel = self.menu_on;
            }
        }
        resp.context_menu(|ui| {
            let item = |ui: &mut Ui, text: &str, on: bool| {
                let c = ui.add_enabled(on, egui::Button::new(tr(text))).clicked();
                if c {
                    ui.close_menu();
                }
                c
            };
            match self.menu_on {
                Sel::Marker(id) => {
                    let Some(m) = self.p.markers.iter().find(|m| m.id == id).cloned() else { return };
                    if item(ui, "Renomear", true) {
                        self.rename = Some((id, m.name.clone(), false));
                    }
                    if let Some(e) = m.end {
                        if item(ui, "Tocar a região", true) {
                            self.player.seek(m.t);
                            self.player.play(&self.p);
                            self.player.stop_at = Some(e);
                        }
                        if item(ui, "Exportar a região…", true) {
                            self.mark = (Some(m.t), Some(e));
                            self.open_export();
                            if let Some(d) = &mut self.export {
                                d.range = Range::Marcado;
                            }
                        }
                    }
                    if item(ui, "Apagar", true) {
                        self.sel = Sel::Marker(id);
                        self.delete_sel();
                    }
                }
                Sel::Cut(id) => {
                    if item(ui, "Escolher a transição", true) {
                        self.drawer = Some(Drawer::Transicoes);
                    }
                    if item(ui, "Tirar a transição", self.p.main.iter().any(|c| c.id == id && c.transition.is_some())) {
                        self.delete_sel();
                    }
                }
                Sel::Clip(_) | Sel::Item(_) | Sel::Audio(_) | Sel::Fx(_) => {
                    let can = self.can_cut();
                    if item(ui, "Dividir na agulha (S)", can) {
                        self.split_here();
                    }
                    let one = self.picked().len() < 2;
                    if one && item(ui, "Tirar o que vem antes da agulha (Q)", can) {
                        self.cut_side(true);
                    }
                    if one && item(ui, "Tirar o que vem depois da agulha (W)", can) {
                        self.cut_side(false);
                    }
                    ui.separator();
                    if item(ui, "Duplicar (Ctrl+D)", true) {
                        self.duplicate_sel();
                    }
                    if item(ui, "Apagar (Delete)", true) {
                        self.delete_sel();
                    }
                }
                Sel::Nada => {
                    if item(ui, "Marcador na agulha (M)", true) {
                        self.add_marker();
                    }
                    if item(ui, "Região do trecho marcado (I e O)", matches!(self.mark, (Some(a), Some(b)) if b > a)) {
                        self.add_region();
                    }
                    if item(ui, "Ver o projeto inteiro", true) {
                        self.pps = fit_pps;
                        self.scroll = 0.0;
                    }
                }
            }
        });
        // largar um efeito ou uma mídia da gaveta
        if egui::DragAndDrop::has_payload_of_type::<FxKind>(&ctx) {
            if let Some(q) = hover.or(ctx.pointer_latest_pos()).filter(|q| body.contains(*q)) {
                let t = snap(t_of(q.x, self).max(0.0), self, None);
                if let Some(kind) = resp.dnd_release_payload::<FxKind>() {
                    self.add_fx(*kind, t);
                } else if let Some(kind) = resp.dnd_hover_payload::<FxKind>() {
                    // onde o bloco vai ficar
                    let x = x_of(t, self);
                    let lr = fx_rect(kind.is_sound(), 0);
                    let rr = Rect::from_min_max(pos2(x, lr.min.y), pos2(x + (Effect::new(*kind, 0.0).dur * self.pps) as f32, lr.max.y));
                    painter.rect_filled(rr, 4, p.accent.gamma_multiply(0.35));
                    painter.rect_stroke(rr, 4, Stroke::new(1.5f32, p.accent), StrokeKind::Inside);
                }
            }
        } else if let (Some(mid), Some(q)) = (resp.dnd_release_payload::<u64>(), hover) {
            let t = snap(t_of(q.x, self).max(0.0), self, None);
            let kind = self.p.media(*mid).map(|m| m.kind);
            self.snap();
            match kind {
                Some(MediaKind::Audio) => self.add_audio(*mid, t),
                Some(_) if main_r.expand(4.0).contains(q) || self.p.main.is_empty() => {
                    let idx = self.p.insert_index(t);
                    if let Some(id) = self.p.insert_clip(*mid, idx, None, 5.0) {
                        self.sel = Sel::Clip(id);
                    }
                }
                Some(_) => self.add_visual(*mid, t),
                None => {}
            }
        } else if let (Some(_), Some(q)) = (resp.dnd_hover_payload::<u64>(), hover) {
            let x = q.x;
            painter.line_segment([pos2(x, body.min.y), pos2(x, body.max.y)], Stroke::new(2.0f32, p.accent));
        }
        self.rename_marker(&ctx, p, body, |t, s| x_of(t, s), marks);
    }

    /// Começo e duração de um bloco solto.
    fn block(&self, id: u64, track: Track) -> (f64, f64) {
        match track {
            Track::Audio => self.p.audio.iter().find(|a| a.id == id).map(|a| (a.start, a.len())),
            Track::Item => self.p.items.iter().find(|a| a.id == id).map(|a| (a.start, a.dur)),
            Track::Fx => self.p.effects.iter().find(|a| a.id == id).map(|a| (a.start, a.dur)),
        }
        .unwrap_or_default()
    }

    /// Muda o zoom da linha do tempo com a agulha (ou o meio, se ela estiver fora da vista) parada no lugar.
    fn zoom_timeline(&mut self, pps: f64, min: f64) {
        let w = self.tl_w as f64;
        let visible = w / self.pps;
        let keep = if self.player.t >= self.scroll && self.player.t <= self.scroll + visible { self.player.t } else { self.scroll + visible / 2.0 };
        let frac = (keep - self.scroll) * self.pps / w;
        self.pps = pps.clamp(min, 2000.0);
        self.scroll = (keep - frac * w / self.pps).max(0.0);
    }

    /// Barra de ferramentas da linha do tempo: só ícones, com o nome e o atalho ao passar o mouse.
    fn timeline_bar(&mut self, ui: &mut Ui, p: &Palette, r: Rect, fit_pps: f64, max_pps: f64) {
        // estreita (celular): os botões rolam de lado e o zoom fica só na pinça e no "ver tudo"
        let narrow = r.width() < 600.0;
        widgets::ws_at(ui, r.shrink2(vec2(6.0, 3.0)), |ui| {
            let scroll = egui::ScrollArea::horizontal().id_salt("barra_linha_tempo").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).enable_scrolling(narrow);
            scroll.show(ui, |ui| ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let sep = |ui: &mut Ui| {
                    let (l, _) = ui.allocate_exact_size(vec2(9.0, 18.0), Sense::hover());
                    ui.painter().line_segment([l.center_top(), l.center_bottom()], Stroke::new(1.0f32, p.border));
                };
                if crate::ico::button(ui, "desfazer", "Desfazer (Ctrl+Z)", self.hist.can_undo()) {
                    self.hist.undo(&mut self.p);
                }
                if crate::ico::button(ui, "refazer", "Refazer (Ctrl+Y)", self.hist.can_redo()) {
                    self.hist.redo(&mut self.p);
                }
                sep(ui);
                let can_cut = self.can_cut();
                if crate::ico::button(ui, "dividir", "Dividir na agulha (S)", can_cut) {
                    self.split_here();
                }
                if crate::ico::button(ui, "cortar_antes", "Tirar o que vem antes da agulha (Q)", can_cut) {
                    self.cut_side(true);
                }
                if crate::ico::button(ui, "cortar_depois", "Tirar o que vem depois da agulha (W)", can_cut) {
                    self.cut_side(false);
                }
                if crate::ico::button(ui, "copiar", "Duplicar (Ctrl+D)", matches!(self.sel, Sel::Clip(_) | Sel::Item(_) | Sel::Audio(_) | Sel::Fx(_))) {
                    self.duplicate_sel();
                }
                let can_del = match self.sel {
                    Sel::Nada => false,
                    Sel::Cut(id) => self.p.main.iter().any(|c| c.id == id && c.transition.is_some()),
                    _ => true,
                };
                if crate::ico::button(ui, "apagar", "Apagar o escolhido (Delete)", can_del) {
                    self.delete_sel();
                }
                sep(ui);
                if crate::ico::button(ui, "marcador", "Marcador na agulha (M)", !self.p.main.is_empty() || !self.p.audio.is_empty()) {
                    self.add_marker();
                }
                if narrow {
                    sep(ui);
                    if crate::ico::toggle(ui, "ima", if self.magnet { "Ímã ligado: a agulha e os clipes grudam em cortes e marcadores (N)" } else { "Ímã desligado (N)" }, self.magnet, p.accent) {
                        self.magnet = !self.magnet;
                    }
                    if crate::ico::button(ui, "caber", "Ver o projeto inteiro", true) {
                        self.pps = fit_pps;
                        self.scroll = 0.0;
                    }
                    return;
                }
                ui.with_layout(widgets::back(Align::Center), |ui| {
                    let min = fit_pps.min(0.5);
                    if crate::ico::button(ui, "caber", "Ver o projeto inteiro", true) {
                        self.pps = fit_pps;
                        self.scroll = 0.0;
                    }
                    if crate::ico::button(ui, "zoom_mais", "Aproximar (+)", true) {
                        self.zoom_timeline(self.pps * 1.5, min);
                    }
                    ui.spacing_mut().slider_width = 120.0;
                    let mut z = self.pps;
                    if ui.add(crate::widgets::Slider::new(&mut z, min..=max_pps).logarithmic(true).show_value(false)).on_hover_text(tr("Zoom da linha do tempo (roda do mouse)")).changed() {
                        self.zoom_timeline(z, min);
                    }
                    if crate::ico::button(ui, "zoom_menos", "Afastar (-)", true) {
                        self.zoom_timeline(self.pps / 1.5, min);
                    }
                    sep(ui);
                    if crate::ico::toggle(ui, "ima", if self.magnet { "Ímã ligado: a agulha e os clipes grudam em cortes e marcadores (N)" } else { "Ímã desligado (N)" }, self.magnet, p.accent) {
                        self.magnet = !self.magnet;
                    }
                });
            }));
        });
    }

    /// Campo para renomear um marcador, em cima dele (dois cliques ou o menu do botão direito).
    fn rename_marker(&mut self, ctx: &egui::Context, p: &Palette, body: Rect, x_of: impl Fn(f64, &Self) -> f32, marks: Rect) {
        let Some((id, mut text, mut focused)) = self.rename.take() else { return };
        let Some(t) = self.p.markers.iter().find(|m| m.id == id).map(|m| m.t) else { return };
        let x = x_of(t, self).clamp(body.min.x, (body.max.x - 190.0).max(body.min.x));
        let mut done = false;
        egui::Area::new(egui::Id::new("renomear_marcador")).order(egui::Order::Foreground).fixed_pos(pos2(x, marks.min.y - 4.0)).show(ctx, |ui| {
            egui::Frame::new().fill(p.card).stroke(Stroke::new(1.0f32, p.accent)).corner_radius(5).inner_margin(3).show(ui, |ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(170.0).frame(false));
                if !focused {
                    r.request_focus();
                    focused = true;
                } else if r.lost_focus() || !r.has_focus() {
                    done = true;
                }
            });
        });
        if !done {
            self.rename = Some((id, text, focused));
        } else if !ctx.input(|i| i.key_pressed(K::Escape)) && self.p.markers.iter().any(|m| m.id == id && m.name != text) {
            self.snap();
            if let Some(m) = self.p.markers.iter_mut().find(|m| m.id == id) {
                m.name = text;
            }
        }
    }

    /// Copia do clipe `i` logo depois dele.
    fn duplicate_clip(&mut self, i: usize) {
        let mut c = self.p.main[i].clone();
        c.id = self.p.new_id();
        c.transition = None;
        let len = c.len();
        let at = self.p.starts()[i] + self.p.main[i].len();
        self.p.main.insert(i + 1, c.clone());
        // o que vinha depois anda junto
        self.p.ripple(at, len);
        self.sel = Sel::Clip(c.id);
    }

    /// O som do clipe vira um trecho numa faixa de áudio (para mover, cortar ou mudar o volume à parte); o clipe fica
    /// sem som.
    fn detach_audio(&mut self, i: usize) {
        let c = self.p.main[i].clone();
        if c.speed != 1.0 {
            self.say(false, "Separe o áudio com a velocidade em 1×.");
            return;
        }
        let start = self.p.starts()[i];
        let lane = self.p.free_lane(start, c.len(), true);
        let id = self.p.new_id();
        self.p.audio.push(AudioClip { id, lane, media: c.media, start, src_in: c.src_in, src_out: c.src_out, volume: c.volume, fade_in: c.fade_in, fade_out: c.fade_out, duck: false });
        self.p.main[i].mute = true;
        self.sel = Sel::Audio(id);
        self.say(true, "✔ Áudio separado numa faixa de áudio.");
    }

    /// Tudo o que está escolhido (o principal, sozinho ou com outros).
    fn picked(&self) -> Vec<Sel> {
        if self.sel == Sel::Nada {
            return Vec::new();
        }
        if self.group.0 != self.sel || self.group.1.len() < 2 {
            return vec![self.sel];
        }
        // o desfazer e as outras ferramentas podem ter tirado algum
        let all: std::collections::HashSet<Sel> = self.everything().into_iter().collect();
        self.group.1.iter().copied().filter(|s| all.contains(s)).collect()
    }

    /// Tudo o que dá para escolher junto, na ordem da linha do tempo de cada faixa.
    fn everything(&self) -> Vec<Sel> {
        let p = &self.p;
        p.main.iter().map(|c| Sel::Clip(c.id)).chain(p.items.iter().map(|c| Sel::Item(c.id))).chain(p.audio.iter().map(|c| Sel::Audio(c.id))).chain(p.effects.iter().map(|c| Sel::Fx(c.id))).collect()
    }

    /// Escolhe vários; o principal continua o mesmo, se ainda estiver entre eles.
    fn choose(&mut self, mut v: Vec<Sel>) {
        let mut seen = std::collections::HashSet::new();
        v.retain(|s| *s != Sel::Nada && seen.insert(*s));
        if !v.contains(&self.sel) {
            self.sel = v.first().copied().unwrap_or(Sel::Nada);
        }
        self.group = (self.sel, v);
    }

    /// Escolhe só um.
    fn only(&mut self, s: Sel) {
        self.sel = s;
        self.group.1.clear();
    }

    /// Começo, fim e faixa de um escolhido.
    fn span(&self, s: Sel) -> Option<(f64, f64, u32)> {
        match s {
            Sel::Clip(id) => self.p.main.iter().position(|c| c.id == id).map(|i| (self.p.starts()[i], self.p.starts()[i] + self.p.main[i].len(), 0)),
            Sel::Item(id) => self.p.items.iter().find(|x| x.id == id).map(|x| (x.start, x.end(), x.lane)),
            Sel::Audio(id) => self.p.audio.iter().find(|x| x.id == id).map(|x| (x.start, x.end(), x.lane)),
            Sel::Fx(id) => self.p.effects.iter().find(|x| x.id == id).map(|x| (x.start, x.end(), x.lane)),
            _ => None,
        }
    }

    fn set_start(&mut self, s: Sel, t: f64) {
        let t = t.max(0.0);
        match s {
            Sel::Item(id) => self.p.items.iter_mut().filter(|x| x.id == id).for_each(|x| x.start = t),
            Sel::Audio(id) => self.p.audio.iter_mut().filter(|x| x.id == id).for_each(|x| x.start = t),
            Sel::Fx(id) => self.p.effects.iter_mut().filter(|x| x.id == id).for_each(|x| x.start = t),
            _ => {}
        }
    }

    /// Ctrl+clique soma ou tira; Shift+clique escolhe tudo do principal até `s` (na mesma faixa, ou nas que há entre as duas).
    fn pick_more(&mut self, s: Sel, range: bool) {
        let mut v = self.picked();
        v.retain(|x| matches!(x, Sel::Clip(_) | Sel::Item(_) | Sel::Audio(_) | Sel::Fx(_)));
        let same = std::mem::discriminant(&s) == std::mem::discriminant(&self.sel);
        match (range, self.span(self.sel), self.span(s)) {
            (true, Some(a), Some(b)) if same => {
                let (t0, t1, l0, l1) = (a.0.min(b.0), a.1.max(b.1), a.2.min(b.2), a.2.max(b.2));
                let sound = |x: Sel| matches!(x, Sel::Fx(id) if self.p.effects.iter().any(|e| e.id == id && e.kind.is_sound()));
                let starts = self.p.starts();
                let clips = starts.iter().zip(&self.p.main).filter(|(st, c)| **st >= t0 - 1e-6 && **st + c.len() <= t1 + 1e-6).map(|(_, c)| Sel::Clip(c.id));
                if matches!(s, Sel::Clip(_)) {
                    v.extend(clips);
                } else {
                    let inside = |x: &Sel| std::mem::discriminant(x) == std::mem::discriminant(&s) && sound(*x) == sound(s) && self.span(*x).is_some_and(|q| q.0 < t1 - 1e-6 && q.1 > t0 + 1e-6 && (l0..=l1).contains(&q.2));
                    v.extend(self.everything().into_iter().filter(inside));
                }
                v.push(s);
            }
            (false, ..) if v.contains(&s) => v.retain(|x| *x != s),
            _ => v.push(s),
        }
        self.choose(v);
    }

    /// Os escolhidos para copiar, com os tempos. Uma transição só vai se o clipe antes dela também for.
    fn copies(&self, list: &[Sel]) -> Vec<(Copied, f64)> {
        let set: std::collections::HashSet<Sel> = list.iter().copied().collect();
        let mut v = Vec::new();
        for (i, (st, c)) in self.p.starts().iter().zip(&self.p.main).enumerate() {
            if set.contains(&Sel::Clip(c.id)) {
                let joined = i > 0 && set.contains(&Sel::Clip(self.p.main[i - 1].id));
                v.push((Copied::Clip(Clip { transition: c.transition.filter(|_| joined), ..c.clone() }), *st));
            }
        }
        v.extend(self.p.items.iter().filter(|x| set.contains(&Sel::Item(x.id))).map(|x| (Copied::Item(x.clone()), x.start)));
        v.extend(self.p.audio.iter().filter(|x| set.contains(&Sel::Audio(x.id))).map(|x| (Copied::Audio(x.clone()), x.start)));
        v.extend(self.p.effects.iter().filter(|x| set.contains(&Sel::Fx(x.id))).map(|x| (Copied::Fx(x.clone()), x.start)));
        v
    }

    /// Põe as cópias: os clipes juntos na posição `idx` da faixa principal (o resto anda), e os blocos soltos à mesma distância
    /// deles que tinham; sem clipes, o primeiro bloco fica em `t`. As cópias ficam escolhidas.
    fn place(&mut self, v: Vec<(Copied, f64)>, idx: usize, t: f64) {
        let first_clip = v.iter().find(|(c, _)| matches!(c, Copied::Clip(_))).map(|x| x.1);
        let base = first_clip.unwrap_or_else(|| v.iter().map(|x| x.1).fold(f64::MAX, f64::min));
        let (mut new, mut at, mut loose) = (Vec::new(), t, Vec::new());
        let end = self.p.main_end();
        let mut k = idx;
        for (c, st) in v {
            match c {
                Copied::Clip(mut c) => {
                    c.id = self.p.new_id();
                    new.push(Sel::Clip(c.id));
                    self.p.main.insert(k, c);
                    k += 1;
                }
                c => loose.push((c, st - base)),
            }
        }
        if k > idx {
            at = self.p.starts()[idx];
            self.p.ripple(at, self.p.main_end() - end);
        }
        for (c, d) in loose {
            let start = (at + d).max(0.0);
            // na mesma faixa de antes, se couber
            match c {
                Copied::Item(mut x) => {
                    (x.id, x.start) = (self.p.new_id(), start);
                    if self.p.items.iter().any(|o| o.lane == x.lane && o.start < x.end() - 1e-6 && o.end() > start + 1e-6) {
                        x.lane = self.p.free_lane(start, x.dur, false);
                    }
                    new.push(Sel::Item(x.id));
                    self.p.items.push(x);
                }
                Copied::Audio(mut x) => {
                    (x.id, x.start) = (self.p.new_id(), start);
                    if self.p.audio.iter().any(|o| o.lane == x.lane && o.start < x.end() - 1e-6 && o.end() > start + 1e-6) {
                        x.lane = self.p.free_lane(start, x.len(), true);
                    }
                    new.push(Sel::Audio(x.id));
                    self.p.audio.push(x);
                }
                Copied::Fx(mut x) => {
                    (x.id, x.start) = (self.p.new_id(), start);
                    x.lane = self.p.free_fx_lane(start, x.dur, x.kind.is_sound());
                    new.push(Sel::Fx(x.id));
                    self.p.effects.push(x);
                }
                _ => {}
            }
        }
        self.sel = Sel::Nada;
        self.choose(new);
    }

    fn copy_sel(&mut self) {
        let list = self.picked();
        if list.len() > 1 {
            self.clip_board = Some(Copied::Many(self.copies(&list)));
            return;
        }
        self.clip_board = match self.sel {
            Sel::Clip(id) => self.p.main.iter().find(|c| c.id == id).cloned().map(Copied::Clip),
            Sel::Item(id) => self.p.items.iter().find(|c| c.id == id).cloned().map(Copied::Item),
            Sel::Audio(id) => self.p.audio.iter().find(|c| c.id == id).cloned().map(Copied::Audio),
            Sel::Fx(id) => self.p.effects.iter().find(|c| c.id == id).cloned().map(Copied::Fx),
            _ => None,
        };
    }

    /// Ctrl+V: o que foi copiado no editor, se houver (o main.rs chama antes de colar arquivos).
    pub fn paste_copied(&mut self) -> bool {
        if self.clip_board.is_none() {
            return false;
        }
        self.paste_clip();
        true
    }

    /// Cola o que foi copiado na agulha (um clipe entra na faixa principal onde a agulha está).
    fn paste_clip(&mut self) {
        let Some(c) = self.clip_board.clone() else { return };
        let t = self.player.t;
        self.snap();
        match c {
            Copied::Many(v) => self.place(v, self.p.insert_index(t), t),
            Copied::Clip(mut c) => {
                c.id = self.p.new_id();
                c.transition = None;
                let idx = self.p.insert_index(t);
                let at = self.p.starts().get(idx).copied().unwrap_or_else(|| self.p.main_end());
                let len = c.len();
                self.sel = Sel::Clip(c.id);
                self.p.main.insert(idx, c);
                self.p.ripple(at, len);
            }
            Copied::Item(mut it) => {
                it.id = self.p.new_id();
                it.start = t;
                it.lane = self.p.free_lane(t, it.dur, false);
                self.sel = Sel::Item(it.id);
                self.p.items.push(it);
            }
            Copied::Fx(mut e) => {
                e.id = self.p.new_id();
                e.start = t;
                e.lane = self.p.free_fx_lane(t, e.dur, e.kind.is_sound());
                self.sel = Sel::Fx(e.id);
                self.p.effects.push(e);
            }
            Copied::Audio(mut a) => {
                a.id = self.p.new_id();
                a.start = t;
                a.lane = self.p.free_lane(t, a.len(), true);
                self.sel = Sel::Audio(a.id);
                self.p.audio.push(a);
            }
        }
    }

    /// Para onde a agulha vai: o ímã gruda no corte, marcador ou ponta mais perto; senão, no quadro mais perto.
    fn needle_to(&mut self, t: f64, dur: f64) -> f64 {
        let t = t.clamp(0.0, dur);
        self.snapped = None;
        if self.magnet {
            let near = self.p.snap_points(None).into_iter().chain(self.beat_snaps()).filter(|q| (q - t).abs() * self.pps < 6.0).min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs()));
            if let Some(q) = near {
                self.snapped = Some(q);
                return q;
            }
        }
        let fps = self.p.fps.max(1.0) as f64;
        (t * fps).round() / fps
    }

    /// Há o que dividir na agulha (o item escolhido, se ela estiver nele; senão o clipe)?
    fn can_cut(&self) -> bool {
        let t = self.player.t;
        let inside = |a: f64, b: f64| t > a + 0.04 && t < b - 0.04;
        // (o clipe da faixa principal sob a agulha vale sempre: fica para o fim)
        if self.picked().iter().any(|s| !matches!(s, Sel::Clip(_)) && self.span(*s).is_some_and(|x| inside(x.0, x.1))) {
            return true;
        }
        match self.sel {
            Sel::Item(id) if self.p.items.iter().any(|i| i.id == id && inside(i.start, i.end())) => true,
            Sel::Audio(id) if self.p.audio.iter().any(|a| a.id == id && inside(a.start, a.end())) => true,
            Sel::Fx(id) if self.p.effects.iter().any(|a| a.id == id && inside(a.start, a.end())) => true,
            _ => self.p.at(t).0.is_some_and(|h| inside(t - h.local, t - h.local + self.p.main[h.index].len())),
        }
    }

    /// Q e W: tira o que vem antes (ou depois) da agulha no que está escolhido ali, senão no clipe da faixa principal.
    fn cut_side(&mut self, before: bool) {
        if !self.can_cut() {
            return;
        }
        let t = self.player.t;
        self.snap();
        if let Sel::Item(id) | Sel::Audio(id) | Sel::Fx(id) = self.sel {
            if let Some(kept) = self.p.cut_item_side(id, t, before) {
                self.sel = match self.sel {
                    Sel::Item(_) => Sel::Item(kept),
                    Sel::Fx(_) => Sel::Fx(kept),
                    _ => Sel::Audio(kept),
                };
                return;
            }
        }
        if let Some((id, at)) = self.p.cut_side(t, before) {
            self.sel = Sel::Clip(id);
            self.player.seek(at);
        }
    }

    /// Duplica o que está escolhido, logo depois dele.
    fn duplicate_sel(&mut self) {
        let list = self.picked();
        if list.len() > 1 {
            self.snap();
            let idx = self.p.main.iter().rposition(|c| list.contains(&Sel::Clip(c.id))).map_or(self.p.main.len(), |i| i + 1);
            let end = list.iter().filter_map(|s| self.span(*s)).map(|x| x.1).fold(0.0, f64::max);
            return self.place(self.copies(&list), idx, end);
        }
        match self.sel {
            Sel::Clip(id) => {
                if let Some(i) = self.p.main.iter().position(|c| c.id == id) {
                    self.snap();
                    self.duplicate_clip(i);
                }
            }
            Sel::Item(id) => {
                if let Some(mut d) = self.p.items.iter().find(|i| i.id == id).cloned() {
                    self.snap();
                    d.id = self.p.new_id();
                    d.start = d.end();
                    d.lane = self.p.free_lane(d.start, d.dur, false);
                    self.sel = Sel::Item(d.id);
                    self.p.items.push(d);
                }
            }
            Sel::Audio(id) => {
                if let Some(mut d) = self.p.audio.iter().find(|i| i.id == id).cloned() {
                    self.snap();
                    d.id = self.p.new_id();
                    d.start = d.end();
                    d.lane = self.p.free_lane(d.start, d.len(), true);
                    self.sel = Sel::Audio(d.id);
                    self.p.audio.push(d);
                }
            }
            Sel::Fx(id) => {
                if let Some(mut d) = self.p.effects.iter().find(|i| i.id == id).cloned() {
                    self.snap();
                    d.id = self.p.new_id();
                    d.start = d.end();
                    d.lane = self.p.free_fx_lane(d.start, d.dur, d.kind.is_sound());
                    self.sel = Sel::Fx(d.id);
                    self.p.effects.push(d);
                }
            }
            _ => {}
        }
    }

    fn split_here(&mut self) {
        if !self.can_cut() {
            return;
        }
        let t = self.player.t;
        self.snap();
        let list = self.picked();
        if list.len() > 1 {
            // todos os escolhidos por onde a agulha passa; os dois lados continuam escolhidos
            let here = self.p.at(t).0.map(|h| Sel::Clip(self.p.main[h.index].id));
            let mut new = list.clone();
            for s in &list {
                match *s {
                    Sel::Clip(_) if Some(*s) == here => new.extend(self.p.split(t).map(Sel::Clip)),
                    Sel::Item(id) => new.extend(self.p.split_item(id, t).map(Sel::Item)),
                    Sel::Audio(id) => new.extend(self.p.split_item(id, t).map(Sel::Audio)),
                    Sel::Fx(id) => new.extend(self.p.split_item(id, t).map(Sel::Fx)),
                    _ => {}
                }
            }
            if new.len() > list.len() {
                return self.choose(new);
            }
        }
        match self.sel {
            Sel::Item(id) | Sel::Audio(id) | Sel::Fx(id) if self.p.split_item(id, t).is_some() => {}
            _ => {
                self.p.split(t);
            }
        }
    }

    fn delete_sel(&mut self) {
        let list = self.picked();
        if list.len() > 1 {
            self.snap();
            let set: std::collections::HashSet<Sel> = list.into_iter().collect();
            self.p.items.retain(|x| !set.contains(&Sel::Item(x.id)));
            self.p.audio.retain(|x| !set.contains(&Sel::Audio(x.id)));
            self.p.effects.retain(|x| !set.contains(&Sel::Fx(x.id)));
            let clips: Vec<u64> = self.p.main.iter().rev().map(|c| c.id).filter(|id| set.contains(&Sel::Clip(*id))).collect();
            for id in clips {
                self.p.delete_clip(id);
            }
            self.p.settle_fx(0);
            return self.only(Sel::Nada);
        }
        match self.sel {
            Sel::Clip(id) => {
                self.snap();
                self.p.delete_clip(id);
            }
            Sel::Item(id) => {
                self.snap();
                self.p.items.retain(|i| i.id != id);
            }
            Sel::Audio(id) => {
                self.snap();
                self.p.audio.retain(|i| i.id != id);
            }
            Sel::Fx(id) => {
                self.snap();
                self.p.effects.retain(|i| i.id != id);
                self.p.settle_fx(0);
            }
            Sel::Marker(id) => {
                self.snap();
                self.p.markers.retain(|i| i.id != id);
            }
            // o corte continua escolhido: só a transição sai
            Sel::Cut(id) => {
                if let Some(i) = self.p.main.iter().position(|c| c.id == id && c.transition.is_some()) {
                    self.snap();
                    self.p.set_transition(i, None);
                }
                return;
            }
            Sel::Nada => return,
        }
        self.sel = Sel::Nada;
    }

    // ------------------------------------------------------------- teclado

    fn keys(&mut self, ui: &Ui) {
        let ctx = ui.ctx();
        if ctx.wants_keyboard_input() || self.export.is_some() || self.template_name.is_some() {
            return;
        }
        let fps = self.p.fps as f64;
        let ev = ctx.input_mut(|i| {
            let mut v = Vec::new();
            let m = i.modifiers;
            for (key, name) in [(K::Space, "play"), (K::K, "pause"), (K::L, "playl"), (K::J, "back"), (K::Delete, "del"), (K::Backspace, "del"), (K::Home, "home"), (K::End, "end"), (K::I, "in"), (K::O, "out"), (K::M, "mark"), (K::ArrowLeft, "left"), (K::ArrowRight, "right"), (K::Plus, "zin"), (K::Equals, "zin"), (K::Minus, "zout"), (K::Escape, "esc"), (K::Enter, "enter"), (K::Q, "before"), (K::W, "after"), (K::N, "magnet")] {
                if !m.command && i.consume_key(egui::Modifiers::NONE, key) {
                    v.push(name);
                }
                if !m.command && m.shift && i.consume_key(egui::Modifiers::SHIFT, key) {
                    v.push(match name {
                        "left" => "left1",
                        "right" => "right1",
                        x => x,
                    });
                }
            }
            if i.consume_key(egui::Modifiers::NONE, K::S) || i.consume_key(egui::Modifiers::COMMAND, K::B) {
                v.push("split");
            }
            if i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, K::Z) || i.consume_key(egui::Modifiers::COMMAND, K::Y) {
                v.push("redo");
            }
            if i.consume_key(egui::Modifiers::COMMAND, K::Z) {
                v.push("undo");
            }
            if i.consume_key(egui::Modifiers::COMMAND, K::S) {
                v.push("save");
            }
            if i.consume_key(egui::Modifiers::COMMAND, K::A) {
                v.push("all");
            }
            if i.consume_key(egui::Modifiers::COMMAND, K::D) {
                v.push("dup");
            }
            // Ctrl+C e Ctrl+V chegam como eventos de copiar e colar
            for e in &i.events {
                match e {
                    egui::Event::Copy => v.push("copy"),
                    _ => {}
                }
            }
            v
        });
        for e in ev {
            let t = self.player.t;
            match e {
                "play" => self.toggle_play(),
                "pause" => self.player.pause(),
                "playl" => {
                    if !self.player.playing {
                        self.player.play(&self.p);
                    }
                }
                "back" => {
                    let was = self.player.playing;
                    self.player.seek(t - 3.0);
                    if was {
                        self.player.play(&self.p);
                    }
                }
                "del" => self.delete_sel(),
                "home" => self.player.seek(0.0),
                "end" => self.player.seek(self.p.duration()),
                "in" => self.mark.0 = Some(t),
                "out" => self.mark.1 = Some(t),
                "mark" => self.add_marker(),
                "left" => self.player.seek(t - 1.0 / fps),
                "right" => self.player.seek(t + 1.0 / fps),
                "left1" => self.player.seek(t - 1.0),
                "right1" => self.player.seek(t + 1.0),
                "zin" => self.zoom_timeline(self.pps * 1.5, 0.0005),
                "zout" => self.zoom_timeline(self.pps / 1.5, 0.0005),
                "esc" | "enter" if self.cropping => self.cropping = false,
                "esc" => self.only(Sel::Nada),
                "before" => self.cut_side(true),
                "after" => self.cut_side(false),
                "magnet" => self.magnet = !self.magnet,
                "split" => self.split_here(),
                "undo" => {
                    self.hist.undo(&mut self.p);
                }
                "redo" => {
                    self.hist.redo(&mut self.p);
                }
                "save" => self.save(false),
                "copy" => self.copy_sel(),
                "dup" => self.duplicate_sel(),
                "all" => self.choose(self.everything()),
                _ => {}
            }
        }
    }

    // ------------------------------------------------------------- exportar

    fn open_export(&mut self) {
        let base = self.path.as_ref().and_then(|f| f.file_stem()).map(|s| s.to_string_lossy().to_string()).or_else(|| self.p.main.first().and_then(|c| self.p.media(c.media)).and_then(|m| m.path.file_stem()).map(|s| format!("{}_editado", s.to_string_lossy()))).unwrap_or_else(|| tr("video"));
        let dir = self.p.main.first().and_then(|c| self.p.media(c.media)).and_then(|m| m.path.parent().map(Path::to_path_buf)).unwrap_or_else(|| dirs_pictures().join("Conver"));
        let range = if self.mark.0.is_some() && self.mark.1.is_some() { Range::Marcado } else { Range::Tudo };
        self.export = Some(ExportDlg { kind: crate::vexport::OutKind::Video, quality: crate::vexport::Quality::Alta, gpu: crate::vexport::gpu_encoder().is_some(), range, out: crate::tools::unique_path(dir.join(format!("{base}.mp4"))), short: None, chosen: false });
    }

    fn export_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(mut d) = self.export.take() else { return };
        let mut keep = true;
        let running = self.job.state().running;
        egui::Modal::new(egui::Id::new("exportar_video")).show(ctx, |ui| {
            ui.set_width(widgets::modal_width(ui.ctx(), 440.0));
            ui.label(RichText::new(tr("Exportar")).family(bold()).size(16.0).color(p.text));
            ui.add_space(6.0);
            let mut kind = d.kind;
            if widgets::segmented(ui, p, &mut kind, &[(crate::vexport::OutKind::Video, "Vídeo (MP4)"), (crate::vexport::OutKind::Audio, "Só o áudio (MP3)"), (crate::vexport::OutKind::Gif, "GIF")]) {
                d.kind = kind;
                let ext = match kind {
                    crate::vexport::OutKind::Video => "mp4",
                    crate::vexport::OutKind::Audio => "mp3",
                    crate::vexport::OutKind::Gif => "gif",
                };
                d.out.set_extension(ext);
            }
            if d.kind == crate::vexport::OutKind::Video {
                widgets::field(ui, p, "Qualidade", None, |ui| {
                    widgets::segmented(ui, p, &mut d.quality, &[(crate::vexport::Quality::Alta, "Alta"), (crate::vexport::Quality::Media, "Média"), (crate::vexport::Quality::Leve, "Arquivo leve")]);
                });
                match crate::vexport::gpu_encoder() {
                    Some(enc) => {
                        let name = match enc {
                            "h264_nvenc" => "NVIDIA",
                            "h264_amf" => "AMD",
                            _ => "Intel",
                        };
                        widgets::check(ui, &mut d.gpu, format!("{} ({name})", tr("Usar a placa de vídeo")));
                    }
                    None => widgets::hint(ui, p, "Sem placa de vídeo compatível: a exportação usa o processador."),
                }
            }
            if d.kind != crate::vexport::OutKind::Audio {
                let (pw, ph) = (self.p.width, self.p.height);
                let short = pw.min(ph);
                widgets::field(ui, p, "Resolução", None, |ui| {
                    let mut opts: Vec<(Option<u32>, String)> = vec![(None, format!("{} ({}×{})", tr("Do projeto"), pw, ph))];
                    for (v, name) in [(2160u32, "4K"), (1440, "1440p"), (1080, "1080p"), (720, "720p"), (480, "480p")] {
                        if v != short && v <= short * 2 {
                            opts.push((Some(v), name.to_string()));
                        }
                    }
                    egui::ComboBox::from_id_salt("resolucao_exportar").wrap_mode(egui::TextWrapMode::Truncate).selected_text(opts.iter().find(|o| o.0 == d.short).map(|o| o.1.clone()).unwrap_or_default()).show_ui(ui, |ui| {
                        for (v, name) in &opts {
                            ui.selectable_value(&mut d.short, *v, name);
                        }
                    });
                });
            }
            widgets::field(ui, p, "Trecho", None, |ui| {
                let has_mark = matches!(self.mark, (Some(a), Some(b)) if b > a);
                let mut opts = vec![(Range::Tudo, "Tudo")];
                if has_mark {
                    opts.push((Range::Marcado, "Trecho marcado (I/O)"));
                }
                widgets::segmented(ui, p, &mut d.range, &opts);
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Salvar como:")).color(p.muted));
                ui.add(egui::Label::new(RichText::new(crate::tools::file_name(&d.out)).color(p.text)).truncate());
                if ui.small_button(tr("Mudar…")).clicked() {
                    let ext = d.out.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_else(|| "mp4".into());
                    crate::picker::Dialog::new("video_destino").name(crate::tools::file_name(&d.out)).filter(&ext.to_uppercase(), &[&ext]).dir(d.out.parent()).save_file();
                }
            });
            widgets::hint(ui, p, "Pode continuar editando: a exportação aparece na Fila. Trechos sem efeito são copiados sem recodificar.");
            ui.add_space(8.0);
            let st = self.job.state().clone_status();
            if running || st.1 > 0.0 {
                ui.add(egui::ProgressBar::new(st.1).desired_height(6.0).fill(p.action));
                ui.label(RichText::new(tr(&st.0)).size(12.5).color(p.muted));
            }
            if let Some(e) = st.2 {
                ui.label(RichText::new(tr(&e)).size(12.5).color(p.action));
            }
            ui.horizontal(|ui| {
                ui.with_layout(widgets::back(Align::Center), |ui| {
                    if running {
                        if widgets::secondary(ui, p, "Cancelar exportação", true) {
                            self.job.cancel();
                        }
                    } else if widgets::primary(ui, p, "Exportar", true) {
                        let project = self.p.clone();
                        let range = match d.range {
                            Range::Marcado => match self.mark {
                                (Some(a), Some(b)) if b > a => Some((a, b)),
                                _ => None,
                            },
                            _ => None,
                        };
                        // lado menor pedido → altura final (mesma proporção)
                        let height = d.short.map(|sv| if self.p.height <= self.p.width { sv } else { (sv as f32 * self.p.height as f32 / self.p.width as f32 / 2.0).round() as u32 * 2 });
                        // exportar de novo na mesma janela não apaga a exportação anterior
                        if !d.chosen {
                            d.out = crate::tools::unique_path(d.out.clone());
                        }
                        let o = crate::vexport::Opts { out: d.out.clone(), quality: d.quality, kind: d.kind, range, gpu: d.gpu, height };
                        self.job.start(ctx, move |ctl| {
                            ctl.status("Exportando…");
                            match crate::vexport::export(&project, &o, &|x| ctl.progress(x), &|| ctl.cancelled()) {
                                Ok((msg, f)) => {
                                    crate::history::record("Editor de vídeo", &crate::tools::file_name(&f), &f, &msg);
                                    ctl.log(LogKind::Ok, format!("✔ {msg}"));
                                    ctl.status(format!("✔ {}", crate::tools::file_name(&f)));
                                    ctl.done_folder(f);
                                }
                                Err(e) => {
                                    ctl.log(LogKind::Err, format!("✖ {e}"));
                                    ctl.status(if e == "Cancelado." { "Cancelado." } else { "Erro." });
                                }
                            }
                            ctl.progress(1.0);
                        });
                    }
                    if widgets::secondary(ui, p, "Fechar", true) {
                        keep = false;
                    }
                    if let (false, Some(f)) = (running, self.job.state().done_folder.clone()) {
                        if widgets::secondary(ui, p, "Mostrar arquivo", true) {
                            crate::tools::show_in_folder(&f);
                        }
                    }
                });
            });
        });
        if keep {
            self.export = Some(d);
        }
    }

    fn template_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        let Some(mut name) = self.template_name.take() else { return };
        let mut keep = true;
        egui::Modal::new(egui::Id::new("modelo_video")).show(ctx, |ui| {
            ui.set_width(widgets::modal_width(ui.ctx(), 380.0));
            ui.label(RichText::new(tr("Salvar como modelo")).family(bold()).size(16.0).color(p.text));
            widgets::hint(ui, p, "Guarda o projeto como está (abertura, logo, textos, estilo) para começar outros a partir dele.");
            let r = ui.add(egui::TextEdit::singleline(&mut name).hint_text(tr("Nome do modelo")).desired_width(f32::INFINITY));
            r.request_focus();
            ui.horizontal(|ui| {
                ui.with_layout(widgets::back(Align::Center), |ui| {
                    let ok = !name.trim().is_empty();
                    if widgets::primary(ui, p, "Salvar modelo", ok) || (ok && ui.input(|i| i.key_pressed(K::Enter))) {
                        let clean: String = name.trim().chars().filter(|c| !"\\/:*?\"<>|".contains(*c)).collect();
                        let _ = std::fs::create_dir_all(templates_dir());
                        let file = templates_dir().join(format!("{clean}.{EXT}"));
                        if file.exists() {
                            crate::picker::confirm("video_substituir_modelo", &format!("{} \"{clean}\"?", tr("Já existe um modelo com esse nome. Substituir")));
                            self.template_pending = Some(file);
                        } else {
                            match self.p.save(&file) {
                                Ok(()) => self.say(true, "✔ Modelo salvo."),
                                Err(e) => self.say(false, format!("✖ {e}")),
                            }
                        }
                        keep = false;
                    }
                    if widgets::secondary(ui, p, "Cancelar", true) || ui.input(|i| i.key_pressed(K::Escape)) {
                        keep = false;
                    }
                });
            });
        });
        if keep {
            self.template_name = Some(name);
        }
    }

    /// Cena de captura: um projeto de exemplo com os arquivos dados.
    pub fn capture(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        self.open(files);
        if self.p.main.len() == 1 {
            let d = self.p.main_end();
            self.p.split(d * 0.4);
            self.p.split(d * 0.7);
            if self.p.main.len() > 1 {
                self.p.main[1].transition = Some(Transition { kind: TransKind::Dissolver, dur: 0.6 });
                self.p.main[1].keys = vec![Key { t: 0.0, zoom: 1.0, x: 0.5, y: 0.5, ease: Ease::Suave }, Key { t: 1.5, zoom: 1.6, x: 0.45, y: 0.4, ease: Ease::Suave }];
            }
        }
        let (pw, ph) = (self.p.width as f32, self.p.height as f32);
        let size = (ph * 0.075).round();
        let mut l = new_text_layer("O que *ninguém* te contou", size);
        if let Some((_, st)) = text_presets().into_iter().find(|(n, _)| *n == "Destaque amarelo") {
            let mut s = st;
            s.size = 100.0;
            s.apply(&mut l);
        }
        let id = self.p.new_id();
        self.p.items.push(Item { id, lane: 0, start: 0.3, dur: 4.0, visual: Visual::Text(Box::new(l)), cx: pw / 2.0, cy: ph * 0.82, w: pw * 0.8, h: size * 1.3, opacity: 1.0, anim_in: Anim::Subir, anim_out: Anim::Aparecer, name: tr("Texto") });
        let id2 = self.p.new_id();
        self.p.markers.push(Marker { id: id2, t: self.p.main_end() * 0.55, end: Some(self.p.main_end() * 0.75), name: tr("Gancho") });
        self.player.t = 1.0;
        self.sel = Sel::Item(id);
        // CONVER_VIDEO_LEGENDAS=1: legendas de exemplo (sem transcrever)
        if std::env::var_os("CONVER_VIDEO_LEGENDAS").is_some() {
            let frase = "o que ninguém te contou sobre a dívida pública é que ela não funciona como a dívida de uma família e isso muda tudo no debate";
            let words: Vec<TWord> = frase.split(' ').enumerate().map(|(i, w)| TWord { a: 0.5 + i as f64 * 0.4, b: 0.85 + i as f64 * 0.4, text: w.to_string() }).collect();
            self.make_captions(&words);
            self.hist.clear();
        }
        // CONVER_VIDEO_GAVETA=midia|texto|som|falas|transicoes|automatico|nenhuma, CONVER_VIDEO_SEL=clipe|corte|nada
        match std::env::var("CONVER_VIDEO_GAVETA").unwrap_or_default().as_str() {
            "texto" => self.drawer = Some(Drawer::Texto),
            "audio" | "som" => (self.drawer, self.media_tab) = (Some(Drawer::Midia), MediaKind::Audio),
            "transcricao" | "falas" => self.drawer = Some(Drawer::Transcricao),
            "transicoes" => self.drawer = Some(Drawer::Transicoes),
            "efeitos" => self.drawer = Some(Drawer::Efeitos),
            "efeitos_som" => (self.drawer, self.fx_sound) = (Some(Drawer::Efeitos), true),
            "ia" | "automatico" => self.drawer = Some(Drawer::Auto),
            "nenhuma" => self.drawer = None,
            // celular: os ajustes do escolhido no painel de baixo
            "ajustes" => (self.drawer, self.phone_insp) = (None, true),
            _ => {}
        }
        // CONVER_VIDEO_RECORTE=1: o clipe 2 com recorte, no modo Recortar
        if std::env::var_os("CONVER_VIDEO_RECORTE").is_some() && self.p.main.len() > 1 {
            self.p.main[1].crop = [0.12, 0.08, 0.2, 0.1];
            self.cropping = true;
        }
        if let Some(z) = std::env::var("CONVER_VIDEO_ZOOM").ok().and_then(|v| v.parse::<f32>().ok()) {
            self.pv_zoom = z;
        }
        match std::env::var("CONVER_VIDEO_SEL").unwrap_or_default().as_str() {
            "clipe" => {
                self.sel = Sel::Clip(self.p.main[1.min(self.p.main.len() - 1)].id);
                self.player.t = self.p.starts()[1.min(self.p.main.len() - 1)] + 1.0;
            }
            "corte" => self.sel = Sel::Cut(self.p.main[1.min(self.p.main.len() - 1)].id),
            "nada" => self.sel = Sel::Nada,
            "varios" => self.choose(self.everything().into_iter().skip(1).collect()),
            "clipes" => self.choose(self.p.main.iter().skip(1).take(2).map(|c| Sel::Clip(c.id)).collect()),
            _ => {}
        }
        // CONVER_VIDEO_TAMANHO=<zoom>: o quadro do clipe 2 posto à mão
        if let (Some(z), Some(c)) = (std::env::var("CONVER_VIDEO_TAMANHO").ok().and_then(|v| v.parse::<f32>().ok()), self.p.main.get_mut(1)) {
            c.free = true;
            c.keys = vec![Key { t: 0.0, zoom: z, x: 0.3, y: 0.6, ease: Ease::Suave }];
        }
        // CONVER_VIDEO_ABA=video|audio|velocidade|cor
        match std::env::var("CONVER_VIDEO_ABA").unwrap_or_default().as_str() {
            "audio" => self.clip_tab = ClipTab::Audio,
            "velocidade" => self.clip_tab = ClipTab::Velocidade,
            "cor" => self.clip_tab = ClipTab::Cor,
            _ => {}
        }
        // CONVER_VIDEO_BATIDAS=<bpm>: marcas de batida no primeiro áudio, escolhido
        if let (Some(bpm), Some(a)) = (std::env::var("CONVER_VIDEO_BATIDAS").ok().and_then(|v| v.parse::<f32>().ok()), self.p.audio.first().cloned()) {
            let gap = 60.0 / bpm;
            self.p.audio[0].start = 0.0;
            self.p.beats.push(Beats { media: a.media, bpm, times: (0..(a.src_out as f32 / gap) as usize).map(|i| 0.2 + i as f32 * gap).collect(), first: 0, every: 1, shift: 0.0 });
            self.sel = Sel::Audio(a.id);
            // CONVER_VIDEO_DIVIDIR=1: o vídeo dividido em cada uma
            if std::env::var_os("CONVER_VIDEO_DIVIDIR").is_some() {
                let marks: Vec<f64> = self.p.beat_marks(Some(a.media)).iter().map(|m| m.0).collect();
                self.p.split_on_beats(&marks);
            }
        }
        // CONVER_VIDEO_FX=<efeito>[,<efeito>…] (nomes do video_compose): blocos a partir de 0,5 s; o último fica escolhido
        if let Ok(list) = std::env::var("CONVER_VIDEO_FX") {
            for (n, name) in list.split(',').enumerate() {
                let Some(k) = FxKind::all().find(|k| k.id() == name) else { continue };
                let mut e = Effect::new(k, 0.5 + n as f64 * 0.4);
                e.id = self.p.new_id();
                e.lane = self.p.free_fx_lane(e.start, e.dur, k.is_sound());
                self.player.t = e.best_time();
                self.sel = Sel::Fx(e.id);
                self.p.effects.push(e);
            }
        }
        // CONVER_VIDEO_TRANSICAO=<nome do video_compose>: a transição do clipe 2
        if let Ok(x) = std::env::var("CONVER_VIDEO_TRANSICAO") {
            if let (Some(k), Some(c)) = (TransKind::ALL.into_iter().find(|k| k.id() == x), self.p.main.get_mut(1)) {
                c.transition = Some(Transition { kind: k, dur: 1.0 });
            }
        }
        // CONVER_VIDEO_T=<segundos>: a agulha
        // CONVER_VIDEO_PPS=<pixels por segundo>,<começo>: o zoom da linha do tempo
        if let Some((z, s)) = std::env::var("CONVER_VIDEO_PPS").ok().and_then(|v| v.split_once(',').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))) {
            (self.pps, self.scroll, self.fit) = (z, s, false);
        }
        if let Some(t) = std::env::var("CONVER_VIDEO_T").ok().and_then(|v| v.parse::<f64>().ok()) {
            self.player.t = t;
        }
    }
}

// ------------------------------------------------------------------ ajudantes

fn pending_path() -> PathBuf {
    dir().join("recuperar_pendente.cvid")
}

fn panel(ui: &Ui, p: &Palette, r: Rect) {
    ui.painter().rect_filled(r, 8, p.card);
    ui.painter().rect_stroke(r, 8, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
}

/// Largura dos nomes nos ajustes dos efeitos (mais compridos que os dos clipes).
const FX_LABEL: f32 = 92.0;

/// Controle deslizante com o rótulo ao lado, na largura do painel.
fn sl(ui: &mut Ui, p: &Palette, label: &str, s: crate::widgets::Slider) -> egui::Response {
    sl_w(ui, p, label, 78.0, s)
}

fn sl_w(ui: &mut Ui, p: &Palette, label: &str, width: f32, s: crate::widgets::Slider) -> egui::Response {
    let t = tr(label);
    let mut c = t.chars();
    let t = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
    // numa linha só: rótulo, trilho e o número
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(width, 22.0), widgets::fwd(egui::Align::Center), |ui| {
            ui.set_min_size(vec2(width, 22.0));
            ui.add(egui::Label::new(RichText::new(t).color(p.muted)).truncate());
        });
        ui.spacing_mut().slider_width = (ui.available_width() - 70.0).max(60.0);
        ui.add(s.on_edit_only())
    })
    .inner
}

fn section(ui: &mut Ui, p: &Palette, t: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(tr(t)).family(bold()).size(13.5).color(p.text));
    ui.add_space(2.0);
}

/// Cena colorida (céu, sol, morro, grama) para mostrar os filtros sem um quadro do vídeo.
fn sample_scene(w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let sun = ((fx - 0.72).powi(2) + ((fy - 0.3) * 0.56).powi(2)).sqrt() < 0.09;
            let hill = fy > 0.55 + 0.25 * ((fx * 3.0).sin() * 0.5);
            let c = if sun {
                [250, 214, 110]
            } else if hill {
                [70, 130 + (fy * 60.0) as u8, 80]
            } else {
                [(90.0 + fy * 120.0) as u8, (140.0 + fy * 70.0) as u8, (215.0 - fy * 30.0) as u8]
            };
            out.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    out
}

/// Largura da área do efeito (a lupa é redonda: vem da altura).
fn ew_of(e: &Effect, w: f32, h: f32, pw: u32, ph: u32) -> f32 {
    if e.kind == FxKind::Lupa { h * ph as f32 / pw.max(1) as f32 } else { w }
}

fn trim_num(v: f32) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn short_time(t: f64, step: f64) -> String {
    let t = t.max(0.0);
    let (h, m, s) = ((t / 3600.0) as u64, ((t / 60.0) as u64) % 60, t % 60.0);
    if step < 1.0 {
        format!("{m}:{s:04.1}")
    } else if h > 0 {
        format!("{h}:{m:02}:{:02}", s as u64)
    } else {
        format!("{m}:{:02}", s as u64)
    }
}

fn aspect_name(w: u32, h: u32) -> String {
    let r = w as f32 / h.max(1) as f32;
    for (name, v) in [("16:9", 16.0 / 9.0), ("9:16", 9.0 / 16.0), ("1:1", 1.0), ("4:5", 0.8), ("21:9", 2.37), ("4:3", 4.0 / 3.0)] {
        if (r - v).abs() < 0.03 {
            return name.into();
        }
    }
    format!("{w}:{h}")
}

fn text_size(l: &crate::photo::Layer) -> f32 {
    match &l.content {
        crate::photo::Content::Text { size, .. } => *size,
        _ => 40.0,
    }
}


fn dirs_pictures() -> PathBuf {
    Some(crate::tools::user_dir("Pictures")).unwrap_or_else(crate::tools::exe_dir)
}

/// Põe (ou atualiza) o enquadramento no tempo `local` do clipe: sem pontos, o enquadramento é fixo (um ponto só).
/// O recorte (frações tiradas de cada lado) como retângulo na tela.
fn crop_rect(full: Rect, [l, t, r, b]: [f32; 4]) -> Rect {
    Rect::from_min_max(pos2(full.min.x + l * full.width(), full.min.y + t * full.height()), pos2(full.max.x - r * full.width(), full.max.y - b * full.height()))
}

/// O que um arraste que começa em `q` faz: a borda (ou o canto) mais perto, mover o recorte ou desenhar outro.
fn crop_hit(cr: Rect, full: Rect, q: Pos2) -> u8 {
    let near = 14.0;
    let mut m = 0;
    if cr.expand(near).contains(q) {
        let (dl, dr, dt, db) = ((q.x - cr.min.x).abs(), (q.x - cr.max.x).abs(), (q.y - cr.min.y).abs(), (q.y - cr.max.y).abs());
        if dl.min(dr) < near {
            m |= if dl <= dr { CROP_L } else { CROP_R };
        }
        if dt.min(db) < near {
            m |= if dt <= db { CROP_T } else { CROP_B };
        }
    }
    if m != 0 {
        return m;
    }
    // sem recorte ainda, o meio desenha um retângulo (mover não faria nada)
    let whole = cr.width() > full.width() - 1.0 && cr.height() > full.height() - 1.0;
    if cr.contains(q) && !whole { CROP_MOVE } else { CROP_NEW }
}

/// O recorte depois do arraste de `start` a `now` (frações do quadro). `ratio` = largura ÷ altura, em frações.
fn drag_crop(crop: [f32; 4], mode: u8, start: Pos2, now: Pos2, ratio: Option<f32>) -> [f32; 4] {
    const MIN: f32 = 0.05;
    let (x0, y0, x1, y1) = (crop[0], crop[1], 1.0 - crop[2], 1.0 - crop[3]);
    let d = now - start;
    let out = |x0: f32, y0: f32, x1: f32, y1: f32| [x0.max(0.0), y0.max(0.0), (1.0 - x1).max(0.0), (1.0 - y1).max(0.0)];
    // do ponto fixo `a` até `b`, sem sair do quadro
    let from = |a: Pos2, b: Pos2| {
        let (sx, sy) = (if b.x >= a.x { 1.0 } else { -1.0 }, if b.y >= a.y { 1.0 } else { -1.0 });
        let (aw, ah) = (if sx > 0.0 { 1.0 - a.x } else { a.x }, if sy > 0.0 { 1.0 - a.y } else { a.y });
        let (mut w, mut h) = ((b.x - a.x).abs().max(MIN).min(aw), (b.y - a.y).abs().max(MIN).min(ah));
        if let Some(r) = ratio {
            w = w.max(h * r).min(aw).min(ah * r);
            h = w / r;
        }
        let e = pos2(a.x + sx * w, a.y + sy * h);
        out(a.x.min(e.x), a.y.min(e.y), a.x.max(e.x), a.y.max(e.y))
    };
    match mode {
        CROP_MOVE => {
            let (mx, my) = (d.x.clamp(-x0, 1.0 - x1), d.y.clamp(-y0, 1.0 - y1));
            out(x0 + mx, y0 + my, x1 + mx, y1 + my)
        }
        CROP_NEW => {
            // perto da beirada, o ponto fixo recua para caber o tamanho mínimo
            let a = pos2(start.x.clamp(0.0, 1.0), start.y.clamp(0.0, 1.0));
            let fit = |a: f32, up: bool| if up { a.min(1.0 - MIN) } else { a.max(MIN) };
            from(pos2(fit(a.x, now.x >= start.x), fit(a.y, now.y >= start.y)), now)
        }
        CROP_L | CROP_R => {
            let (mut a, mut b) = (x0, x1);
            if mode == CROP_L { a = (x0 + d.x).clamp(0.0, x1 - MIN) } else { b = (x1 + d.x).clamp(x0 + MIN, 1.0) }
            let Some(r) = ratio else { return out(a, y0, b, y1) };
            let cy = (y0 + y1) / 2.0;
            let h = ((b - a) / r).min(2.0 * cy.min(1.0 - cy));
            if mode == CROP_L { a = b - h * r } else { b = a + h * r }
            out(a, cy - h / 2.0, b, cy + h / 2.0)
        }
        CROP_T | CROP_B => {
            let (mut a, mut b) = (y0, y1);
            if mode == CROP_T { a = (y0 + d.y).clamp(0.0, y1 - MIN) } else { b = (y1 + d.y).clamp(y0 + MIN, 1.0) }
            let Some(r) = ratio else { return out(x0, a, x1, b) };
            let cx = (x0 + x1) / 2.0;
            let w = ((b - a) * r).min(2.0 * cx.min(1.0 - cx));
            if mode == CROP_T { a = b - w / r } else { b = a + w / r }
            out(cx - w / 2.0, a, cx + w / 2.0, b)
        }
        // um canto: o oposto fica parado, e o canto não passa dele
        _ => {
            let (fx, cx) = if mode & CROP_L != 0 { (x1, (x0 + d.x).min(x1 - MIN)) } else { (x0, (x1 + d.x).max(x0 + MIN)) };
            let (fy, cy) = if mode & CROP_T != 0 { (y1, (y0 + d.y).min(y1 - MIN)) } else { (y0, (y1 + d.y).max(y0 + MIN)) };
            from(pos2(fx, fy), pos2(cx, cy))
        }
    }
}

/// O maior recorte com a proporção pedida (em frações), o mais perto possível do meio do recorte de agora.
fn ratio_crop(crop: [f32; 4], r: f32) -> [f32; 4] {
    let (w, h) = if r >= 1.0 { (1.0, 1.0 / r) } else { (r, 1.0) };
    let (cx, cy) = ((crop[0] + 1.0 - crop[2]) / 2.0, (crop[1] + 1.0 - crop[3]) / 2.0);
    let (x, y) = ((cx - w / 2.0).clamp(0.0, 1.0 - w), (cy - h / 2.0).clamp(0.0, 1.0 - h));
    [x, y, (1.0 - x - w).max(0.0), (1.0 - y - h).max(0.0)]
}

/// A onda do som, de baixo para cima: o corpo cheio e, atrás, os picos mais claros. `gain` é o volume em cada ponto (com
/// as entradas e saídas); o que passa do máximo e vai distorcer fica vermelho.
fn draw_wave(painter: &egui::Painter, r: Rect, w: &vmedia::Wave, src_at: impl Fn(f32) -> f64, per_px: f64, gain: impl Fn(f32) -> f32, col: Color32, clip: Rect) {
    let step = 1.0 / painter.ctx().pixels_per_point().clamp(1.0, 2.0);
    let x0 = (r.min.x.max(clip.min.x) / step).floor() * step;
    let x1 = r.max.x.min(clip.max.x);
    let h = r.height();
    let base = r.max.y;
    // os picos vêm em raiz; quase de volta ao normal, as sílabas aparecem, e a fala baixa não some
    let level = |v: f32, g: f32| ((v / 255.0).powi(2) * g / w.loud * 0.9).powf(0.8);
    let span = per_px * step as f64;
    let mut cols: Vec<(f32, f32, f32, bool)> = Vec::new();
    let mut x = x0;
    while x < x1 + step {
        let (a, g) = (src_at(x), gain(x));
        let top = level(w.top(a, a + span), g);
        cols.push((x, top.min(1.0), level(w.body(a, a + span) * 0.84, g).min(top).min(1.0), (w.top(a, a + span) / 255.0).powi(2) * g > 1.02));
        x += step;
    }
    let shape = |pick: &dyn Fn(&(f32, f32, f32, bool)) -> f32, color: Color32| {
        // faixa contínua com 1 px de borda suave em cima
        let mut m = egui::Mesh::default();
        let soft = 0.8;
        for c in &cols {
            let y = base - (pick(c) * (h - 1.0)).max(0.0);
            let col = if c.3 { Color32::from_rgba_unmultiplied(0xF0, 0x55, 0x45, color.a()) } else { color };
            m.colored_vertex(pos2(c.0, y - soft), Color32::TRANSPARENT);
            m.colored_vertex(pos2(c.0, y), col);
            m.colored_vertex(pos2(c.0, base), col);
        }
        for i in 0..cols.len().saturating_sub(1) as u32 {
            let k = i * 3;
            for t in [[0, 1, 3], [1, 4, 3], [1, 2, 4], [2, 5, 4]] {
                m.add_triangle(k + t[0], k + t[1], k + t[2]);
            }
        }
        painter.add(egui::Shape::mesh(m));
    };
    shape(&|c| c.1, col.gamma_multiply(0.42));
    shape(&|c| c.2, col);
    painter.line_segment([pos2(x0, base - 0.5), pos2(x1, base - 0.5)], Stroke::new(1.0f32, col.gamma_multiply(0.55)));
}

/// Volume num ponto do trecho, com a entrada e a saída.
fn faded(volume: f32, fade_in: f64, fade_out: f64, len: f64, local: f64) -> f32 {
    let a = if fade_in > 0.0 { (local / fade_in).clamp(0.0, 1.0) } else { 1.0 };
    let b = if fade_out > 0.0 { ((len - local) / fade_out).clamp(0.0, 1.0) } else { 1.0 };
    volume * (a * b) as f32
}

fn job_line(ui: &mut Ui, p: &Palette, job: &Job) {
    let st = job.state();
    if st.running || st.progress > 0.0 {
        ui.add(egui::ProgressBar::new(st.progress).desired_height(5.0).fill(p.action));
    }
    if !st.status.is_empty() && st.status != "Pronto." || st.running {
        ui.label(RichText::new(tr(&st.status)).size(12.5).color(p.muted));
    }
    if let Some((_, e)) = st.log.iter().rev().find(|(k, _)| *k == LogKind::Err) {
        ui.label(RichText::new(tr(e)).size(12.5).color(p.action));
    }
    if st.running && widgets::secondary(ui, p, "Cancelar", true) {
        drop(st);
        job.cancel();
    }
}

trait StatusExt {
    fn clone_status(&self) -> (String, f32, Option<String>);
}

impl StatusExt for crate::job::JobState {
    fn clone_status(&self) -> (String, f32, Option<String>) {
        let err = self.log.iter().rev().find(|(k, _)| *k == LogKind::Err).map(|(_, e)| e.clone());
        (self.status.clone(), self.progress, err)
    }
}

/// Seguir o rosto: um quadro por segundo do clipe, o rosto principal de cada um, o caminho de câmera suave do
/// Vertical automático e um ponto de enquadramento por segundo.
fn follow_face(m: &Media, c: &Clip, pw: f64, ph: f64, on_progress: &dyn Fn(f32), cancelled: &dyn Fn() -> bool) -> Result<Vec<Key>, String> {
    let ff = crate::tools::find_tool("ffmpeg").ok_or("ffmpeg não encontrado.")?;
    let (sw, sh) = (m.w.max(2) as f64, m.h.max(2) as f64);
    let aw = 640u32;
    let ah = ((aw as f64 * sh / sw / 2.0).round() * 2.0) as u32;
    let len_src = c.src_out - c.src_in;
    let out = crate::tools::command(&ff)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-ss", &format!("{:.3}", c.src_in), "-t", &format!("{len_src:.3}"), "-i"])
        .arg(&m.path)
        .args(["-an", "-vf", &format!("fps=1,scale={aw}:{ah}"), "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
        .output()
        .map_err(|e| e.to_string())?;
    let size = (aw * ah * 3) as usize;
    let n = out.stdout.len() / size.max(1);
    if n == 0 {
        return Err("não foi possível ler o vídeo.".into());
    }
    let mut targets = Vec::with_capacity(n);
    for i in 0..n {
        if cancelled() {
            return Err("Cancelado.".into());
        }
        let img = image::RgbImage::from_raw(aw, ah, out.stdout[i * size..(i + 1) * size].to_vec()).ok_or("quadro inválido")?;
        let faces = crate::faces::detect(&img, 0.6)?;
        let best = faces.iter().max_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)));
        targets.push(best.map(|f| (f.x + f.w / 2.0) as f64 * sw / aw as f64));
        on_progress((i + 1) as f32 / n as f32);
    }
    // largura que aparece no projeto, em pixels do vídeo (preenchendo)
    let s0 = (pw / sw).max(ph / sh);
    let crop = (pw / s0).min(sw);
    let path = crate::reframe::camera_path(&targets, sw, crop, 0.35);
    let mut keys = Vec::new();
    let mut last: Option<f32> = None;
    for (i, x) in path.iter().enumerate() {
        let xn = (*x / sw) as f32;
        // só guarda os pontos onde a câmera muda
        if last.is_some_and(|l| (l - xn).abs() < 0.004) && i + 1 < path.len() {
            continue;
        }
        last = Some(xn);
        keys.push(Key { t: i as f64 / c.speed, zoom: 1.0, x: xn, y: 0.5, ease: Ease::Suave });
    }
    if keys.is_empty() {
        keys.push(Key { t: 0.0, zoom: 1.0, x: 0.5, y: 0.5, ease: Ease::Suave });
    }
    Ok(keys)
}

#[cfg(test)]
#[path = "tests_v24.rs"]
mod tests_v24;
