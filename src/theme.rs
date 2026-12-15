//! Paleta do Conver: soft linen #e8ebe4, charcoal #494947, cinnabar #f13030.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Visuals};

pub const LINEN: Color32 = Color32::from_rgb(0xE8, 0xEB, 0xE4);
pub const CHARCOAL: Color32 = Color32::from_rgb(0x49, 0x49, 0x47);
pub const CINNABAR: Color32 = Color32::from_rgb(0xF1, 0x30, 0x30);
pub const ACTION: Color32 = Color32::from_rgb(0xD4, 0x2A, 0x24);

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub sidebar: Color32,
    pub card: Color32,
    pub input: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    /// Cinábrio mais fundo, para superfícies com texto branco (botão principal, item ativo do menu, etiquetas):
    /// o branco sobre ele tem 5:1, contra 4:1 sobre o cinábrio puro.
    pub action: Color32,
    pub on_accent: Color32,
    pub ok: Color32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                dark,
                bg: Color32::from_rgb(0x2C, 0x2C, 0x2B),
                sidebar: Color32::from_rgb(0x24, 0x24, 0x23),
                card: Color32::from_rgb(0x38, 0x38, 0x36),
                input: CHARCOAL,
                border: Color32::from_rgb(0x52, 0x52, 0x4F),
                text: LINEN,
                muted: Color32::from_rgb(0xB8, 0xBB, 0xB3),
                accent: CINNABAR,
                accent_soft: Color32::from_rgb(0x5A, 0x2E, 0x2C),
                action: ACTION,
                on_accent: Color32::WHITE,
                ok: Color32::from_rgb(0x8F, 0xD1, 0x8A),
            }
        } else {
            Self {
                dark,
                bg: LINEN,
                sidebar: Color32::from_rgb(0xDC, 0xE0, 0xD7),
                card: Color32::from_rgb(0xF5, 0xF6, 0xF2),
                input: Color32::WHITE,
                border: Color32::from_rgb(0xCC, 0xD0, 0xC6),
                text: CHARCOAL,
                muted: Color32::from_rgb(0x61, 0x62, 0x5D),
                accent: CINNABAR,
                accent_soft: Color32::from_rgb(0xF6, 0xD3, 0xCF),
                action: ACTION,
                on_accent: Color32::WHITE,
                ok: Color32::from_rgb(0x26, 0x7A, 0x34),
            }
        }
    }
}

/// Usa a Segoe UI do Windows (com variação semibold para títulos), se existir.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut proportional = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut bold = proportional.clone();
    // no Linux: a fonte padrão do sistema (fontconfig), normal e negrito
    let read = |win: &str, pattern: &str| {
        let (path, index) = crate::tools::system_font(win, pattern)?;
        let mut data = egui::FontData::from_owned(std::fs::read(&path).ok()?);
        data.index = index;
        // Linux: a Noto CJK (a do Ubuntu) desenha os ideogramas um pouco abaixo das letras latinas
        if !cfg!(windows) && path.to_string_lossy().contains("CJK") {
            data.tweak.y_offset_factor = -0.075;
        }
        Some(data)
    };
    for (name, file, pattern, target) in [("segoe", "segoeui.ttf", "sans-serif", 0), ("segoe-sb", "seguisb.ttf", "sans-serif:semibold", 1)] {
        if let Some(data) = read(file, pattern) {
            fonts.font_data.insert(name.into(), std::sync::Arc::new(data));
            if target == 0 {
                proportional.insert(0, name.into());
            } else {
                bold.insert(0, name.into());
            }
        }
    }
    if !bold.first().is_some_and(|f| f == "segoe-sb") && proportional.first().is_some_and(|f| f == "segoe") {
        bold.insert(0, "segoe".into());
    }
    // escritas de outros idiomas: chinês (YaHei), japonês (Yu Gothic), coreano (Malgun) e formas árabes (Arial).
    // A fonte do idioma escolhido vem antes das outras: os ideogramas existem nas três, e misturar fontes deixa
    // kanji e kana desalinhados no japonês. (Cada uma entra na posição 2, então a última da lista fica primeiro.)
    let mut cjk = vec![("yahei", "msyh.ttc", "sans-serif:lang=zh-cn"), ("yugothic", "YuGothM.ttc", "sans-serif:lang=ja"), ("malgun", "malgun.ttf", "sans-serif:lang=ko")];
    let first = match crate::i18n::current().code {
        "ja" => "yugothic",
        "ko" => "malgun",
        _ => "yahei",
    };
    cjk.sort_by_key(|(name, _, _)| *name == first);
    cjk.push(("arial", "arial.ttf", "sans-serif:lang=ar"));
    for (name, file, pattern) in cjk {
        if let Some(mut data) = read(file, pattern) {
            if name == "yugothic" && cfg!(windows) {
                // a linha de base dela é outra: sem isto o japonês fica um terço da altura acima das letras latinas
                data.tweak.y_offset_factor = 0.33;
            }
            fonts.font_data.insert(name.into(), std::sync::Arc::new(data));
            let at = proportional.len().min(2);
            proportional.insert(at, name.into());
            let at = bold.len().min(2);
            bold.insert(at, name.into());
        }
    }
    // Android: setas e outros símbolos que a Roboto não tem
    if cfg!(target_os = "android") {
        if let Some(data) = read("", "symbols") {
            fonts.font_data.insert("simbolos".into(), std::sync::Arc::new(data));
            proportional.push("simbolos".into());
            bold.push("simbolos".into());
        }
    }
    fonts.families.insert(FontFamily::Proportional, proportional);
    fonts.families.insert(FontFamily::Name("bold".into()), bold);
    ctx.set_fonts(fonts);
    crate::widgets::fix_rtl_lines(ctx);
}

pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// Mistura duas cores (`t` = quanto de `b`).
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Cores dos controles do Fluent (botão, campo, caixa), derivadas da paleta: (normal, mouse em cima, apertado,
/// trilho do slider).
pub fn control(p: &Palette) -> (Color32, Color32, Color32, Color32) {
    if p.dark {
        (mix(p.card, p.text, 0.07), mix(p.card, p.text, 0.11), mix(p.card, p.text, 0.04), mix(p.card, p.text, 0.32))
    } else {
        (mix(p.card, Color32::WHITE, 0.8), mix(p.card, p.text, 0.035), mix(p.card, p.text, 0.06), mix(p.card, p.text, 0.42))
    }
}

static CURRENT: std::sync::Mutex<Option<Palette>> = std::sync::Mutex::new(None);

/// A paleta aplicada por último (para componentes que não a recebem).
pub fn current() -> Palette {
    CURRENT.lock().ok().and_then(|c| *c).unwrap_or_else(|| Palette::new(true))
}

pub fn apply(ctx: &egui::Context, p: &Palette) {
    if let Ok(mut c) = CURRENT.lock() {
        *c = Some(*p);
    }
    if crate::widgets::fluent() {
        return apply_fluent(ctx, p);
    }
    ctx.set_theme(if p.dark { egui::Theme::Dark } else { egui::Theme::Light });
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.window_stroke = Stroke::new(1.0f32, p.border);
    v.extreme_bg_color = p.input;
    v.faint_bg_color = p.card;
    v.code_bg_color = p.input;
    v.override_text_color = None; // o texto vem do fg_stroke; assim o texto de dica (placeholder) fica apagado
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.action;
    v.selection.stroke = Stroke::new(1.0f32, p.on_accent);
    v.slider_trailing_fill = true;
    let r = CornerRadius::same(if crate::widgets::fluent() { 4 } else { 5 });
    for (w, fill) in [
        (&mut v.widgets.noninteractive, p.card),
        (&mut v.widgets.inactive, p.input),
        (&mut v.widgets.hovered, p.input),
        (&mut v.widgets.active, p.accent_soft),
        (&mut v.widgets.open, p.input),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.corner_radius = r;
        w.fg_stroke = Stroke::new(1.0f32, p.text);
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0f32, p.border);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0f32, p.border);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0f32, p.accent);
    v.widgets.active.bg_stroke = Stroke::new(1.0f32, p.accent);
    v.widgets.open.bg_stroke = Stroke::new(1.0f32, p.accent);

    ctx.style_mut(|s| {
        s.visuals = v;
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        // caixas de seleção maiores: com 14px e cantos de 5px elas pareciam bolinhas
        s.spacing.icon_width = 16.0;
        s.spacing.icon_width_inner = 10.0;
        s.spacing.slider_width = 260.0;
        s.text_styles = [
            (TextStyle::Heading, FontId::new(26.0, bold())),
            (TextStyle::Body, FontId::proportional(14.5)),
            (TextStyle::Button, FontId::proportional(14.5)),
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
    });
}

/// Estilo A (Windows 11 Fluent, denso): controles de 26px preenchidos um tom acima do cartão, borda discreta que não
/// muda de cor no mouse, cantos de 4, texto de 13,5 e barras de rolagem finas que aparecem por cima.
fn apply_fluent(ctx: &egui::Context, p: &Palette) {
    ctx.set_theme(if p.dark { egui::Theme::Dark } else { egui::Theme::Light });
    let (fill, hover, press, _) = control(p);
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.window_stroke = Stroke::new(1.0f32, p.border);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_shadow = egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(if p.dark { 90 } else { 40 }) };
    v.popup_shadow = egui::epaint::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(if p.dark { 80 } else { 32 }) };
    v.extreme_bg_color = fill;
    v.faint_bg_color = p.card;
    v.code_bg_color = fill;
    v.override_text_color = None;
    v.hyperlink_color = p.accent;
    // seleção discreta (item de lista, botão ligado, texto marcado): o destaque cheio fica só para a ação
    v.selection.bg_fill = p.accent_soft;
    v.selection.stroke = Stroke::new(1.0f32, p.text);
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    let r = CornerRadius::same(4);
    let border = if p.dark { mix(p.card, p.text, 0.12) } else { mix(p.card, p.text, 0.13) };
    for (w, f) in [
        (&mut v.widgets.noninteractive, p.card),
        (&mut v.widgets.inactive, fill),
        (&mut v.widgets.hovered, hover),
        (&mut v.widgets.active, press),
        (&mut v.widgets.open, hover),
    ] {
        w.bg_fill = f;
        w.weak_bg_fill = f;
        w.corner_radius = r;
        w.expansion = 0.0;
        w.fg_stroke = Stroke::new(1.0f32, p.text);
        w.bg_stroke = Stroke::new(1.0f32, border);
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0f32, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0f32, p.text);

    ctx.style_mut(|s| {
        s.visuals = v;
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 3.0);
        s.spacing.interact_size = egui::vec2(32.0, 26.0);
        s.spacing.icon_width = 16.0;
        s.spacing.icon_width_inner = 9.0;
        s.spacing.icon_spacing = 6.0;
        s.spacing.slider_width = 220.0;
        s.spacing.slider_rail_height = 4.0;
        s.spacing.combo_height = 320.0;
        s.spacing.menu_margin = egui::Margin::same(4);
        s.spacing.window_margin = egui::Margin::same(12);
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        s.text_styles = [
            (TextStyle::Heading, FontId::new(20.0, bold())),
            (TextStyle::Body, FontId::proportional(13.5)),
            (TextStyle::Button, FontId::proportional(13.5)),
            (TextStyle::Small, FontId::proportional(11.5)),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ]
        .into();
        // toque: alvos de 36 dp (o tamanho dos botões do Material), um pouco mais de espaço e texto um pouco maior (sem
        // mudar as cores nem os cantos). Com 44 os editores ficavam com botões grandes demais.
        if crate::widgets::touch() {
            s.spacing.item_spacing = egui::vec2(8.0, 6.0);
            s.spacing.button_padding = egui::vec2(12.0, 6.0);
            s.spacing.interact_size = egui::vec2(40.0, 36.0);
            s.spacing.icon_width = 22.0;
            s.spacing.icon_width_inner = 12.0;
            s.spacing.icon_spacing = 8.0;
            s.spacing.slider_rail_height = 6.0;
            s.spacing.scroll = egui::style::ScrollStyle::floating();
            for (style, size) in [(TextStyle::Body, 14.5), (TextStyle::Button, 14.5), (TextStyle::Small, 12.0)] {
                if let Some(f) = s.text_styles.get_mut(&style) {
                    f.size = size;
                }
            }
            // arrastar rola a página, como em todo app de celular
            s.interaction.selectable_labels = false;
        }
    });
}
