//! Componentes de interface reutilizados pelas telas.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

use eframe::egui::{
    self, Align, Align2, Button, Color32, ColorImage, CursorIcon, FontId, Frame, Layout, Margin, ProgressBar,
    Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, vec2,
};

use crate::imaging;
use crate::job::{Job, LogKind};
use crate::theme::{Palette, bold};
use crate::tools;

// ---------------------------------------------------------------- básicos

/// Margem dos campos de texto: com ela o campo tem a mesma altura que botões e menus (30px; 26 no Fluent).
pub fn field_margin() -> Margin {
    if fluent() { Margin::symmetric(8, 4) } else { Margin::symmetric(8, 6) }
}

/// `egui::Slider` com o desenho do Fluent: trilho fino, parte cheia na cor de destaque e o botão redondo com um
/// anel (na interface clássica, o slider de sempre). Mesmos métodos do egui que as telas usam.
pub struct Slider<'a>(egui::Slider<'a>);

impl<'a> Slider<'a> {
    pub fn new<Num: egui::emath::Numeric>(value: &'a mut Num, range: std::ops::RangeInclusive<Num>) -> Self {
        Self(egui::Slider::new(value, range))
    }
    /// Só mexe no valor quando o usuário mexe (o egui arredonda e limita já ao desenhar).
    pub fn on_edit_only(self) -> Self {
        Self(self.0.clamping(egui::SliderClamping::Edits))
    }
    pub fn suffix(self, s: impl ToString) -> Self {
        Self(self.0.suffix(s))
    }
    pub fn fixed_decimals(self, n: usize) -> Self {
        Self(self.0.fixed_decimals(n))
    }
    pub fn max_decimals(self, n: usize) -> Self {
        Self(self.0.max_decimals(n))
    }
    pub fn step_by(self, step: f64) -> Self {
        Self(self.0.step_by(step))
    }
    pub fn show_value(self, show: bool) -> Self {
        Self(self.0.show_value(show))
    }
    pub fn logarithmic(self, log: bool) -> Self {
        Self(self.0.logarithmic(log))
    }
    pub fn integer(self) -> Self {
        Self(self.0.integer())
    }
    pub fn trailing_fill(self, fill: bool) -> Self {
        Self(self.0.trailing_fill(fill))
    }
}

impl egui::Widget for Slider<'_> {
    fn ui(self, ui: &mut Ui) -> egui::Response {
        if !fluent() {
            return ui.add(self.0);
        }
        // o egui desenha trilho, parte cheia e botão; depois as formas dele são trocadas pelas do Fluent
        let layer = ui.layer_id();
        let start = ui.ctx().graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0));
        let old = ui.style().clone();
        let avail = ui.available_width();
        {
            let s = ui.style_mut();
            s.spacing.interact_size.y = 22.0;
            // ocupa a linha (até um limite), deixando lugar para o número; a não ser que a tela tenha escolhido a largura
            if s.spacing.slider_width == 220.0 {
                s.spacing.slider_width = (avail - 84.0).clamp(60.0, 300.0);
            }
        }
        let r = ui.add(self.0);
        ui.set_style(old);
        let pal = crate::theme::current();
        let (fill, _, _, track) = crate::theme::control(&pal);
        let on = ui.is_enabled();
        let accent = if on { pal.action } else { pal.muted };
        let hover = r.hovered() || r.dragged();
        let end = ui.ctx().graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0));
        let mut center = None;
        ui.ctx().graphics_mut(|g| {
            let list = g.entry(layer);
            let mut rects = 0;
            for i in start..end {
                list.mutate_shape(egui::layers::ShapeIdx(i), |cs| match &mut cs.shape {
                    egui::Shape::Rect(rs) if center.is_none() && rects < 2 => {
                        rs.fill = if rects == 0 { track } else { accent };
                        rects += 1;
                    }
                    egui::Shape::Circle(c) if center.is_none() => {
                        center = Some(c.center);
                        c.radius = 9.0;
                        c.fill = fill;
                        c.stroke = Stroke::new(1.0f32, if pal.dark { crate::theme::mix(fill, pal.text, 0.12) } else { crate::theme::mix(fill, pal.text, 0.15) });
                    }
                    _ => {}
                });
            }
        });
        if let Some(c) = center {
            ui.painter().circle_filled(c, if hover && on { 6.0 } else { 5.0 }, accent);
        }
        r
    }
}

// ------------------------------------------------- direção (árabe, urdu, persa)
//
// Nos idiomas da direita para a esquerda o layout inteiro é espelhado: menu à direita, rótulos à direita dos
// controles, ação principal à esquerda. As colunas usam `top_down(Align::Max)`, e o egui já faz os
// `ui.horizontal` dentro delas correrem da direita para a esquerda. Layouts explícitos usam os ajudantes abaixo.

pub fn rtl() -> bool {
    crate::i18n::current().rtl
}

/// Linha no sentido da leitura (o `Layout::left_to_right` de sempre).
pub fn fwd(align: Align) -> Layout {
    if rtl() { Layout::right_to_left(align) } else { Layout::left_to_right(align) }
}

/// Linha a partir do fim (o `Layout::right_to_left` de sempre: barras de ação, botões no canto).
pub fn back(align: Align) -> Layout {
    if rtl() { Layout::left_to_right(align) } else { Layout::right_to_left(align) }
}

/// Coluna alinhada pelo começo da leitura.
pub fn down() -> Layout {
    Layout::top_down(if rtl() { Align::Max } else { Align::Min })
}

/// `ui.vertical` que respeita a direção.
pub fn vt<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    ui.allocate_new_ui(egui::UiBuilder::new().layout(down()), add)
}

/// Caixa de seleção com o texto do lado certo (a caixa fica à direita do texto em árabe, urdu e persa).
pub fn check(ui: &mut Ui, value: &mut bool, text: impl Into<egui::WidgetText>) -> egui::Response {
    if !fluent() {
        return check_plain(ui, value, text);
    }
    // Fluent: marcada = caixa cheia na cor de destaque com o ✓ branco (o egui desenha; as cores são trocadas depois)
    let layer = ui.layer_id();
    let start = ui.ctx().graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0));
    let r = check_plain(ui, value, text);
    let end = ui.ctx().graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0));
    let p = crate::theme::current();
    let on = ui.is_enabled();
    let checked = *value;
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        let mut boxed = false;
        for i in start..end {
            list.mutate_shape(egui::layers::ShapeIdx(i), |cs| match &mut cs.shape {
                egui::Shape::Rect(rs) if !boxed => {
                    boxed = true;
                    if checked {
                        rs.fill = if on { p.action } else { p.muted };
                        rs.stroke = Stroke::NONE;
                    } else {
                        rs.fill = Color32::TRANSPARENT;
                        rs.stroke = Stroke::new(1.0f32, p.muted);
                    }
                }
                egui::Shape::Path(ps) if boxed && checked => {
                    ps.stroke = egui::epaint::PathStroke::new(1.6f32, p.on_accent);
                }
                _ => {}
            });
        }
    });
    r
}

fn check_plain(ui: &mut Ui, value: &mut bool, text: impl Into<egui::WidgetText>) -> egui::Response {
    if !rtl() {
        return ui.checkbox(value, text);
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let mut r = ui.add(egui::Checkbox::without_text(value));
        let l = ui.add(egui::Label::new(text).sense(Sense::click())).on_hover_cursor(CursorIcon::PointingHand);
        if l.clicked() && ui.is_enabled() {
            *value = !*value;
            r.mark_changed();
        }
        r.union(l)
    })
    .inner
}

/// `check` só ativo quando `enabled`.
pub fn check_enabled(ui: &mut Ui, enabled: bool, value: &mut bool, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| check(ui, value, text)).inner
}

/// Retângulo espelhado dentro de `outer` (para o que é desenhado à mão).
pub fn mirror(r: Rect, outer: Rect) -> Rect {
    if rtl() { Rect::from_x_y_ranges((outer.left() + outer.right() - r.right())..=(outer.left() + outer.right() - r.left()), r.y_range()) } else { r }
}

// ---------------------------------------------------------- interface 2.0 (Fluent)

/// Interface 2.0 ligada (`CONVER_INTERFACE=2`): os componentes daqui seguem o Fluent do Windows 11.
pub fn fluent() -> bool {
    crate::ui2::enabled()
}

/// Tela de toque (Android, ou `CONVER_TOQUE=1` nas capturas): controles e alvos do tamanho do dedo, sem dicas de teclado.
pub fn touch() -> bool {
    cfg!(target_os = "android") || (crate::captura::active() && std::env::var_os("CONVER_TOQUE").is_some())
}

/// Faixa que rola de lado (ferramentas dos editores): a ponta com mais conteúdo esmaece de leve, e o item cortado nela
/// mostra que há mais. Chame depois de desenhar a `ScrollArea`, com o que ela devolveu.
pub fn scroll_edges(ui: &egui::Ui, out: &egui::scroll_area::ScrollAreaOutput<()>, bg: egui::Color32) {
    let rect = out.inner_rect;
    let offset = out.state.offset.x;
    let max = (out.content_size.x - rect.width()).max(0.0);
    let painter = ui.painter_at(rect);
    for side in [-1.0f32, 1.0] {
        let show = if side < 0.0 { offset > 1.0 } else { offset < max - 1.0 };
        if !show {
            continue;
        }
        let w = 28.0f32.min(rect.width() / 4.0);
        let r = if side < 0.0 { egui::Rect::from_min_size(rect.min, egui::vec2(w, rect.height())) } else { egui::Rect::from_min_size(egui::pos2(rect.max.x - w, rect.min.y), egui::vec2(w, rect.height())) };
        let (a, b) = if side < 0.0 { (bg, egui::Color32::TRANSPARENT) } else { (egui::Color32::TRANSPARENT, bg) };
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(r.left_top(), a);
        mesh.colored_vertex(r.right_top(), b);
        mesh.colored_vertex(r.right_bottom(), b);
        mesh.colored_vertex(r.left_bottom(), a);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(mesh);
    }
}

thread_local! {
    /// Janela estreita (celular em pé): uma coluna e a navegação embaixo.
    static COMPACT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Largura abaixo da qual a casca vira a de celular (a "compact" do Material: 600 dp).
pub const COMPACT_WIDTH: f32 = 600.0;

/// Janela estreita (celular em pé): decidido a cada quadro pela largura, não pelo aparelho.
/// Cartões que no PC se arrastam para a linha do tempo: no toque só o toque vale (arrastar o dedo rola a lista).
pub fn drag_or_click() -> Sense {
    if touch() { Sense::click() } else { Sense::click_and_drag() }
}

pub fn compact() -> bool {
    COMPACT.with(|c| c.get())
}

pub fn set_compact(on: bool) {
    COMPACT.with(|c| c.set(on));
}

thread_local! {
    /// Parte da tela fora das barras do sistema (Android); `None` = a tela toda.
    static SAFE: std::cell::Cell<Option<Rect>> = const { std::cell::Cell::new(None) };
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn set_safe(r: Option<Rect>) {
    SAFE.with(|c| c.set(r));
}

/// Onde desenhar o que cobre a tela (navegador de arquivos, folhas): fora da barra de status e da de gestos.
/// Largura de uma janela de diálogo (`egui::Modal`): a pedida, ou menos numa tela estreita (celular).
pub fn modal_width(ctx: &egui::Context, want: f32) -> f32 {
    want.min(safe_rect(ctx).width() - 48.0).max(200.0)
}

pub fn safe_rect(ctx: &egui::Context) -> Rect {
    SAFE.with(|c| c.get()).unwrap_or_else(|| ctx.screen_rect())
}

/// Duas colunas lado a lado; no celular, uma embaixo da outra.
pub fn side_by_side<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    if compact() { ui.with_layout(down(), add).inner } else { ui.horizontal_top(add).inner }
}

/// Largura da primeira coluna de `side_by_side`: a fração da linha, com um mínimo; no celular, a linha toda.
pub fn col_width(ui: &Ui, frac: f32, min: f32) -> f32 {
    if compact() { ui.available_width() } else { (ui.available_width() * frac).max(min) }
}

thread_local! {
    /// Seção da ferramenta aberta, para o caminho no cabeçalho ("Início › Imagem").
    static CRUMB: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}
thread_local! {
    /// Estrela no cabeçalho: `Some(fixada?)` quando a ferramenta aberta pode ir para a barra lateral.
    static STAR: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}
static STAR_CLICK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_star(star: Option<bool>) {
    STAR.with(|c| c.set(star));
}

/// Se alguém clicou na estrela do cabeçalho (lê e zera).
pub fn take_star_click() -> bool {
    STAR_CLICK.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// Pedido de voltar ao Início, feito pelo caminho no cabeçalho.
static GO_HOME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `None` = sem caminho (boas-vindas).
/// "ÁUDIO" vira "Áudio" (os nomes das seções são em maiúsculas; letras acentuadas também contam).
pub fn capitalize(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut chars = lower.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

pub fn set_crumb(section: Option<&'static str>) {
    CRUMB.with(|c| c.set(section));
}

/// Se alguém clicou em "Início" no cabeçalho (lê e zera).
pub fn take_go_home() -> bool {
    GO_HOME.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// Raio dos cantos: o Fluent usa 8 nos cartões e 4 nos controles.
fn radius(classic: u8, fluent_r: u8) -> u8 {
    if fluent() { fluent_r } else { classic }
}

pub fn card<R>(ui: &mut Ui, p: &Palette, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::default()
        .fill(p.card)
        .stroke(Stroke::new(1.0f32, p.border))
        .corner_radius(radius(12, 8))
        .inner_margin(Margin::same(if fluent() { 12 } else { 14 }))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn header(ui: &mut Ui, p: &Palette, title: &str, subtitle: &str) {
    if fluent() {
        // caminho clicável: Início › Seção
        if let Some(section) = CRUMB.with(|c| c.get()) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let home = ui.add(egui::Label::new(RichText::new(crate::i18n::tr("Início")).size(13.0).color(p.accent)).sense(Sense::click()));
            if home.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                GO_HOME.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            if !section.is_empty() {
                let name = capitalize(&crate::i18n::tr(section));
                ui.label(RichText::new(if rtl() { "‹" } else { "›" }).size(13.0).color(p.muted));
                ui.label(RichText::new(name).size(13.0).color(p.muted));
            }
        });
        }
        match STAR.with(|c| c.get()) {
            Some(fav) => {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), fwd(Align::Center), |ui| {
                    title_label(ui, p, title, subtitle);
                    if star_button(ui, p, fav, 16.0) {
                        STAR_CLICK.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                });
            }
            None => {
                ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), fwd(Align::Center), |ui| title_label(ui, p, title, subtitle));
            }
        }
        ui.add_space(8.0);
        return;
    }
    ui.label(RichText::new(crate::i18n::tr(title)).heading().color(p.text));
    ui.label(RichText::new(crate::i18n::tr(subtitle)).color(p.muted));
    ui.add_space(8.0);
}

/// Título da página (Fluent): a descrição fica no ⓘ ao lado, não num parágrafo embaixo.
fn title_label(ui: &mut Ui, p: &Palette, title: &str, subtitle: &str) {
    // no celular o título é menor e encurta (com "…") em vez de alargar a página e empurrar tudo para fora da tela
    let size = if compact() { 19.0 } else { 22.0 };
    let max = ui.available_width() - if subtitle.is_empty() { 34.0 } else { 62.0 };
    let text = RichText::new(crate::i18n::tr(title)).family(bold()).size(size).color(p.text);
    ui.scope(|ui| {
        ui.set_max_width(max.max(80.0));
        ui.add(egui::Label::new(text).truncate());
    });
    if !subtitle.is_empty() {
        info(ui, p, subtitle);
    }
}

/// Estrela de fixar na barra lateral (cheia quando já está lá).
pub fn star_button(ui: &mut Ui, p: &Palette, fav: bool, size: f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(size + 12.0, size + 12.0), Sense::click());
    star_at(ui, p, rect, fav, resp.hovered(), size);
    let tip = if fav { "Tirar da barra lateral" } else { "Fixar na barra lateral" };
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(crate::i18n::tr(tip)).clicked()
}

/// Desenha a estrela em `rect` (cheia = fixada).
pub fn star_at(ui: &Ui, p: &Palette, rect: egui::Rect, fav: bool, hover: bool, size: f32) {
    if hover {
        ui.painter().rect_filled(rect, 4, p.input);
    }
    let glyph = if fav { '\u{E735}' } else { '\u{E734}' };
    let color = if fav { p.action } else if hover { p.text } else { p.muted };
    crate::ico::text(ui.painter(), rect.center(), egui::Align2::CENTER_CENTER, glyph, size * 0.8, color);
}

pub fn primary(ui: &mut Ui, p: &Palette, text: &str, enabled: bool) -> bool {
    let (fill, color) = if enabled { (p.action, p.on_accent) } else { (p.border, p.muted) };
    let size = if fluent() { 13.5 } else { 15.0 };
    let t = crate::i18n::tr(text);
    let b = match t.strip_prefix('+').filter(|_| fluent()) {
        Some(rest) => Button::image_and_text(crate::ico::img_c("mais", 14.0, color), RichText::new(rest.trim_start()).family(bold()).size(size).color(color)),
        None => Button::new(RichText::new(t).family(bold()).size(size).color(color)),
    };
    let b = b
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(radius(8, 4))
        .min_size(if fluent() { vec2(96.0, 28.0) } else { vec2(150.0, 38.0) })
        .sense(if enabled { Sense::click() } else { Sense::hover() });
    let r = ui.add(b);
    if enabled {
        r.on_hover_cursor(CursorIcon::PointingHand).clicked()
    } else {
        false
    }
}

pub fn secondary(ui: &mut Ui, p: &Palette, text: &str, enabled: bool) -> bool {
    // no Fluent o botão comum é preenchido (um tom acima do fundo), não só contornado
    if fluent() {
        // o preenchimento e a borda vêm do tema (`theme::apply_fluent`), iguais aos de todo botão; "+ Algo" vira
        // o ícone de mais e o texto
        let t = crate::i18n::tr(text);
        let b = match t.strip_prefix('+') {
            Some(rest) => Button::image_and_text(crate::ico::img_c("mais", 14.0, if enabled { p.text } else { p.muted }), RichText::new(rest.trim_start()).color(p.text)),
            None => Button::new(RichText::new(t).color(p.text)),
        };
        return ui.add_enabled(enabled, b.min_size(vec2(0.0, 28.0))).clicked();
    }
    let b = Button::new(RichText::new(crate::i18n::tr(text)).color(p.text))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::new(1.0f32, p.border))
        .corner_radius(radius(8, 4))
        .min_size(vec2(0.0, 32.0));
    ui.add_enabled(enabled, b).clicked()
}

/// Botões lado a lado em que só um fica selecionado.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, p: &Palette, value: &mut T, opts: &[(T, &str)]) -> bool {
    let mut changed = false;
    // quando as opções não cabem na linha (muitas opções, ou textos longos em outro idioma), vira um menu suspenso
    let labels: Vec<String> = opts.iter().map(|(_, l)| crate::i18n::tr(*l)).collect();
    let font = egui::TextStyle::Button.resolve(ui.style());
    let needed: f32 = labels
        .iter()
        .map(|l| ui.fonts(|f| f.layout_no_wrap(l.clone(), font.clone(), p.text).size().x) + 2.0 * ui.spacing().button_padding.x + 2.0)
        .sum::<f32>()
        + 10.0;
    if needed > ui.available_width() {
        let current = opts.iter().position(|(v, _)| *v == *value).map(|i| labels[i].clone()).unwrap_or_default();
        let id = ui.id().with(("segmentado", opts.first().map(|o| o.1).unwrap_or_default()));
        egui::ComboBox::from_id_salt(id).wrap_mode(egui::TextWrapMode::Truncate).selected_text(current).width(ui.available_width().min(300.0) - 4.0).show_ui(ui, |ui| {
            for ((v, _), label) in opts.iter().zip(&labels) {
                if ui.selectable_label(*value == *v, label).clicked() && *value != *v {
                    *value = *v;
                    changed = true;
                }
            }
        });
        return changed;
    }
    let fl = fluent();
    Frame::default()
        .fill(if fl { crate::theme::mix(p.card, if p.dark { Color32::BLACK } else { p.text }, if p.dark { 0.18 } else { 0.04 }) } else { p.input })
        .stroke(if fl { Stroke::NONE } else { Stroke::new(1.0f32, p.border) })
        .corner_radius(radius(9, 5))
        .inner_margin(Margin::same(if fl { 2 } else { 3 }))
        .show(ui, |ui| {
            // a primeira opção fica no começo da leitura (à direita em árabe, urdu e persa)
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (v, label) in opts {
                    let sel = *value == *v;
                    // a escolhida fica em cinábrio suave: o vermelho cheio é só da ação (botão, menu, progresso).
                    // No Fluent ela fica "levantada" (fundo de cartão) com uma barrinha na cor de destaque
                    let text = RichText::new(crate::i18n::tr(*label)).color(p.text);
                    let fill = match (sel, fl) {
                        (true, true) => crate::theme::control(p).0,
                        (true, false) => p.accent_soft,
                        _ => Color32::TRANSPARENT,
                    };
                    let text = if fl && !sel { text.color(p.muted) } else { text };
                    let b = Button::new(if sel && !fl { text.family(bold()) } else { text })
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .corner_radius(radius(6, 3))
                        .min_size(vec2(0.0, if fl { 22.0 } else { 28.0 }));
                    let r = ui.add(b).on_hover_cursor(CursorIcon::PointingHand);
                    if sel && fl {
                        let bar = Rect::from_center_size(egui::pos2(r.rect.center().x, r.rect.bottom() - 1.5), vec2((r.rect.width() - 16.0).clamp(12.0, 40.0), 2.0));
                        ui.painter().rect_filled(bar, 1, p.action);
                    }
                    if r.clicked() && !sel {
                        *value = *v;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// Linha "rótulo: controle" com largura de rótulo fixa.
pub fn row<R>(ui: &mut Ui, p: &Palette, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    // num painel estreito (o de ajustes das ferramentas de imagem), o rótulo vai em cima do controle; no Fluent ele
    // fica na mesma linha quando cabe numa coluna curta
    if fluent() && ui.available_width() < 420.0 {
        let text = crate::i18n::tr(label).trim_end_matches(':').to_string();
        let lw = 96.0;
        let fits = ui.fonts(|f| f.layout_no_wrap(text.clone(), egui::TextStyle::Body.resolve(ui.style()), p.text).size().x) <= lw - 4.0;
        if fits && ui.available_width() >= 260.0 && !(compact() && rtl()) {
            return ui
                .horizontal(|ui| {
                    ui.allocate_ui_with_layout(vec2(lw, 26.0), fwd(Align::Center), |ui| {
                        ui.set_min_size(vec2(lw, 26.0));
                        ui.label(RichText::new(text).color(p.muted));
                    });
                    // os controles quebram linha na própria coluna (vários seletores ou caixas não passam da borda)
                    ui.horizontal_wrapped(add).inner
                })
                .inner;
        }
        ui.add_space(2.0);
        ui.label(RichText::new(text).color(p.muted));
        return ui.horizontal_wrapped(add).inner;
    }
    if ui.available_width() < 420.0 {
        ui.add_space(4.0);
        ui.label(RichText::new(crate::i18n::tr(label).trim_end_matches(':').to_string()).size(13.0).color(p.text));
        return ui.horizontal_wrapped(add).inner;
    }
    let (w, h) = if fluent() { (130.0, 26.0) } else { (150.0, 30.0) };
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(w, h), fwd(Align::Center), |ui| {
            ui.set_min_size(vec2(w, h));
            ui.set_max_width(w);
            // rótulos longos em outros idiomas quebram linha dentro da coluna, em vez de invadir o controle; no
            // Fluent, sem os dois-pontos e em tom apagado (o valor é que importa)
            let t = crate::i18n::tr(label);
            let t = if fluent() { t.trim_end_matches([':', '：']).to_string() } else { t };
            ui.add(egui::Label::new(RichText::new(t).color(if fluent() { p.muted } else { p.text })).wrap());
        });
        add(ui)
    })
    .inner
}

/// Dica curta embaixo de um ajuste. Fica numa linha só: a explicação inteira aparece ao passar o mouse (texto
/// demais deixava as telas pesadas).
pub fn hint(ui: &mut Ui, p: &Palette, text: &str) {
    // no toque não há "passar o mouse": a dica quebra linha; e as que só falam de teclado e mouse não aparecem
    if touch() {
        // i18n: fora
        const PC: [&str; 9] = ["Ctrl", "Shift", "Alt-", "Alt+", "[ e ]", "mouse", "botão direito", "Enter ", "Delete"];
        // i18n: dentro
        if PC.iter().any(|k| text.contains(k)) {
            return;
        }
        let t = crate::i18n::tr(text);
        ui.add(egui::Label::new(RichText::new(t).size(12.0).color(p.muted)).wrap());
        return;
    }
    let t = crate::i18n::tr(text);
    let r = ui.add(egui::Label::new(RichText::new(&t).size(if fluent() { 12.0 } else { 12.5 }).color(p.muted)).truncate());
    if r.intrinsic_size.is_some_and(|s| s.x > r.rect.width() + 1.0) {
        r.on_hover_text(t);
    }
}

pub fn fit(size: (f32, f32), max: egui::Vec2) -> egui::Vec2 {
    let s = (max.x / size.0).min(max.y / size.1).min(1.0);
    vec2(size.0 * s, size.1 * s)
}

/// Um ⓘ ao lado de um rótulo: a explicação aparece ao passar o mouse, em vez de um parágrafo na tela.
pub fn info(ui: &mut Ui, p: &Palette, tip: &str) -> egui::Response {
    ui.add(crate::ico::img_c("info", 14.0, p.muted).sense(Sense::hover()))
        .on_hover_text(crate::i18n::tr(tip))
}

/// Campo de um painel de ajustes estreito: o rótulo (com ⓘ, se houver explicação) em cima e o controle embaixo.
pub fn field<R>(ui: &mut Ui, p: &Palette, label: &str, tip: Option<&str>, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.label(RichText::new(crate::i18n::tr(label)).size(13.0).color(p.text));
        if let Some(t) = tip {
            info(ui, p, t);
        }
    });
    add(ui)
}

/// Layout das ferramentas de imagem: arquivos à esquerda, prévia no meio e ajustes à direita, ocupando a área toda
/// (a página não rola: a prévia nunca some). Com pouca largura, os arquivos vão para uma faixa em cima da prévia.
/// Devolve (arquivos, prévia, ajustes), já espelhados em árabe, urdu e persa.
pub fn workspace(area: Rect, panel_w: f32) -> (Rect, Rect, Rect) {
    let gap = 12.0;
    // celular em pé: tudo em coluna — arquivos numa faixa, a prévia embaixo dela e os ajustes no resto, na largura toda
    if compact() {
        let fh = FILE_BAR_H;
        let files = Rect::from_min_max(area.min, egui::pos2(area.max.x, area.min.y + fh));
        let ph = ((area.height() - fh) * 0.33).clamp(140.0, 420.0);
        let preview = Rect::from_min_max(egui::pos2(area.min.x, files.max.y + gap), egui::pos2(area.max.x, files.max.y + gap + ph));
        let panel = Rect::from_min_max(egui::pos2(area.min.x, preview.max.y + gap), area.max);
        return (files, preview, panel);
    }
    let panel = Rect::from_min_max(egui::pos2(area.max.x - panel_w, area.min.y), area.max);
    let rest = Rect::from_min_max(area.min, egui::pos2(panel.min.x - gap, area.max.y));
    // a coluna de arquivos só quando sobra bastante prévia; senão, uma barra fina em cima (`file_bar`)
    let (files, preview) = if rest.width() >= 920.0 {
        let fw = 210.0;
        (Rect::from_min_max(rest.min, egui::pos2(rest.min.x + fw, rest.max.y)), Rect::from_min_max(egui::pos2(rest.min.x + fw + gap, rest.min.y), rest.max))
    } else {
        let fh = FILE_BAR_H;
        (Rect::from_min_max(rest.min, egui::pos2(rest.max.x, rest.min.y + fh)), Rect::from_min_max(egui::pos2(rest.min.x, rest.min.y + fh + gap), rest.max))
    };
    if rtl() { (mirror(files, area), mirror(preview, area), mirror(panel, area)) } else { (files, preview, panel) }
}

/// As áreas de uma ferramenta no layout de prévia fixa: arquivos, prévia, ajustes (rolam) e o pé dos ajustes
/// (salvar em e o botão, sempre à vista).
pub struct Ws {
    pub files: Rect,
    pub preview: Rect,
    pub body: Rect,
    pub foot: Rect,
}

/// Ocupa o resto da tela com o layout de prévia fixa e desenha o cartão do painel de ajustes.
pub fn ws_begin(ui: &mut Ui, p: &Palette, foot_h: f32) -> Ws {
    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, Sense::hover());
    let (files, preview, panel) = workspace(area, 360.0);
    ui.painter().rect_filled(panel, 8, p.card);
    ui.painter().rect_stroke(panel, 8, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
    let body = Rect::from_min_max(panel.min, egui::pos2(panel.max.x, panel.max.y - foot_h)).shrink(12.0);
    let foot = Rect::from_min_max(egui::pos2(panel.min.x, panel.max.y - foot_h + 8.0), panel.max).shrink2(vec2(12.0, 4.0));
    ui.painter().line_segment([egui::pos2(foot.min.x, foot.min.y - 6.0), egui::pos2(foot.max.x, foot.min.y - 6.0)], Stroke::new(1.0f32, p.border));
    Ws { files, preview, body, foot }
}

pub fn ws_at<R>(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect).layout(down()), add).inner
}

/// Os ajustes, rolando sozinhos dentro do painel.
pub fn ws_body<R>(ui: &mut Ui, rect: Rect, id: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ws_at(ui, rect, |ui| {
        egui::ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width() - 8.0);
                add(ui)
            })
            .inner
    })
}

/// O pé do painel: onde salvar e o botão (com situação, progresso e o último erro).
pub fn ws_foot(ui: &mut Ui, p: &Palette, ws: &Ws, out: &mut OutDir, job: &Job, label: &str, ready: bool) -> Act {
    ws_at(ui, ws.foot, |ui| {
        out.ui_compact(ui, p);
        ui.add_space(4.0);
        action_footer(ui, p, job, label, ready)
    })
}

/// Altura da barra de arquivos da janela estreita.
pub const FILE_BAR_H: f32 = 40.0;

/// Os arquivos na área deles: a lista, numa coluna; a barra fina, numa faixa.
pub fn ws_files(ui: &mut Ui, p: &Palette, ws: &Ws, q: &mut FileQueue, thumbs: Option<&Thumbs>, durs: Option<&Durations>) {
    files_in(ui, p, ws.files, q, thumbs, durs);
}

pub fn files_in(ui: &mut Ui, p: &Palette, rect: Rect, q: &mut FileQueue, thumbs: Option<&Thumbs>, durs: Option<&Durations>) {
    if rect.height() <= FILE_BAR_H + 1.0 {
        ws_at(ui, rect, |ui| file_bar(ui, p, rect, q));
    } else {
        let h = (rect.height() - 78.0).max(40.0);
        ws_at(ui, rect, |ui| file_list(ui, p, q, thumbs, durs, h));
    }
}

/// Os arquivos numa linha só (janela estreita): o escolhido num menu, e ícones para adicionar, colar, tirar e limpar.
pub fn file_bar(ui: &mut Ui, p: &Palette, rect: Rect, q: &mut FileQueue) {
    q.poll();
    ui.painter().rect_filled(rect, 8, p.card);
    ui.painter().rect_stroke(rect, 8, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
    let inner = rect.shrink2(vec2(8.0, 5.0));
    ws_at(ui, inner, |ui| {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let n = q.files.len();
            ui.with_layout(back(Align::Center), |ui| {
                let icon = |ui: &mut Ui, g: char, tip: &str, on: bool| {
                    ui.add_enabled(on, Button::image(crate::ico::img(g, 15.0)).frame(false).min_size(vec2(28.0, 28.0))).on_hover_text(crate::i18n::tr(tip)).clicked()
                };
                if icon(ui, '\u{E74D}', "Limpar a lista", n > 0) {
                    q.files.clear();
                    q.selected = 0;
                }
                if icon(ui, '\u{E711}', "Tirar este arquivo da lista", n > 0) && q.selected < n {
                    q.files.remove(q.selected);
                    q.selected = q.selected.min(q.files.len().saturating_sub(1));
                }
                if q.reorder && n > 1 {
                    let s = q.selected;
                    if icon(ui, '\u{E74B}', "Mover para baixo", s + 1 < n) {
                        q.files.swap(s, s + 1);
                        q.selected += 1;
                    }
                    if icon(ui, '\u{E74A}', "Mover para cima", s > 0) {
                        q.files.swap(s, s - 1);
                        q.selected -= 1;
                    }
                }
                if q.takes_images() && icon(ui, '\u{E77F}', "Colar (Ctrl+V)", true) {
                    q.paste();
                }
                if icon(ui, '\u{E710}', "Adicionar arquivos", true) {
                    q.pick();
                }
                ui.with_layout(fwd(Align::Center), |ui| {
                    if n == 0 {
                        let empty = if touch() { "Toque em + para escolher arquivos" } else { "Solte arquivos aqui ou clique em +" };
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tr(empty)).size(13.0).color(p.muted)).truncate());
                        return;
                    }
                    let name = |f: &PathBuf| f.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    let cur = q.selected.min(n - 1);
                    let text = if n > 1 { format!("{}/{n}   {}", cur + 1, name(&q.files[cur])) } else { name(&q.files[cur]) };
                    egui::ComboBox::from_id_salt("barra_arquivos")
                        .selected_text(text)
                        .wrap_mode(egui::TextWrapMode::Truncate)
                        .width(ui.available_width().max(60.0))
                        .show_ui(ui, |ui| {
                            for (i, f) in q.files.iter().enumerate() {
                                ui.selectable_value(&mut q.selected, i, name(f));
                            }
                        });
                });
            });
        });
    });
}

/// Uma imagem na prévia com zoom (e a barra do zoom). `size` é o tamanho de verdade (para o 100%; sem ele, o da
/// textura). Devolve onde a imagem ficou e a resposta do mouse, para desenhar ou pintar por cima.
#[allow(clippy::too_many_arguments)]
pub fn zoom_image(ui: &mut Ui, p: &Palette, zoom: &mut ZoomView, rect: Rect, tex: Option<&TextureHandle>, size: Option<(f32, f32)>, checker: bool, empty: &str, drag_pans: bool, double_click: bool) -> Option<(Rect, egui::Response)> {
    let resp = ui.interact(rect, ui.id().with(("previa_zoom", rect.min.x as i32, rect.min.y as i32)), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 8, p.input);
    let Some(tex) = tex else {
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, crate::i18n::tr(empty), FontId::proportional(14.0), p.muted);
        return None;
    };
    let ts = tex.size_vec2();
    let r = zoom.update(ui, rect, size.unwrap_or((ts.x, ts.y)), &resp, drag_pans, double_click);
    if checker {
        checkerboard(&painter, r.intersect(rect));
    }
    painter.image(tex.id(), r, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
    painter.rect_stroke(r, 0, Stroke::new(1.0f32, p.border), StrokeKind::Outside);
    zoom.bar(ui, p, rect);
    Some((r, resp))
}

/// Uma etiqueta escura no canto de cima da prévia (o que o pincel faz, tamanho do resultado, "atualizando…").
/// `slot` conta de cima para baixo.
pub fn preview_chip(ui: &Ui, rect: Rect, slot: usize, text: &str) {
    let painter = ui.painter_at(rect);
    let g = painter.layout_no_wrap(crate::i18n::tr(text), FontId::new(12.0, bold()), Color32::WHITE);
    let b = Rect::from_min_size(egui::pos2(rect.min.x + 10.0, rect.min.y + 10.0 + slot as f32 * 30.0), g.size() + vec2(16.0, 8.0));
    let b = if rtl() { mirror(b, rect) } else { b };
    painter.rect_filled(b, 6, Color32::from_black_alpha(160));
    painter.galley(b.min + vec2(8.0, 4.0), g, Color32::WHITE);
}

// ---------------------------------------------------------- prévia com zoom

/// Zoom e arrasto da prévia de uma imagem, igual em todas as ferramentas: roda do mouse (em volta do ponteiro),
/// Ctrl+0 ajusta, Ctrl+1 mostra o tamanho real, dois cliques alternam, botão do meio ou espaço + arrastar movem.
#[derive(Default, Clone)]
pub struct ZoomView {
    /// `None` = ajustada à área.
    zoom: Option<f32>,
    pan: egui::Vec2,
    fit_k: f32,
    /// Movendo a vista agora (espaço apertado ou botão do meio): quem desenha por cima não deve pintar.
    pub panning: bool,
}

impl ZoomView {
    pub fn reset(&mut self) {
        self.zoom = None;
        self.pan = egui::Vec2::ZERO;
    }

    fn scale(&self) -> f32 {
        self.zoom.unwrap_or(self.fit_k)
    }

    fn zoom_to(&mut self, k: f32, around: egui::Vec2) {
        let old = self.scale().max(1e-4);
        let k = k.clamp(self.fit_k.min(1.0) * 0.5, 8.0);
        self.pan += around - around * (k / old);
        self.zoom = Some(k);
    }

    /// Atualiza com o mouse e o teclado e devolve onde a imagem (de `img` pixels) fica na tela; ela pode passar da
    /// área (desenhe com um painter cortado nela). `drag_pans`: arrastar com o botão esquerdo também move (quando
    /// não há pincel); `double_click`: dois cliques alternam entre ajustar e 100%.
    pub fn update(&mut self, ui: &Ui, area: Rect, img: (f32, f32), resp: &egui::Response, drag_pans: bool, double_click: bool) -> Rect {
        let img = (img.0.max(1.0), img.1.max(1.0));
        self.fit_k = ((area.width() - 16.0) / img.0).min((area.height() - 16.0) / img.1).clamp(1e-4, 1.0);
        let hovered = resp.hovered();
        if hovered {
            let (scroll, pinch, hover) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta(), i.pointer.hover_pos()));
            let f = pinch * (scroll * 0.0018).exp();
            if (f - 1.0).abs() > 1e-4 {
                let around = hover.map(|h| h - (area.center() + self.pan)).unwrap_or_default();
                self.zoom_to(self.scale() * f, around);
            }
            let (fit, real) = ui.ctx().input_mut(|i| (i.consume_key(egui::Modifiers::COMMAND, egui::Key::Num0), i.consume_key(egui::Modifiers::COMMAND, egui::Key::Num1)));
            if fit {
                self.reset();
            }
            if real {
                self.zoom_to(1.0, egui::Vec2::ZERO);
            }
        }
        if double_click && resp.double_clicked() {
            if self.zoom.is_none() {
                let around = resp.interact_pointer_pos().map(|h| h - (area.center() + self.pan)).unwrap_or_default();
                self.zoom_to(1.0, around);
            } else {
                self.reset();
            }
        }
        let space = ui.input(|i| i.key_down(egui::Key::Space)) && !ui.ctx().wants_keyboard_input();
        let middle = resp.dragged_by(egui::PointerButton::Middle);
        self.panning = space || middle;
        let moving = middle || (resp.dragged_by(egui::PointerButton::Primary) && (space || drag_pans));
        if moving && self.zoom.is_some() {
            self.pan += resp.drag_delta();
        }
        if hovered && (space || (drag_pans && self.zoom.is_some())) {
            ui.ctx().set_cursor_icon(if moving { CursorIcon::Grabbing } else { CursorIcon::Grab });
        }
        if self.zoom.is_none() {
            self.pan = egui::Vec2::ZERO;
        }
        // a imagem não sai inteira da área
        let k = self.scale();
        let size = vec2(img.0 * k, img.1 * k);
        let lim = ((size - area.size()) / 2.0).max(egui::Vec2::ZERO) + vec2(40.0, 40.0);
        self.pan = self.pan.clamp(-lim, lim);
        Rect::from_center_size(area.center() + self.pan, size)
    }

    /// Barra − % + Ajustar no canto de baixo da prévia.
    pub fn bar(&mut self, ui: &mut Ui, p: &Palette, area: Rect) {
        let bar = Rect::from_min_size(egui::pos2(area.max.x - 196.0, area.max.y - 38.0), vec2(186.0, 30.0));
        let bar = if rtl() { mirror(bar, area) } else { bar };
        ui.painter().rect_filled(bar, 6, p.card);
        ui.painter().rect_stroke(bar, 6, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(bar.shrink2(vec2(6.0, 3.0))).layout(Layout::left_to_right(Align::Center)), |ui| {
            let s = ui.spacing_mut();
            s.interact_size.y = 22.0;
            s.button_padding = vec2(6.0, 1.0);
            let icon = |g: char| crate::ico::img(g, 15.0);
            if ui.add(Button::image(icon('\u{E71F}')).frame(false)).on_hover_text(crate::i18n::tr("Afastar")).clicked() {
                self.zoom_to(self.scale() / 1.25, egui::Vec2::ZERO);
            }
            let mut pct = self.scale() * 100.0;
            if ui.add_sized(vec2(56.0, 20.0), egui::DragValue::new(&mut pct).range(2.0..=800.0).speed(1.0).suffix("%").max_decimals(0)).on_hover_text(crate::i18n::tr("Clique para digitar o zoom. Ctrl+1: tamanho real")).changed() {
                self.zoom_to(pct / 100.0, egui::Vec2::ZERO);
            }
            if ui.add(Button::image(icon('\u{E8A3}')).frame(false)).on_hover_text(crate::i18n::tr("Aproximar")).clicked() {
                self.zoom_to(self.scale() * 1.25, egui::Vec2::ZERO);
            }
            if ui.add(Button::new(crate::i18n::tr("Ajustar")).frame(false)).on_hover_text(crate::i18n::tr("Mostrar a imagem inteira (Ctrl+0)")).clicked() {
                self.reset();
            }
        });
    }
}

// ---------------------------------------------------------- miniaturas

#[derive(Clone)]
pub enum Thumb {
    Loading,
    Ready { tex: TextureHandle, dims: (u32, u32) },
    Failed,
}

/// Cache de miniaturas, carregadas por 3 threads em segundo plano.
pub struct Thumbs {
    map: Arc<Mutex<HashMap<PathBuf, Thumb>>>,
    tx: Sender<PathBuf>,
}

impl Thumbs {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, rx) = channel::<PathBuf>();
        let rx = Arc::new(Mutex::new(rx));
        let map: Arc<Mutex<HashMap<PathBuf, Thumb>>> = Arc::default();
        for _ in 0..3 {
            let (rx, map, ctx) = (rx.clone(), map.clone(), ctx.clone());
            std::thread::spawn(move || {
                loop {
                    let path = match rx.lock().unwrap().recv() {
                        Ok(p) => p,
                        Err(_) => break,
                    };
                    let thumb = match imaging::load(&path) {
                        Ok(img) => {
                            let t = imaging::thumbnail(&img, 720);
                            let ci = ColorImage::from_rgba_unmultiplied(
                                [t.width() as usize, t.height() as usize],
                                t.as_raw(),
                            );
                            let tex = ctx.load_texture(path.to_string_lossy(), ci, TextureOptions::LINEAR);
                            Thumb::Ready { tex, dims: (img.width(), img.height()) }
                        }
                        Err(_) => Thumb::Failed,
                    };
                    map.lock().unwrap().insert(path, thumb);
                    ctx.request_repaint();
                }
            });
        }
        Self { map, tx }
    }

    pub fn get(&self, path: &Path) -> Thumb {
        let mut map = self.map.lock().unwrap();
        if let Some(t) = map.get(path) {
            return t.clone();
        }
        map.insert(path.to_path_buf(), Thumb::Loading);
        let _ = self.tx.send(path.to_path_buf());
        Thumb::Loading
    }
}

/// Cache da duração de áudios e vídeos, lida em segundo plano.
pub struct Durations {
    map: Arc<Mutex<HashMap<PathBuf, Option<f64>>>>,
    tx: Sender<PathBuf>,
}

impl Durations {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, rx) = channel::<PathBuf>();
        let map: Arc<Mutex<HashMap<PathBuf, Option<f64>>>> = Arc::default();
        let (m, ctx) = (map.clone(), ctx.clone());
        std::thread::spawn(move || {
            while let Ok(path) = rx.recv() {
                let d = crate::video::duration(&path);
                m.lock().unwrap().insert(path, d);
                ctx.request_repaint();
            }
        });
        Self { map, tx }
    }

    /// `None` enquanto não foi lida (ou se não deu para ler).
    pub fn get(&self, path: &Path) -> Option<f64> {
        let mut map = self.map.lock().unwrap();
        if let Some(d) = map.get(path) {
            return *d;
        }
        map.insert(path.to_path_buf(), None);
        let _ = self.tx.send(path.to_path_buf());
        None
    }
}

// -------------------------------------------------------- lista de arquivos

pub struct FileQueue {
    pub files: Vec<PathBuf>,
    pub selected: usize,
    /// Extensões aceitas; vazia = qualquer arquivo.
    pub exts: &'static [&'static str],
    kind: &'static str,
    /// Mostra botões para mudar a ordem (juntar vídeos, PDF).
    pub reorder: bool,
    /// Aviso do botão Colar (área de transferência vazia, erro).
    note: Option<String>,
    /// Navegador de arquivos do Conver aberto por "Adicionar" (toque): a resposta chega depois (`picker`).
    asking: Option<u64>,
}

impl FileQueue {
    pub fn new(exts: &'static [&'static str], kind: &'static str) -> Self {
        Self { files: Vec::new(), selected: 0, exts, kind, reorder: false, note: None, asking: None }
    }

    pub fn ordered(mut self) -> Self {
        self.reorder = true;
        self
    }

    pub fn accepts(&self, p: &Path) -> bool {
        p.is_file() && (self.exts.is_empty() || self.exts.contains(&tools::ext_lower(p).as_str()))
    }

    /// Aceita imagens (e por isso mostra o botão Colar).
    fn takes_images(&self) -> bool {
        self.exts.is_empty() || self.exts.contains(&"png")
    }

    /// Cola da área de transferência (arquivos ou um print).
    pub fn paste(&mut self) {
        self.note = match crate::paste::from_clipboard() {
            Err(e) => Some(e),
            Ok(files) => {
                let first = self.files.len();
                if self.add(files) > 0 {
                    self.selected = first;
                    None
                } else {
                    Some("a área de transferência não tem imagem.".to_string())
                }
            }
        };
    }

    pub fn add(&mut self, paths: impl IntoIterator<Item = PathBuf>) -> usize {
        let before = self.files.len();
        for p in paths {
            if self.accepts(&p) && !self.files.contains(&p) {
                self.files.push(p);
            }
        }
        self.files.len() - before
    }

    pub fn pick(&mut self) {
        let (exts, kind) = (self.exts, self.kind);
        let got = crate::picker::files(&mut self.asking, "Selecione os arquivos", exts, || {
            let mut dialog = rfd::FileDialog::new().set_title(crate::i18n::tr("Selecione os arquivos"));
            if !exts.is_empty() {
                dialog = dialog.add_filter(crate::i18n::tr(kind), exts);
            }
            dialog.add_filter(crate::i18n::tr("Todos os arquivos"), &["*"]).pick_files()
        });
        if let Some(paths) = got {
            self.take_picked(paths);
        }
    }

    fn take_picked(&mut self, paths: Vec<PathBuf>) {
        let first_new = self.files.len();
        if self.add(paths) > 0 {
            self.selected = first_new;
        }
    }

    /// Recebe o que foi escolhido no navegador de arquivos do Conver (chamado por quem desenha a lista).
    pub fn poll(&mut self) {
        if let Some(paths) = crate::picker::poll(&mut self.asking) {
            self.take_picked(paths);
        }
    }

    pub fn selected_path(&self) -> Option<&PathBuf> {
        self.files.get(self.selected)
    }
}

/// Lista com miniaturas (se `thumbs` for dado) ou duração (se `durs` for dado), seleção e remoção.
/// Vazia, vira uma área para soltar arquivos.
pub fn file_list(
    ui: &mut Ui,
    p: &Palette,
    q: &mut FileQueue,
    thumbs: Option<&Thumbs>,
    durs: Option<&Durations>,
    height: f32,
) {
    q.poll();
    card(ui, p, |ui| {
        let narrow = ui.available_width() < 340.0;
        if narrow {
            let n = q.files.len();
            let text = match n {
                0 => "Nenhum arquivo".to_string(),
                1 => "1 arquivo".to_string(),
                n => format!("{n} arquivos"),
            };
            // coluna estreita: o título e os botões como ícones, numa linha só
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.with_layout(back(Align::Center), |ui| {
                    let icon = |ui: &mut Ui, g: char, tip: &str, on: bool| {
                        ui.add_enabled(on, Button::image(crate::ico::img(g, 15.0)).frame(false).min_size(vec2(26.0, 28.0))).on_hover_text(crate::i18n::tr(tip)).clicked()
                    };
                    if icon(ui, '\u{E74D}', "Limpar a lista", n > 0) {
                        q.files.clear();
                        q.selected = 0;
                    }
                    if q.takes_images() && icon(ui, '\u{E77F}', "Colar (Ctrl+V)", true) {
                        q.paste();
                    }
                    if icon(ui, '\u{E710}', "Adicionar arquivos", true) {
                        q.pick();
                    }
                    ui.with_layout(fwd(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tr(text)).family(bold()).color(p.text)).truncate());
                    });
                });
            });
        }
        if !narrow {
        ui.horizontal(|ui| {
            let n = q.files.len();
            let text = match n {
                0 => "Nenhum arquivo".to_string(),
                1 => "1 arquivo".to_string(),
                n => format!("{n} arquivos"),
            };
            let title = RichText::new(crate::i18n::tr(text)).family(bold()).color(p.text);
            ui.with_layout(back(Align::Center), |ui| {
                if secondary(ui, p, "Limpar", n > 0) {
                    q.files.clear();
                    q.selected = 0;
                }
                if q.takes_images() && secondary(ui, p, "Colar", true) {
                    q.paste();
                }
                if secondary(ui, p, "+ Adicionar", true) {
                    q.pick();
                }
                if q.reorder && n > 1 {
                    let i = q.selected;
                    if secondary(ui, p, "↓", i + 1 < n) {
                        q.files.swap(i, i + 1);
                        q.selected += 1;
                    }
                    if secondary(ui, p, "↑", i > 0) {
                        q.files.swap(i, i - 1);
                        q.selected -= 1;
                    }
                    if ui.available_width() > 70.0 {
                        ui.label(RichText::new(crate::i18n::tr("ordem:")).size(12.5).color(p.muted));
                    }
                }
                // por último: numa coluna estreita, o título encurta em vez de entrar embaixo dos botões
                ui.with_layout(fwd(Align::Center), |ui| {
                    ui.add(egui::Label::new(title).truncate());
                });
            });
        });
        }
        if let Some(n) = &q.note {
            ui.label(RichText::new(crate::i18n::tr(n)).size(12.5).color(p.accent));
        }
        ui.add_space(4.0);

        if q.files.is_empty() {
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
            let hovered = resp.hovered();
            let painter = ui.painter();
            painter.rect_filled(rect, radius(10, 6), if hovered { p.accent_soft } else { p.input });
            dashed_border(painter, rect.shrink(1.0), if hovered { p.accent } else { p.border });
            // a dica do Ctrl+V tem linha própria, só onde cabe
            let print_tip = q.takes_images() && height >= 150.0 && !touch();
            let up = if print_tip { 10.0 } else { 0.0 };
            if fluent() {
                crate::ico::text(&painter, rect.center() - vec2(0.0, 22.0 + up), Align2::CENTER_CENTER, crate::ui2::icon::UPLOAD, 26.0, p.accent);
            } else {
                painter.text(rect.center() - vec2(0.0, 22.0 + up), Align2::CENTER_CENTER, crate::i18n::tr("⬇"), FontId::proportional(30.0), p.accent);
            }
            painter.text(
                rect.center() + vec2(0.0, 14.0 - up),
                Align2::CENTER_CENTER,
                crate::i18n::tr(if touch() { "Toque para escolher arquivos" } else { "Arraste arquivos para cá" }),
                FontId::new(16.0, bold()),
                p.text,
            );
            if !touch() {
                painter.text(
                    rect.center() + vec2(0.0, 38.0 - up),
                    Align2::CENTER_CENTER,
                    crate::i18n::tr("ou clique para selecionar"),
                    FontId::proportional(13.0),
                    p.muted,
                );
            }
            if print_tip {
                painter.text(rect.center() + vec2(0.0, 48.0), Align2::CENTER_CENTER, crate::i18n::tr("Ctrl+V cola um print"), FontId::proportional(13.0), p.muted);
            }
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                q.pick();
            }
            return;
        }

        let mut remove = None;
        egui::ScrollArea::vertical()
            .id_salt(("files", q.kind, q.exts.len()))
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (i, path) in q.files.iter().enumerate() {
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::click());
                    let selected = i == q.selected;
                    let fill = if selected {
                        p.accent_soft
                    } else if resp.hovered() {
                        p.input
                    } else {
                        Color32::TRANSPARENT
                    };
                    ui.painter().rect_filled(rect, radius(8, 4), fill);
                    if selected && fluent() {
                        // item escolhido: barrinha de destaque no começo, como nas listas do Windows
                        let bar = mirror(Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - 9.0), vec2(3.0, 18.0)), rect);
                        ui.painter().rect_filled(bar, 2, p.action);
                    }

                    let mut x = rect.left() + 8.0;
                    let mut dims = None;
                    if let Some(thumbs) = thumbs {
                        let slot = mirror(Rect::from_min_size(egui::pos2(x, rect.center().y - 20.0), vec2(40.0, 40.0)), rect);
                        ui.painter().rect_filled(slot, 6, p.input);
                        if let Thumb::Ready { tex, dims: d } = thumbs.get(path) {
                            let s = tex.size_vec2();
                            let size = fit((s.x, s.y), vec2(40.0, 40.0));
                            let r = Rect::from_center_size(slot.center(), size);
                            ui.painter().image(
                                tex.id(),
                                r,
                                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );
                            dims = Some(d);
                        }
                        x += 50.0;
                    } else {
                        // etiqueta com a extensão do arquivo
                        let slot = mirror(Rect::from_min_size(egui::pos2(x, rect.center().y - 14.0), vec2(42.0, 28.0)), rect);
                        let (tag, tag_text) = if fluent() { (p.accent_soft, p.accent) } else { (p.action, p.on_accent) };
                        ui.painter().rect_filled(slot, radius(6, 4), tag);
                        let ext: String = tools::ext_lower(path).to_uppercase().chars().take(4).collect();
                        ui.painter().text(slot.center(), Align2::CENTER_CENTER, crate::i18n::tr(ext), FontId::new(11.0, bold()), tag_text);
                        x += 52.0;
                    }

                    let close_ltr = Rect::from_center_size(egui::pos2(rect.right() - 20.0, rect.center().y), vec2(26.0, 26.0));
                    let close = mirror(close_ltr, rect);
                    let text_clip = mirror(Rect::from_min_max(egui::pos2(x, rect.top()), egui::pos2(close_ltr.left() - 6.0, rect.bottom())), rect);
                    let painter = ui.painter().with_clip_rect(text_clip);
                    // o texto começa no início da leitura (à direita em árabe, urdu e persa)
                    let (tx, anchor) = if rtl() { (text_clip.right(), Align2::RIGHT_CENTER) } else { (x, Align2::LEFT_CENTER) };
                    // o que não cabe termina em "…" (em vez de ser cortado no meio, ou no começo em árabe)
                    let fitted = |t: String, size: f32, color: Color32, y: f32| {
                        let mut job = egui::text::LayoutJob::simple_singleline(t, FontId::proportional(size), color);
                        job.wrap = egui::text::TextWrapping::truncate_at_width(text_clip.width());
                        let g = painter.layout_job(job);
                        let at = anchor.anchor_size(egui::pos2(tx, y), g.size()).min;
                        painter.galley(at, g, color);
                    };
                    fitted(crate::i18n::tr(tools::file_name(path)), 14.0, p.text, rect.center().y - 9.0);
                    let size = tools::human_size(tools::file_size(path));
                    let length = durs.and_then(|d| d.get(path)).map(crate::video::fmt_time);
                    let sub = match (dims, length) {
                        (Some((w, h)), _) => format!("{w}×{h}  •  {size}"),
                        (None, Some(t)) => format!("{t}  •  {size}"),
                        (None, None) => size,
                    };
                    let sub = if q.reorder { format!("{}º  •  {sub}", i + 1) } else { sub };
                    fitted(crate::i18n::tr(sub), 12.0, p.muted, rect.center().y + 10.0);

                    let close_resp = ui.interact(close, ui.id().with(("rm", i)), Sense::click());
                    if resp.hovered() || close_resp.hovered() || selected {
                        if close_resp.hovered() {
                            ui.painter().rect_filled(close, 6, p.action);
                        }
                        crate::ico::text(ui.painter(), close.center(), Align2::CENTER_CENTER, "fechar", 14.0, if close_resp.hovered() { p.on_accent } else { p.muted });
                    }
                    if close_resp.on_hover_text(crate::i18n::tr("Remover da lista")).clicked() {
                        remove = Some(i);
                    } else if resp.clicked() {
                        q.selected = i;
                    }
                }
            });
        if let Some(i) = remove {
            q.files.remove(i);
            if q.selected >= i && q.selected > 0 {
                q.selected -= 1;
            }
        }
    });
}

/// Fundo quadriculado, como nos editores de imagem, para mostrar áreas transparentes.
pub fn checkerboard(painter: &egui::Painter, rect: Rect) {
    let cell = 10.0;
    painter.rect_filled(rect, 0, Color32::from_gray(250));
    let (cols, rows) = ((rect.width() / cell).ceil() as i32, (rect.height() / cell).ceil() as i32);
    for y in 0..rows {
        for x in 0..cols {
            if (x + y) % 2 == 0 {
                let min = rect.min + vec2(x as f32 * cell, y as f32 * cell);
                let r = Rect::from_min_max(min, (min + vec2(cell, cell)).min(rect.max));
                painter.rect_filled(r, 0, Color32::from_gray(214));
            }
        }
    }
}

fn dashed_border(painter: &egui::Painter, rect: Rect, color: Color32) {
    let stroke = Stroke::new(1.5f32, color);
    let pts = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom(), rect.left_top()];
    for w in pts.windows(2) {
        painter.add(egui::Shape::dashed_line(&[w[0], w[1]], stroke, 8.0, 6.0));
    }
}

// ------------------------------------------------------- nível de áudio ao vivo

/// Altura relativa (0..1) de um nível 0..1 numa escala de −60 a 0 dB.
fn level_frac(v: f32) -> f32 {
    ((crate::recorder::db(v) + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// Forma de onda dos últimos segundos, rolando da direita para a esquerda; blocos que estouraram em cinábrio.
pub fn waveform(ui: &mut Ui, p: &Palette, lv: &crate::recorder::Levels, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 8, p.input);
    painter.rect_stroke(rect, 8, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
    let inner = rect.shrink2(vec2(8.0, 6.0));
    let (mid, half) = (inner.center().y, inner.height() / 2.0);
    // linhas de −6 dB: acima delas o som está perto de estourar
    let guide = level_frac(0.5) * half;
    for y in [mid - guide, mid + guide] {
        painter.add(egui::Shape::dashed_line(&[egui::pos2(inner.left(), y), egui::pos2(inner.right(), y)], Stroke::new(1.0f32, p.border), 4.0, 4.0));
    }
    painter.line_segment([egui::pos2(inner.left(), mid), egui::pos2(inner.right(), mid)], Stroke::new(1.0f32, p.border));
    if lv.blocks.is_empty() {
        painter.text(rect.center(), Align2::CENTER_CENTER, crate::i18n::tr("A faixa de áudio aparece aqui"), FontId::proportional(13.0), p.muted);
        return;
    }
    let step = 3.0;
    let n = (inner.width() / step) as usize;
    let shown: Vec<&crate::recorder::Block> = lv.blocks.iter().rev().take(n).collect();
    for (i, b) in shown.iter().enumerate() {
        let x = inner.right() - i as f32 * step - 1.0;
        let h = (level_frac(b.peak) * half).max(0.5);
        let color = if b.clipped { p.accent } else { p.muted };
        painter.line_segment([egui::pos2(x, mid - h), egui::pos2(x, mid + h)], Stroke::new(2.0f32, color));
    }
}

/// Medidor de nível (−60 a 0 dB) com marca de pico e valor em dB; fica cinábrio quando estoura.
pub fn level_meter(ui: &mut Ui, p: &Palette, lv: &crate::recorder::Levels) {
    use crate::recorder::db;
    let clipped = lv.clipped_recently(2500);
    let now = lv.recent_peak(100);
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 86.0).max(120.0);
        let (area, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
        let bar = Rect::from_min_size(area.min + vec2(0.0, 3.0), vec2(w, 10.0));
        let painter = ui.painter();
        painter.rect_filled(bar, 5, p.input);
        painter.rect_stroke(bar, 5, Stroke::new(1.0f32, p.border), StrokeKind::Inside);
        let d = db(now);
        let color = if clipped || d > -3.0 {
            p.accent
        } else if d < -45.0 {
            p.muted
        } else {
            p.ok
        };
        let fw = bar.width() * level_frac(now);
        if fw > 1.0 {
            painter.rect_filled(Rect::from_min_size(bar.min, vec2(fw, bar.height())), 5, color);
        }
        let hx = bar.left() + bar.width() * level_frac(lv.peak_hold());
        if hx > bar.left() + 2.0 {
            painter.line_segment([egui::pos2(hx, bar.top() - 2.0), egui::pos2(hx, bar.bottom() + 2.0)], Stroke::new(2.0f32, p.text));
        }
        // escala embaixo da barra
        for (v, label) in [(-60.0f32, "-60"), (-40.0, "-40"), (-20.0, "-20"), (-6.0, "-6"), (0.0, "0 dB")] {
            let x = bar.left() + bar.width() * ((v + 60.0) / 60.0);
            let align = if v == -60.0 { Align2::LEFT_TOP } else if v == 0.0 { Align2::RIGHT_TOP } else { Align2::CENTER_TOP };
            painter.text(egui::pos2(x, bar.bottom() + 3.0), align, crate::i18n::tr(label), FontId::proportional(10.5), p.muted);
        }
        let text = if lv.blocks.is_empty() || d <= -90.0 { "—".to_string() } else { format!("{d:.1} dB") };
        ui.allocate_ui_with_layout(vec2(80.0, 30.0), back(Align::Min), |ui| {
            ui.label(RichText::new(crate::i18n::tr(text)).monospace().color(p.text));
        });
    });
}

/// Frase sobre o nível atual: (é problema?, texto).
pub fn level_advice(lv: &crate::recorder::Levels) -> (Option<bool>, &'static str) {
    use crate::recorder::db;
    if lv.blocks.len() < 10 {
        return (None, "Aguardando o som do microfone…");
    }
    let recent = db(lv.recent_peak(2500));
    if recent < -45.0 {
        (Some(true), if cfg!(windows) { "⚠ Quase nenhum som: fale mais perto ou aumente o volume do microfone no Windows." } else { "⚠ Quase nenhum som: fale mais perto do microfone." })
    } else if recent > -3.0 {
        // alto ou estourado: o vermelho da faixa e do medidor já avisa
        (None, "")
    } else if recent < -24.0 {
        (None, "Um pouco baixo: fale mais perto do microfone.")
    } else {
        (Some(false), "✔ Nível bom.")
    }
}

// ----------------------------------------------------------- pasta de saída

pub struct OutDir {
    pub path: Option<PathBuf>,
    allow_same: bool,
    /// Navegador de arquivos do Conver aberto (toque): a pasta chega depois (`picker`).
    asking: Option<u64>,
}

impl OutDir {
    /// Pasta escolhida no navegador de arquivos do Conver (toque).
    fn poll(&mut self) {
        if let Some(d) = crate::picker::poll(&mut self.asking).and_then(|l| l.into_iter().next()) {
            self.path = Some(d);
        }
    }

    pub fn same_as_source() -> Self {
        Self { path: None, allow_same: true, asking: None }
    }

    pub fn fixed(path: PathBuf) -> Self {
        Self { path: Some(path), allow_same: false, asking: None }
    }

    pub fn ui(&mut self, ui: &mut Ui, p: &Palette) {
        self.poll();
        if compact() {
            return self.ui_compact(ui, p);
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(crate::i18n::tr("Salvar em:")).color(p.text));
            let text = match &self.path {
                Some(d) => RichText::new(crate::i18n::tr(d.display().to_string())).color(p.text),
                None => RichText::new(crate::i18n::tr("Mesma pasta do arquivo original")).color(p.muted),
            };
            let right = if self.allow_same { 200.0 } else { 110.0 };
            Frame::default()
                .fill(p.input)
                .stroke(Stroke::new(1.0f32, p.border))
                .corner_radius(radius(8, 4))
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width((ui.available_width() - right).max(120.0));
                    ui.add(egui::Label::new(text).truncate());
                });
            if secondary(ui, p, "Escolher…", true) {
                if let Some(d) = crate::picker::folder(&mut self.asking, "Escolha a pasta de saída", || rfd::FileDialog::new().set_title(crate::i18n::tr("Escolha a pasta de saída")).pick_folder()) {
                    self.path = Some(d);
                }
            }
            if self.allow_same && secondary(ui, p, "Original", self.path.is_some()) {
                self.path = None;
            }
        });
    }
}

impl OutDir {
    /// Versão de uma linha para painéis estreitos: o caminho encurtado e ícones para escolher e voltar à original.
    pub fn ui_compact(&mut self, ui: &mut Ui, p: &Palette) {
        self.poll();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(crate::i18n::tr("Salvar em:")).size(13.0).color(p.muted));
            let icon = |g: char| Button::image(crate::ico::img(g, 14.0)).frame(false);
            ui.with_layout(back(Align::Center), |ui| {
                if self.allow_same && self.path.is_some() && ui.add(icon('\u{E894}')).on_hover_text(crate::i18n::tr("Voltar para a pasta do arquivo original")).clicked() {
                    self.path = None;
                }
                if ui.add(icon('\u{E838}')).on_hover_text(crate::i18n::tr("Escolher a pasta")).clicked() {
                    if let Some(d) = crate::picker::folder(&mut self.asking, "Escolha a pasta de saída", || rfd::FileDialog::new().set_title(crate::i18n::tr("Escolha a pasta de saída")).pick_folder()) {
                        self.path = Some(d);
                    }
                }
                ui.with_layout(fwd(Align::Center), |ui| {
                    let text = match &self.path {
                        Some(d) => RichText::new(d.display().to_string()).size(13.0).color(p.text),
                        None => RichText::new(crate::i18n::tr("pasta do arquivo original")).size(13.0).color(p.text),
                    };
                    let r = ui.add(egui::Label::new(text).truncate());
                    if let Some(d) = &self.path {
                        r.on_hover_text(d.display().to_string());
                    }
                });
            });
        });
    }
}

/// Barra de ação sem moldura, para o pé de um painel estreito: situação e botão numa linha, progresso e o último
/// erro embaixo.
pub fn action_footer(ui: &mut Ui, p: &Palette, job: &Job, label: &str, can_start: bool) -> Act {
    let mut act = Act::None;
    let st = job.state();
    let running = st.running;
    ui.horizontal(|ui| {
        ui.with_layout(back(Align::Center), |ui| {
            if primary(ui, p, label, can_start && !running) {
                act = Act::Start;
            }
            if running && secondary(ui, p, "Cancelar", true) {
                act = Act::Cancel;
            }
            if let (false, Some(done)) = (running, &st.done_folder) {
                edit_video_button(ui, done);
                let (g, tip) = if done.is_file() { ('\u{E8B7}', "Mostrar arquivo") } else { ('\u{E838}', "Abrir pasta") };
                if ui.add(Button::image(crate::ico::img(g, 15.0))).on_hover_text(crate::i18n::tr(tip)).clicked() {
                    if done.is_file() {
                        tools::show_in_folder(done);
                    } else {
                        tools::open_folder(done);
                    }
                }
            }
            ui.with_layout(fwd(Align::Center), |ui| {
                let err = st.log.iter().any(|(k, _)| *k == LogKind::Err);
                let color = if err { p.accent } else if st.done_folder.is_some() { p.ok } else { p.muted };
                ui.add(egui::Label::new(RichText::new(crate::i18n::tr(&st.status)).size(13.0).color(color)).truncate());
            });
        });
    });
    if running || st.progress > 0.0 {
        ui.add(ProgressBar::new(st.progress).desired_width(ui.available_width()).desired_height(4.0).fill(p.action).corner_radius(2));
    }
    if let Some((_, line)) = st.log.iter().rev().find(|(k, _)| *k == LogKind::Err) {
        ui.add(egui::Label::new(RichText::new(crate::i18n::tr(line)).size(12.0).color(p.accent)).truncate());
    }
    act
}

/// Pedido de abrir um resultado no editor de vídeo (o main.rs atende no próximo quadro).
pub static OPEN_IN_VIDEO: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Resultado em vídeo (ou o .cortes.json de Melhores momentos e Cortar): botão para continuar no editor de vídeo.
fn edit_video_button(ui: &mut Ui, done: &Path) {
    let name = done.to_string_lossy().to_lowercase();
    let ok = done.is_file() && (crate::vmedia::VIDEO_EXTS.contains(&tools::ext_lower(done).as_str()) || name.ends_with(".cortes.json"));
    if ok && ui.add(Button::image(crate::ico::img('\u{E714}', 15.0)).min_size(vec2(30.0, 28.0))).on_hover_text(crate::i18n::tr("Abrir no editor de vídeo")).clicked() {
        *OPEN_IN_VIDEO.lock().unwrap() = Some(done.to_path_buf());
    }
}

// ----------------------------------------------------------- barra de ação

pub enum Act {
    None,
    Start,
    Cancel,
}

/// Status, barra de progresso, botões Iniciar/Cancelar, "Mostrar arquivo" (ou "Abrir pasta") e o log.
pub fn action_bar(ui: &mut Ui, p: &Palette, job: &Job, label: &str, can_start: bool) -> Act {
    if fluent() {
        return action_bar_fluent(ui, p, job, label, can_start);
    }
    let mut act = Act::None;
    let st = job.state();
    let running = st.running;
    ui.add_space(4.0);
    ui.label(RichText::new(crate::i18n::tr(&st.status)).color(p.muted));
    let bar = vec2(ui.available_width(), 40.0);
    ui.allocate_ui_with_layout(bar, back(Align::Center), |ui| {
        if primary(ui, p, label, can_start && !running) {
            act = Act::Start;
        }
        if running && secondary(ui, p, "Cancelar", true) {
            act = Act::Cancel;
        }
        if let (false, Some(done)) = (running, &st.done_folder) {
            edit_video_button(ui, done);
            // um arquivo: o Explorer abre com ele selecionado; uma pasta: abre a pasta
            if done.is_file() {
                if secondary(ui, p, "Mostrar arquivo", true) {
                    tools::show_in_folder(done);
                }
            } else if secondary(ui, p, "Abrir pasta", true) {
                tools::open_folder(done);
            }
        }
        ui.add(
            ProgressBar::new(st.progress)
                .desired_width(ui.available_width() - 8.0)
                .desired_height(10.0)
                // parada em 0 a barra não desenha a bolinha vermelha do começo
                .fill(if st.progress > 0.0 { p.accent } else { Color32::TRANSPARENT })
                .corner_radius(5),
        );
    });
    if !st.log.is_empty() {
        ui.add_space(6.0);
        Frame::default()
            .fill(p.card)
            .stroke(Stroke::new(1.0f32, p.border))
            .corner_radius(10)
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .id_salt(label)
                    .max_height(120.0)
                    .stick_to_bottom(true)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (kind, line) in &st.log {
                            let color = match kind {
                                LogKind::Ok => p.ok,
                                LogKind::Err => p.accent,
                                LogKind::Info => p.muted,
                            };
                            ui.label(RichText::new(crate::i18n::tr(line)).size(13.0).color(color));
                        }
                    });
            });
    }
    drop(st);
    if running {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
    }
    act
}

/// Barra de ação do Fluent: um cartão com o andamento à esquerda e os botões à direita; o registro vem embaixo, como
/// uma lista de avisos.
/// Situação do trabalho (com ✔ ou ✖ quando acabou), numa linha que corta o que não couber.
fn status_line(ui: &mut Ui, p: &Palette, st: &crate::job::JobState) {
    // altura de uma linha: `with_layout` sozinho ocuparia toda a altura que sobra (no celular, a caixa ficava enorme)
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 22.0), fwd(Align::Center), |ui| {
        let (glyph, color) = if st.running {
            (None, p.muted)
        } else if st.log.iter().any(|(k, _)| *k == LogKind::Err) {
            (Some(crate::ui2::icon::ERROR), p.accent)
        } else if st.done_folder.is_some() {
            (Some(crate::ui2::icon::CHECK), p.ok)
        } else {
            (None, p.muted)
        };
        if let Some(g) = glyph {
            ui.add(crate::ico::img_c(g, 14.0, color));
        }
        ui.add(egui::Label::new(RichText::new(crate::i18n::tr(&st.status)).color(if glyph.is_some() { p.text } else { p.muted })).truncate());
    });
}

fn action_bar_fluent(ui: &mut Ui, p: &Palette, job: &Job, label: &str, can_start: bool) -> Act {
    let mut act = Act::None;
    let st = job.state();
    let running = st.running;
    ui.add_space(6.0);
    card(ui, p, |ui| {
        // celular: a situação numa linha só e os botões embaixo, para nada passar da borda
        let narrow = compact();
        if narrow {
            status_line(ui, p, &st);
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            ui.with_layout(back(Align::Center), |ui| {
                if primary(ui, p, label, can_start && !running) {
                    act = Act::Start;
                }
                if running && secondary(ui, p, "Cancelar", true) {
                    act = Act::Cancel;
                }
                if let (false, Some(done)) = (running, &st.done_folder) {
                    edit_video_button(ui, done);
                    if done.is_file() {
                        if secondary(ui, p, "Mostrar arquivo", true) {
                            tools::show_in_folder(done);
                        }
                    } else if secondary(ui, p, "Abrir pasta", true) {
                        tools::open_folder(done);
                    }
                }
                if !narrow {
                    status_line(ui, p, &st);
                }
            });
        });
        if running || st.progress > 0.0 {
            ui.add_space(4.0);
            ui.add(ProgressBar::new(st.progress).desired_width(ui.available_width()).desired_height(4.0).fill(p.action).corner_radius(2));
        }
        if !st.log.is_empty() {
            ui.add_space(8.0);
            ui.separator();
            egui::ScrollArea::vertical().id_salt(label).max_height(120.0).stick_to_bottom(true).auto_shrink([false, true]).show(ui, |ui| {
                for (kind, line) in &st.log {
                    let color = match kind {
                        LogKind::Ok => p.ok,
                        LogKind::Err => p.accent,
                        LogKind::Info => p.muted,
                    };
                    ui.label(RichText::new(crate::i18n::tr(line)).size(13.0).color(color));
                }
            });
        }
    });
    drop(st);
    if running {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
    }
    act
}

pub fn paint_drop_overlay(ctx: &egui::Context, p: &Palette) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("drop")));
    let screen = ctx.screen_rect();
    painter.rect_filled(screen, 0, p.bg.gamma_multiply(0.92));
    let r = screen.shrink(24.0);
    painter.rect_stroke(r, 16, Stroke::new(3.0f32, p.accent), StrokeKind::Inside);
    painter.text(r.center() - vec2(0.0, 30.0), Align2::CENTER_CENTER, crate::i18n::tr("⬇"), FontId::proportional(48.0), p.accent);
    painter.text(r.center() + vec2(0.0, 24.0), Align2::CENTER_CENTER, crate::i18n::tr("Solte para adicionar"), FontId::new(24.0, bold()), p.text);
    painter.text(
        r.center() + vec2(0.0, 56.0),
        Align2::CENTER_CENTER,
        crate::i18n::tr("Imagens e vídeos vão para a ferramenta certa"),
        FontId::proportional(14.0),
        p.muted,
    );
}

/// Árabe, persa e urdu: o `tr` entrega o texto já na ordem de exibição, e o egui, ao quebrar em linhas, põe em cima o fim
/// da frase. No fim de cada quadro, as linhas desses textos trocam de lugar. Chamada de novo, não faz duas vezes.
pub fn fix_rtl_lines(ctx: &egui::Context) {
    let id = egui::Id::new("linhas_rtl");
    if ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<bool>(id), true)) {
        return;
    }
    ctx.on_end_pass("linhas_rtl", std::sync::Arc::new(|ctx| {
        if !rtl() {
            return;
        }
        let mut layers: Vec<egui::LayerId> = ctx.memory(|m| m.layer_ids().collect());
        layers.push(egui::LayerId::background());
        layers.sort_by_key(|l| (l.order as u8, l.id.value()));
        layers.dedup();
        ctx.graphics_mut(|g| {
            for l in layers {
                let Some(list) = g.get_mut(l) else { continue };
                for i in 0..list.next_idx().0 {
                    list.mutate_shape(egui::layers::ShapeIdx(i), |cs| flip_lines(&mut cs.shape));
                }
            }
        });
    }));
}

fn flip_lines(shape: &mut egui::Shape) {
    match shape {
        egui::Shape::Vec(v) => v.iter_mut().for_each(flip_lines),
        // as formas unidas só vêm do `tr`: o que se digita num campo fica como está
        egui::Shape::Text(t) if t.galley.rows.len() > 1 && t.galley.job.text.chars().any(|c| ('\u{FB50}'..='\u{FEFC}').contains(&c)) => {
            let g = std::sync::Arc::make_mut(&mut t.galley);
            let mut a = 0;
            while a < g.rows.len() {
                // cada parágrafo separado
                let z = (a..g.rows.len()).find(|i| g.rows[*i].ends_with_newline).unwrap_or(g.rows.len() - 1) + 1;
                let top = g.rows[a].rect.min.y;
                g.rows[a..z].reverse();
                let mut y = top;
                for r in &mut g.rows[a..z] {
                    let d = egui::vec2(0.0, y - r.rect.min.y);
                    y += r.rect.height();
                    r.rect = r.rect.translate(d);
                    r.visuals.mesh.translate(d);
                    r.visuals.mesh_bounds = r.visuals.mesh_bounds.translate(d);
                    r.glyphs.iter_mut().for_each(|q| q.pos += d);
                }
                a = z;
            }
        }
        _ => {}
    }
}
