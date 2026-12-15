//! Tela "Remover fundo": recorte automático (IA ou cor do fundo) com ajuste fino, pincel para manter ou tirar partes,
//! remover um objeto com um clique (fica transparente) e apagar objetos com a IA do "Apagar objeto" (preenche), tudo
//! com prévia ao vivo.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, StrokeKind, Ui, vec2};
use image::{GrayImage, RgbImage, RgbaImage};

use crate::bgremove::{Detect, Dot, Interior, Refine, Strokes};
use crate::i18n::tr;
use crate::imaging::Background;
use crate::job::{Job, LogKind};
use crate::pages::run_batch;
use crate::theme::{Palette, bold};
use crate::widgets::{self, Act, FileQueue, OutDir, hint, segmented};

/// O que o pincel faz.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Brush {
    /// Sem pincel: só olhar.
    Ver,
    /// Pintar o que deve ficar (volta para o recorte).
    Manter,
    /// Pintar o que deve sair.
    Tirar,
    /// Clicar num objeto: a IA reconhece o contorno e ele sai, deixando transparente.
    Recortar,
    /// Pintar um objeto para a IA apagar (preencher com o fundo).
    Objeto,
}

/// Lado maior da imagem usada na prévia (com zoom, os detalhes precisam de pixels).
const PREVIEW_SIDE: u32 = 1600;

/// Etapa pesada pronta: imagem, máscara crua, cor do fundo (se foi por cor) e os objetos reconhecidos.
struct Heavy {
    img: RgbImage,
    raw: GrayImage,
    flat: Option<[u8; 3]>,
    objects: Option<GrayImage>,
}

type Stage = (String, Result<Heavy, String>);

pub struct BgPage {
    pub queue: FileQueue,
    out: OutDir,
    job: Job,
    bg: Background,
    bg_color: [u8; 3],
    refine: Refine,
    /// Não tira o fundo: só sai o que foi marcado.
    only_erase: bool,
    brush: Brush,
    brush_size: f32,
    /// Traços de cada arquivo, na ordem (para desfazer).
    strokes: HashMap<PathBuf, Vec<(Brush, Vec<Dot>)>>,
    show_original: bool,
    /// Arquivo aberto na prévia e a imagem reduzida.
    cur: Option<PathBuf>,
    base: Option<RgbImage>,
    tex_orig: Option<egui::TextureHandle>,
    /// Etapa pesada da prévia (apagar objetos, máscara, objetos clicados), feita numa thread: chave e resultado.
    stage: Option<(String, Heavy)>,
    pending: Arc<Mutex<Option<Stage>>>,
    busy: Arc<AtomicBool>,
    wanted: String,
    /// Resultado mostrado e o que gerou ele.
    tex: Option<egui::TextureHandle>,
    tex_key: String,
    err: Option<String>,
    zoom: widgets::ZoomView,
    /// Tamanho de verdade da imagem aberta (para o 100% do zoom).
    orig_size: Option<(f32, f32)>,
}

impl BgPage {
    pub fn new() -> Self {
        Self {
            queue: FileQueue::new(crate::imaging::IMAGE_EXTS, "Imagens"),
            out: OutDir::same_as_source(),
            job: Job::default(),
            bg: Background::Transparente,
            bg_color: [0x22, 0x88, 0xee],
            refine: Refine::default(),
            only_erase: false,
            brush: Brush::Ver,
            brush_size: 30.0,
            strokes: HashMap::new(),
            show_original: false,
            cur: None,
            base: None,
            tex_orig: None,
            stage: None,
            pending: Arc::default(),
            busy: Arc::default(),
            wanted: String::new(),
            tex: None,
            tex_key: String::new(),
            err: None,
            zoom: widgets::ZoomView::default(),
            orig_size: None,
        }
    }

    fn strokes_of(&self, f: &PathBuf) -> Strokes {
        let mut s = Strokes::default();
        for (kind, dots) in self.strokes.get(f).into_iter().flatten() {
            match kind {
                Brush::Manter => s.keep.extend(dots),
                Brush::Tirar => s.remove.extend(dots),
                Brush::Objeto => s.erase.extend(dots),
                Brush::Recortar => s.cut.push(dots.clone()),
                Brush::Ver => {}
            }
        }
        s
    }

    /// Ajustes valendo agora ("só o que foi marcado" não tira fundo).
    fn current(&self) -> Refine {
        if self.only_erase { Refine { detect: Detect::Nada, ..Refine::default() } } else { self.refine }
    }

    /// Abre o arquivo escolhido na lista (imagem reduzida para a prévia).
    fn open(&mut self, ctx: &egui::Context) {
        let sel = self.queue.selected_path().cloned();
        if sel == self.cur {
            return;
        }
        self.cur = sel.clone();
        self.base = None;
        self.tex_orig = None;
        self.tex = None;
        self.tex_key.clear();
        self.stage = None;
        self.err = None;
        self.zoom.reset();
        self.orig_size = None;
        if let Some(f) = sel {
            match crate::imaging::load(&f) {
                Ok(img) => {
                    self.orig_size = Some((img.width() as f32, img.height() as f32));
                    let rgb = img.thumbnail(PREVIEW_SIDE, PREVIEW_SIDE).to_rgb8();
                    let rgba = image::DynamicImage::ImageRgb8(rgb.clone()).to_rgba8();
                    self.tex_orig = Some(texture(ctx, "fundo_original", &rgba));
                    self.base = Some(rgb);
                }
                Err(e) => self.err = Some(e),
            }
        }
    }

    /// Mantém a prévia em dia: a etapa pesada numa thread (quando mudam o arquivo ou os objetos a apagar), o resto
    /// (ajustes, pincel, fundo) na hora.
    fn update_preview(&mut self, ctx: &egui::Context) {
        let (Some(f), Some(base)) = (self.cur.clone(), self.base.clone()) else { return };
        let s = self.strokes_of(&f);
        let refine = self.current();
        let key1 = format!("{f:?}|{:?}|{:?}|{:?}|{}", s.erase, s.cut, refine.detect, refine.detailed);
        if let Some((k, r)) = self.pending.lock().unwrap().take() {
            match r {
                Ok(h) => {
                    self.stage = Some((k, h));
                    self.err = None;
                }
                Err(e) => self.err = Some(e),
            }
        }
        if self.stage.as_ref().is_none_or(|(k, _)| *k != key1) {
            // uma de cada vez; um pedido que deu erro não é repetido até algo mudar
            if !self.busy.load(Ordering::Relaxed) && self.wanted != key1 {
                self.wanted = key1.clone();
                self.busy.store(true, Ordering::Relaxed);
                let (pending, busy, ctx) = (self.pending.clone(), self.busy.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let r = crate::bgremove::erase_objects(&base, &s, &|| false).and_then(|img| {
                        let (raw, flat) = crate::bgremove::raw_mask(&img, refine.detect, refine.detailed)?;
                        let objects = if s.cut.is_empty() { None } else { Some(crate::segment::objects(&img, &s.cut)?) };
                        Ok(Heavy { img, raw, flat, objects })
                    });
                    *pending.lock().unwrap() = Some((key1, r));
                    busy.store(false, Ordering::Relaxed);
                    ctx.request_repaint();
                });
            }
            return;
        }
        let Some((_, h)) = &self.stage else { return };
        let key2 = format!("{key1}|{refine:?}|{:?}|{:?}|{:?}", s.keep, s.remove, self.bg);
        if key2 == self.tex_key {
            return;
        }
        let (w, ih) = h.img.dimensions();
        let keep = (!s.keep.is_empty()).then(|| crate::bgremove::paint_mask(w, ih, &s.keep));
        let mut remove = (!s.remove.is_empty()).then(|| crate::bgremove::paint_mask(w, ih, &s.remove));
        if let Some(o) = &h.objects {
            remove = Some(crate::bgremove::merge(remove, o.clone()));
        }
        let mut mask = crate::bgremove::refine(&h.raw, &refine, h.flat.is_some(), keep.as_ref(), remove.as_ref());
        let mut img = h.img.clone();
        if let Some(bg) = &h.flat {
            crate::bgremove::clean_edge(&mut img, &mut mask, bg);
        }
        let out = compose(&img, &mask, if self.only_erase { Background::Transparente } else { self.bg });
        self.tex = Some(texture(ctx, "fundo_resultado", &out));
        self.tex_key = key2;
    }

    pub fn ui(&mut self, ui: &mut Ui, p: &Palette) {
        let title = "Remover fundo";
        widgets::header(ui, p, title, "Tire o fundo de fotos com IA, no seu PC e sem internet.");
        self.open(ui.ctx());
        self.update_preview(ui.ctx());
        let running = self.job.state().running;
        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, Sense::hover());
        let (files_r, preview_r, panel_r) = widgets::workspace(area, 360.0);
        // arquivos
        widgets::files_in(ui, p, files_r, &mut self.queue, None, None);
        // prévia: pincel em cima, a imagem com zoom embaixo
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(preview_r).layout(widgets::down()), |ui| {
            ui.horizontal_wrapped(|ui| {
                segmented(ui, p, &mut self.brush, &[(Brush::Ver, "Só ver"), (Brush::Manter, "Manter"), (Brush::Tirar, "Tirar"), (Brush::Recortar, "Remover objeto"), (Brush::Objeto, "Preencher (IA)")]);
                ui.add_space(6.0);
                if !matches!(self.brush, Brush::Ver | Brush::Recortar) {
                    ui.add(crate::widgets::Slider::new(&mut self.brush_size, 4.0..=120.0).show_value(false)).on_hover_text(tr("Tamanho do pincel"));
                }
                let has = self.cur.as_ref().is_some_and(|f| self.strokes.get(f).is_some_and(|v| !v.is_empty()));
                let icon = |ui: &mut Ui, g: char, tip: &str, on: bool| {
                    ui.add_enabled(on, egui::Button::image(crate::ico::img(g, 15.0)).min_size(vec2(32.0, 30.0))).on_hover_text(tr(tip)).clicked()
                };
                if icon(ui, '\u{E7A7}', "Desfazer a última pincelada", has && !running) {
                    if let Some(v) = self.cur.as_ref().and_then(|f| self.strokes.get_mut(f)) {
                        v.pop();
                    }
                }
                if icon(ui, '\u{E74D}', "Apagar todas as pinceladas", has && !running) {
                    if let Some(f) = &self.cur {
                        self.strokes.remove(f);
                    }
                }
                if ui.add(egui::Button::image(crate::ico::img('\u{E7B3}', 15.0)).min_size(vec2(32.0, 30.0)).selected(self.show_original)).on_hover_text(tr("Ver o original")).clicked() {
                    self.show_original = !self.show_original;
                }
            });
            ui.add_space(4.0);
            let canvas = ui.available_rect_before_wrap();
            ui.allocate_rect(canvas, Sense::hover());
            self.canvas(ui, p, running, canvas);
        });
        // ajustes: rolam sozinhos; salvar e o botão ficam sempre à vista, embaixo
        let footer_h = 96.0;
        let body = Rect::from_min_max(panel_r.min, egui::pos2(panel_r.max.x, panel_r.max.y - footer_h));
        let foot = Rect::from_min_max(egui::pos2(panel_r.min.x, panel_r.max.y - footer_h + 8.0), panel_r.max);
        ui.painter().rect_filled(panel_r, 8, p.card);
        ui.painter().rect_stroke(panel_r, 8, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(body.shrink(12.0)).layout(widgets::down()), |ui| {
            egui::ScrollArea::vertical().id_salt("fundo_ajustes").auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(ui.available_width() - 8.0);
                self.settings(ui, p);
            });
        });
        ui.painter().line_segment([egui::pos2(foot.min.x + 12.0, foot.min.y - 4.0), egui::pos2(foot.max.x - 12.0, foot.min.y - 4.0)], Stroke::new(1.0f32, p.border));
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(foot.shrink2(vec2(12.0, 4.0))).layout(widgets::down()), |ui| {
            self.out.ui_compact(ui, p);
            ui.add_space(4.0);
            let marked = self.strokes.values().flatten().any(|(k, d)| *k != Brush::Manter && !d.is_empty());
            let ready = !self.queue.files.is_empty() && (!self.only_erase || marked);
            match widgets::action_footer(ui, p, &self.job, if self.only_erase { "Remover o que marquei" } else { "Remover fundo" }, ready) {
                Act::Start => self.start(ui.ctx(), title),
                Act::Cancel => self.job.cancel(),
                Act::None => {}
            }
        });
    }

    /// O painel de ajustes: o básico à vista, o ajuste fino recolhido; explicações no ⓘ.
    fn settings(&mut self, ui: &mut Ui, p: &Palette) {
        widgets::field(ui, p, "Fundo novo", None, |ui| {
            ui.horizontal(|ui| {
                let [r, g, b] = self.bg_color;
                let mut kind = match self.bg {
                    Background::Transparente => 0,
                    Background::Cor(255, 255, 255) => 1,
                    Background::Cor(0, 0, 0) => 2,
                    Background::Cor(..) => 3,
                };
                if segmented(ui, p, &mut kind, &[(0, "Transparente"), (1, "Branco"), (2, "Preto"), (3, "Cor")]) {
                    self.bg = match kind {
                        0 => Background::Transparente,
                        1 => Background::Cor(255, 255, 255),
                        2 => Background::Cor(0, 0, 0),
                        _ => Background::Cor(r, g, b),
                    };
                }
                if kind == 3 && ui.color_edit_button_srgb(&mut self.bg_color).changed() {
                    let [r, g, b] = self.bg_color;
                    self.bg = Background::Cor(r, g, b);
                }
            });
        });
        widgets::field(ui, p, "O que fazer", Some("\"Só o que eu marcar\" não tira o fundo: só sai o que você pintar com \"Tirar\", \"Remover objeto\" ou \"Preencher (IA)\"."), |ui| {
            segmented(ui, p, &mut self.only_erase, &[(false, "Tirar o fundo"), (true, "Só o que eu marcar")]);
        });
        if !self.only_erase {
            widgets::field(ui, p, "Achar o objeto", Some("Automático: fundo de uma cor só (logos, ícones, desenhos) vai pela cor; fotos, pela IA."), |ui| {
                segmented(ui, p, &mut self.refine.detect, &[(Detect::Auto, "Automático"), (Detect::Ia, "IA (fotos)"), (Detect::Cor, "Cor do fundo")]);
            });
            widgets::field(ui, p, "Recorte", Some(crate::bgremove::DETAILED_NOTE), |ui| {
                segmented(ui, p, &mut self.refine.detailed, &[(false, "Normal"), (true, "Detalhado (lento)")]);
            });
            if self.refine.detailed && !crate::ai::is_installed(&crate::bgremove::BIREFNET) {
                hint(ui, p, "Baixa o modelo (224 MB) na primeira vez.");
            }
            ui.add_space(6.0);
            egui::CollapsingHeader::new(RichText::new(tr("Ajuste fino")).family(bold()).size(13.5).color(p.text)).id_salt("fundo_ajuste_fino").default_open(false).show(ui, |ui| {
                widgets::field(ui, p, "Interior do objeto", Some("Num desenho de contorno, \"Manter\" guarda as partes escuras de dentro; \"Tirar\" vaza buracos, como o miolo da letra O. Se o contorno tiver um vão, pinte \"Manter\" sobre ele para fechar."), |ui| {
                    segmented(ui, p, &mut self.refine.interior, &[(Interior::Auto, "Automático"), (Interior::Manter, "Manter"), (Interior::Tirar, "Tirar")]);
                });
                widgets::field(ui, p, "Borda", None, |ui| {
                    segmented(ui, p, &mut self.refine.hard, &[(true, "Definida"), (false, "Suave (cabelo, pelos)")]);
                });
                widgets::field(ui, p, "Precisão", Some("Mais alta corta mais (só o que é com certeza o assunto); mais baixa mantém mais (sombras, fios soltos)."), |ui| {
                    ui.add(crate::widgets::Slider::new(&mut self.refine.precision, 0.0..=100.0).step_by(1.0).max_decimals(0).suffix(" %"));
                });
                widgets::field(ui, p, "Ajustar a borda", Some("Positivo engrossa o recorte; negativo afina."), |ui| {
                    ui.add(crate::widgets::Slider::new(&mut self.refine.grow, -20..=20).suffix(" px"));
                });
                widgets::field(ui, p, "Suavizar a borda", None, |ui| {
                    ui.add(crate::widgets::Slider::new(&mut self.refine.feather, 0.0..=20.0).step_by(0.5).max_decimals(1).suffix(" px"));
                });
                ui.add_space(4.0);
                widgets::check(ui, &mut self.refine.antialias, tr("Borda lisa, sem \"escadinha\""));
                ui.add_space(4.0);
                if widgets::secondary(ui, p, "Voltar ao padrão", self.refine != Refine::default()) {
                    self.refine = Refine::default();
                }
            });
        }
        // modelos que ainda vão ser baixados (só quando a ferramenta que usa está em jogo)
        if self.strokes.values().flatten().any(|(k, _)| *k == Brush::Objeto) && !crate::ai::is_installed(&crate::inpaint::MODEL) {
            hint(ui, p, "\"Preencher (IA)\" baixa o modelo LaMa (208 MB) na primeira vez.");
        }
        if (self.brush == Brush::Recortar || self.strokes.values().flatten().any(|(k, _)| *k == Brush::Recortar)) && !crate::ai::is_installed(&crate::segment::ENCODER) {
            hint(ui, p, "\"Remover objeto\" baixa o modelo SlimSAM na primeira vez.");
        }
    }

    fn start(&mut self, ctx: &egui::Context, title: &'static str) {
        let files = self.queue.files.clone();
        let strokes: HashMap<PathBuf, Strokes> = files.iter().map(|f| (f.clone(), self.strokes_of(f))).collect();
        let (out, bg, refine, only) = (self.out.path.clone(), self.bg, self.current(), self.only_erase);
        self.job.start(ctx, move |ctl| {
            run_batch(ctl, title, &files, |src, progress| {
                let s = strokes.get(src).cloned().unwrap_or_default();
                // saiu algo sem nada no lugar: a imagem fica com transparência
                let holes = !s.remove.is_empty() || !s.cut.is_empty();
                if only && !holes && s.erase.is_empty() {
                    return Err(tr("nada marcado nesta imagem."));
                }
                let img = crate::imaging::load(src)?;
                progress(0.1);
                let rgb = crate::bgremove::erase_objects(&img.to_rgb8(), &s, &|| ctl.cancelled())?;
                progress(0.5);
                let (w, h) = rgb.dimensions();
                let (clean, mask) = crate::bgremove::cut(&rgb, &refine, &s)?;
                progress(0.8);
                let transparent = if only { holes } else { bg == Background::Transparente };
                let rgba = compose(&clean, &mask, if transparent { Background::Transparente } else if only { Background::Cor(0, 0, 0) } else { bg });
                let ext = if transparent { "png" } else if matches!(crate::tools::ext_lower(src).as_str(), "jpg" | "jpeg") { "jpg" } else { "png" };
                let dst = crate::tools::unique_path(crate::tools::out_path(src, out.as_deref(), if only { "_apagado" } else { "_sem_fundo" }, ext));
                let saved = if ext == "jpg" { image::DynamicImage::ImageRgba8(rgba).to_rgb8().save(&dst) } else { rgba.save(&dst) };
                saved.map_err(|e| format!("não foi possível salvar: {e}"))?;
                let kept = mask.pixels().filter(|a| a[0] > 127).count() as f64 / mask.len().max(1) as f64 * 100.0;
                let info = if only { format!("{w}×{h}") } else { format!("fundo removido • {kept:.0}% da imagem mantida") };
                Ok((info, dst))
            });
            if ctl.cancelled() {
                ctl.log(LogKind::Info, "Cancelado.");
            }
        });
    }

    /// Prévia grande, com zoom, onde se pinta.
    fn canvas(&mut self, ui: &mut Ui, p: &Palette, running: bool, rect: Rect) {
        let resp = ui.interact(rect, egui::Id::new("fundo_previa"), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8, p.input);
        let Some(base) = &self.base else {
            let t = self.err.clone().unwrap_or_else(|| tr("Adicione uma imagem para começar."));
            painter.text(rect.center(), Align2::CENTER_CENTER, t, FontId::proportional(14.0), if self.err.is_some() { p.accent } else { p.muted });
            return;
        };
        let (bw, bh) = (base.width() as f32, base.height() as f32);
        let (iw, ih) = self.orig_size.unwrap_or((bw, bh));
        let looking = self.brush == Brush::Ver;
        let r = self.zoom.update(ui, rect, (iw, ih), &resp, looking, looking);
        let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        let tex = if self.show_original { self.tex_orig.clone() } else { self.tex.clone().or_else(|| self.tex_orig.clone()) };
        if !self.show_original && self.tex.is_some() && (self.only_erase || self.bg == Background::Transparente) {
            widgets::checkerboard(&painter, r.intersect(rect));
        }
        if let Some(t) = tex {
            painter.image(t.id(), r, uv, Color32::WHITE);
        }
        let waiting = !self.show_original && (self.tex.is_none() || self.busy.load(Ordering::Relaxed));
        // pintar (em proporções da imagem); com espaço ou o botão do meio, a vista anda em vez de pintar
        if !running && !looking && !self.zoom.panning {
            if let (Some(f), Some(pos)) = (self.cur.clone(), resp.interact_pointer_pos().filter(|q| r.contains(*q) && rect.contains(*q))) {
                if ui.input(|i| i.pointer.primary_down() || i.pointer.primary_released()) {
                    let list = self.strokes.entry(f).or_default();
                    if resp.drag_started() || resp.clicked() || list.last().is_none_or(|(k, _)| *k != self.brush) {
                        list.push((self.brush, Vec::new()));
                    }
                    if resp.dragged() || resp.clicked() || resp.drag_started() {
                        let d = Dot { x: (pos.x - r.left()) / r.width(), y: (pos.y - r.top()) / r.height(), r: self.brush_size / 2.0 / r.width() };
                        let last = &mut list.last_mut().unwrap().1;
                        // pontos no meio, para o traço não ficar com buracos ao arrastar rápido
                        if let Some(prev) = last.last().copied() {
                            let (dx, dy) = (d.x - prev.x, (d.y - prev.y) * r.height() / r.width());
                            let steps = ((dx * dx + dy * dy).sqrt() / (d.r * 0.5).max(1e-4)).ceil() as usize;
                            for k in 1..steps.min(200) {
                                let t = k as f32 / steps as f32;
                                last.push(Dot { x: prev.x + (d.x - prev.x) * t, y: prev.y + (d.y - prev.y) * t, r: d.r });
                            }
                        }
                        last.push(d);
                    }
                }
            }
            if let Some(h) = resp.hover_pos().filter(|h| r.contains(*h)) {
                if self.brush != Brush::Recortar {
                    painter.circle_stroke(h, self.brush_size / 2.0, Stroke::new(1.5f32, p.accent));
                }
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
        }
        // traços por cima: verde = manter, vermelho = tirar, cinza = objeto a apagar; os cliques viram um ponto
        if !self.show_original {
            if let Some(list) = self.cur.as_ref().and_then(|f| self.strokes.get(f)) {
                for (kind, dots) in list {
                    let c = match kind {
                        Brush::Manter => p.ok,
                        Brush::Tirar => p.accent,
                        _ => p.muted,
                    };
                    let c = Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 90);
                    if *kind == Brush::Recortar {
                        for d in dots.iter().step_by(4) {
                            painter.circle_stroke(egui::pos2(r.left() + d.x * r.width(), r.top() + d.y * r.height()), 4.0, Stroke::new(2.0f32, p.accent));
                        }
                        continue;
                    }
                    for d in dots {
                        painter.circle_filled(egui::pos2(r.left() + d.x * r.width(), r.top() + d.y * r.height()), d.r * r.width(), c);
                    }
                }
            }
        }
        painter.rect_stroke(r, 0, Stroke::new(1.0f32, p.border), StrokeKind::Outside);
        // o que o pincel faz, numa linha só, no canto
        let tip = match self.brush {
            Brush::Ver => None,
            Brush::Manter => Some("Pinte o que deve ficar"),
            Brush::Tirar => Some("Pinte o que deve sair"),
            Brush::Recortar => Some("Clique num objeto para tirá-lo"),
            Brush::Objeto => Some("Pinte o que a IA deve apagar e preencher"),
        };
        let mut y = rect.min.y + 10.0;
        // no celular, o modelo é baixado no primeiro uso: a prévia espera por ele
        let waiting_text = match crate::bgremove::downloading() {
            Some(f) => format!("{} {:.0}%", tr("Baixando o modelo de recorte…"), f * 100.0),
            None => tr("Atualizando a prévia…"),
        };
        for t in tip.into_iter().map(tr).chain(waiting.then_some(waiting_text)) {
            let g = painter.layout_no_wrap(t, FontId::new(12.0, bold()), Color32::WHITE);
            let b = egui::Rect::from_min_size(egui::pos2(rect.min.x + 10.0, y), g.size() + vec2(16.0, 8.0));
            let b = if widgets::rtl() { widgets::mirror(b, rect) } else { b };
            painter.rect_filled(b, 6, Color32::from_black_alpha(160));
            painter.galley(b.min + vec2(8.0, 4.0), g, Color32::WHITE);
            y += b.height() + 6.0;
        }
        if waiting {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
        self.zoom.bar(ui, p, rect);
    }
}

/// Junta a imagem e a máscara: transparente ou sobre uma cor.
fn compose(img: &RgbImage, mask: &GrayImage, bg: Background) -> RgbaImage {
    RgbaImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        let a = mask.get_pixel(x, y)[0] as u32;
        match bg {
            Background::Transparente => image::Rgba([p[0], p[1], p[2], a as u8]),
            Background::Cor(r, g, b) => {
                let mix = |c: u8, k: u8| ((c as u32 * a + k as u32 * (255 - a)) / 255) as u8;
                image::Rgba([mix(p[0], r), mix(p[1], g), mix(p[2], b), 255])
            }
        }
    })
}

fn texture(ctx: &egui::Context, name: &str, img: &RgbaImage) -> egui::TextureHandle {
    let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
    ctx.load_texture(name, ci, egui::TextureOptions::LINEAR)
}
