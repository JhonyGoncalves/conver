//! Navegador de arquivos do próprio Conver, para telas de toque (Android). Lá não há a janela de arquivos do sistema
//! que um app nativo abra e espere: quem pede recebe um número (`ask`) e busca a resposta nos quadros seguintes
//! (`take`). No PC a janela do sistema continua (`files` / `folder` respondem na hora).
//!
//! `Dialog` tem a cara do `rfd::FileDialog` (abrir, abrir vários, pasta, salvar como) e responde por uma chave fixa do
//! lugar que pediu (`got`): assim a tela não precisa guardar nada. `confirm`/`confirmed` e `alert` fazem o mesmo com as
//! perguntas de sim/não e os avisos (no PC, a caixa do sistema; no toque, uma caixa do Conver).
//!
//! Os caminhos são de verdade (o ffmpeg e as outras ferramentas abrem arquivos pelo caminho): no Android o app pede o
//! acesso a todos os arquivos (`android::files_allowed`), que vale fora da Play Store.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use eframe::egui::{self, Align2, Color32, FontId, Frame, Margin, RichText, Sense, Stroke, vec2};

use crate::theme::{Palette, bold};
use crate::{tools, widgets};

#[derive(Clone, Copy, PartialEq)]
pub enum Want {
    Files,
    Folder,
    /// Salvar como: pasta + nome do arquivo.
    Save,
}

struct Request {
    key: String,
    want: Want,
    title: String,
    dir: PathBuf,
    picked: Vec<PathBuf>,
    /// Extensões aceitas (minúsculas, sem ponto); vazio = todas.
    exts: Vec<String>,
    /// Escolher vários (só em `Want::Files`); com um só, tocar no arquivo já responde.
    many: bool,
    /// Nome do arquivo em `Want::Save`.
    name: String,
    /// Conteúdo de `dir`: (caminho, é pasta, tamanho, modificado).
    list: Option<Vec<(PathBuf, bool, u64, std::time::SystemTime)>>,
}

struct Question {
    key: String,
    text: String,
    /// `false` = só um aviso (botão OK).
    yes_no: bool,
}

#[derive(Default)]
struct State {
    open: Option<Request>,
    done: HashMap<String, Vec<PathBuf>>,
    next: u64,
    question: Option<Question>,
    answers: HashMap<String, bool>,
    /// Última pasta usada no navegador (o próximo pedido começa nela).
    last_dir: Option<PathBuf>,
    /// Pedidos ao seletor do Android: número → chave de quem pediu.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    sys: HashMap<i32, String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap();
    f(g.get_or_insert_with(State::default))
}

/// O navegador do Conver substitui a janela do sistema (toque).
pub fn in_app() -> bool {
    widgets::touch()
}

/// Pasta de partida: o armazenamento do aparelho (Android) ou a pasta pessoal.
fn root() -> PathBuf {
    if cfg!(target_os = "android") { PathBuf::from("/storage/emulated/0") } else { tools::home().unwrap_or_else(|| PathBuf::from("/")) }
}

/// Abre o navegador e devolve o número da resposta (veja `take`).
pub fn ask(want: Want, title: &str) -> u64 {
    ask_for(want, title, Vec::new())
}

fn ask_for(want: Want, title: &str, exts: Vec<String>) -> u64 {
    with(|s| {
        s.next += 1;
        let ticket = s.next;
        open(s, format!("#{ticket}"), want, title, exts, true, String::new(), None);
        ticket
    })
}

#[allow(clippy::too_many_arguments)]
fn open(s: &mut State, key: String, want: Want, title: &str, exts: Vec<String>, many: bool, name: String, dir: Option<PathBuf>) {
    // no Android, o seletor do próprio aparelho; o navegador do Conver só se ele não abrir
    #[cfg(target_os = "android")]
    {
        s.next += 1;
        let code = 1000 + (s.next % 100_000) as i32;
        let what = match want {
            Want::Files => crate::android::Pick::Open { mimes: mimes_for(&exts), many },
            Want::Folder => crate::android::Pick::Folder,
            Want::Save => crate::android::Pick::Save { mime: String::new(), name: name.clone() },
        };
        s.sys.insert(code, key.clone());
        if crate::android::pick(code, what, system_done) {
            return;
        }
        s.sys.remove(&code);
    }
    // abrir arquivos começa nos recentes (no toque), a não ser que quem pediu diga a pasta
    let start = if want == Want::Files && in_app() { Some(recent_dir()) } else { s.last_dir.clone().filter(|d| d.is_dir()) };
    let dir = dir.filter(|d| d.is_dir()).or(start).unwrap_or_else(root);
    s.open = Some(Request { key, want, title: title.to_string(), dir, picked: Vec::new(), exts, many, name, list: None });
}

/// A resposta de `ask`, quando a pessoa escolheu (lê e apaga). Cancelar não responde nada.
pub fn take(ticket: u64) -> Option<Vec<PathBuf>> {
    with(|s| s.done.remove(&format!("#{ticket}")))
}

/// Um pedido de arquivo com a cara do `rfd::FileDialog`. A resposta vem por `got(chave)` (ou `got_one`), no mesmo quadro
/// no PC e num seguinte no toque; por isso confira `got` a cada quadro, fora do `if` do clique.
pub struct Dialog {
    key: String,
    title: String,
    filters: Vec<(String, Vec<String>)>,
    name: String,
    dir: Option<PathBuf>,
}

impl Dialog {
    pub fn new(key: &str) -> Self {
        Self { key: key.to_string(), title: String::new(), filters: Vec::new(), name: String::new(), dir: None }
    }
    /// Título (texto em português: é traduzido aqui).
    pub fn title(mut self, title: &str) -> Self {
        self.title = title.to_string();
        self
    }
    /// Filtro (nome em português, traduzido aqui).
    pub fn filter(mut self, name: &str, exts: &[&str]) -> Self {
        self.filters.push((name.to_string(), exts.iter().map(|e| e.to_lowercase()).collect()));
        self
    }
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }
    pub fn dir(mut self, dir: Option<&Path>) -> Self {
        self.dir = dir.map(Path::to_path_buf);
        self
    }
    fn system(&self) -> rfd::FileDialog {
        let mut d = rfd::FileDialog::new();
        if !self.title.is_empty() {
            d = d.set_title(crate::i18n::tr(&self.title));
        }
        for (n, e) in &self.filters {
            d = d.add_filter(crate::i18n::tr(n), e);
        }
        if let Some(dir) = &self.dir {
            d = d.set_directory(dir);
        }
        if !self.name.is_empty() {
            d = d.set_file_name(&self.name);
        }
        d
    }
    fn exts(&self) -> Vec<String> {
        self.filters.iter().flat_map(|(_, e)| e.iter().cloned()).collect()
    }
    fn ask(self, want: Want, many: bool, title: &str) {
        let title = if self.title.is_empty() { title.to_string() } else { self.title.clone() };
        let exts = self.exts();
        with(|s| open(s, self.key, want, &title, exts, many, self.name, self.dir));
    }
    fn answer(key: String, got: Option<Vec<PathBuf>>) {
        if let Some(list) = got.filter(|l| !l.is_empty()) {
            with(|s| s.done.insert(key, list));
        }
    }
    pub fn pick_file(self) {
        if in_app() {
            return self.ask(Want::Files, false, "Escolher arquivo");
        }
        let got = self.system().pick_file().map(|f| vec![f]);
        Self::answer(self.key, got);
    }
    pub fn pick_files(self) {
        if in_app() {
            return self.ask(Want::Files, true, "Escolher arquivos");
        }
        let got = self.system().pick_files();
        Self::answer(self.key, got);
    }
    pub fn pick_folder(self) {
        if in_app() {
            return self.ask(Want::Folder, false, "Escolher pasta");
        }
        let got = self.system().pick_folder().map(|f| vec![f]);
        Self::answer(self.key, got);
    }
    pub fn save_file(self) {
        if in_app() {
            return self.ask(Want::Save, false, "Salvar como");
        }
        let got = self.system().save_file().map(|f| vec![f]);
        Self::answer(self.key, got);
    }
}

/// O que a pessoa escolheu no `Dialog` desta chave (lê e apaga).
pub fn got(key: &str) -> Option<Vec<PathBuf>> {
    with(|s| s.done.remove(key))
}

/// Como `got`, só o primeiro.
pub fn got_one(key: &str) -> Option<PathBuf> {
    got(key).and_then(|l| l.into_iter().next())
}

/// Pergunta de sim/não. A resposta "sim" chega por `confirmed(chave)`; "não" não responde nada.
pub fn confirm(key: &str, text: &str) {
    if in_app() {
        with(|s| s.question = Some(Question { key: key.to_string(), text: text.to_string(), yes_no: true }));
        return;
    }
    if crate::pages::confirm(&crate::i18n::tr(text)) {
        with(|s| s.answers.insert(key.to_string(), true));
    }
}

/// Como `confirm`, mas sem perguntar quando `skip` (ex.: nada a perder): já vale como "sim".
pub fn confirm_unless(skip: bool, key: &str, text: &str) {
    if skip {
        with(|s| s.answers.insert(key.to_string(), true));
    } else {
        confirm(key, text);
    }
}

/// A pessoa disse "sim" à pergunta desta chave (lê e apaga).
pub fn confirmed(key: &str) -> bool {
    with(|s| s.answers.remove(key).unwrap_or(false))
}

/// Um aviso com OK (texto já traduzido ou em português: passa por `tr`).
pub fn alert(text: impl Into<String>) {
    let text = text.into();
    if in_app() {
        with(|s| s.question = Some(Question { key: String::new(), text, yes_no: false }));
    } else {
        rfd::MessageDialog::new().set_title(crate::i18n::tr("Conver")).set_description(crate::i18n::tr(&text)).show();
    }
}

/// Pede arquivos: no PC, a janela do sistema responde na hora; no toque, `None` agora e a resposta por `take(*pending)`.
/// `exts` filtra o navegador do Conver (vazio = todos); a janela do sistema tem os filtros dela em `dialog`.
pub fn files(pending: &mut Option<u64>, title: &str, exts: &[&str], dialog: impl FnOnce() -> Option<Vec<PathBuf>>) -> Option<Vec<PathBuf>> {
    if in_app() {
        *pending = Some(ask_for(Want::Files, title, exts.iter().map(|e| e.to_lowercase()).collect()));
        None
    } else {
        dialog()
    }
}

/// Pede uma pasta, como `files`.
pub fn folder(pending: &mut Option<u64>, title: &str, dialog: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    if in_app() {
        *pending = Some(ask(Want::Folder, title));
        None
    } else {
        dialog()
    }
}

/// Resposta pendente de `files`/`folder`, quando chegar.
pub fn poll(pending: &mut Option<u64>) -> Option<Vec<PathBuf>> {
    let got = take((*pending)?)?;
    *pending = None;
    Some(got)
}

/// Tela a redesenhar quando a resposta do seletor do Android chegar (numa thread qualquer).
static CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();

/// Resposta do seletor do Android (vazia = cancelado).
#[cfg(target_os = "android")]
fn system_done(code: i32, paths: Vec<PathBuf>) {
    with(|s| {
        if let Some(key) = s.sys.remove(&code)
            && !paths.is_empty()
        {
            s.done.insert(key, paths);
        }
    });
    if let Some(c) = CTX.get() {
        c.request_repaint();
    }
}

/// Os tipos MIME para o seletor do Android a partir das extensões aceitas (um tipo desconhecido = todos os arquivos).
#[cfg(target_os = "android")]
fn mimes_for(exts: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in exts {
        // i18n: fora
        let m = match e.as_str() {
            "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "heic" | "heif" | "avif" | "ico" | "svg" | "jfif" => "image/*",
            "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" | "3gp" | "flv" | "wmv" | "ts" | "mts" | "m2ts" | "mpg" | "mpeg" => "video/*",
            "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "wma" | "amr" | "aiff" | "aif" => "audio/*",
            "pdf" => "application/pdf",
            "json" => "application/json",
            "zip" => "application/zip",
            _ => return Vec::new(),
        };
        // i18n: dentro
        if !out.iter().any(|o| o == m) {
            out.push(m.to_string());
        }
    }
    out
}

/// "Pasta" de mentira com os arquivos mais recentes do aparelho (de todas as pastas comuns).
fn recent_dir() -> PathBuf {
    PathBuf::from("::recentes")
}

fn is_recent(dir: &Path) -> bool {
    dir == recent_dir()
}

/// Os arquivos mais novos das pastas comuns (câmera, imagens, vídeos, música, downloads, documentos, gravações), até
/// 4 níveis abaixo de cada uma, só os que a ferramenta aceita (`exts`; vazio = todos). Os 80 mais novos.
fn list_recent(exts: &[String]) -> Vec<(PathBuf, bool, u64, std::time::SystemTime)> {
    let base = root();
    let mut out = Vec::new();
    let mut seen = 0usize;
    fn walk(dir: &Path, depth: u32, exts: &[String], out: &mut Vec<(PathBuf, bool, u64, std::time::SystemTime)>, seen: &mut usize) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            *seen += 1;
            if *seen > 20_000 {
                return;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let Ok(m) = e.metadata() else { continue };
            let path = e.path();
            if m.is_dir() {
                if depth < 4 && !name.eq_ignore_ascii_case(".thumbnails") {
                    walk(&path, depth + 1, exts, out, seen);
                }
            } else if exts.is_empty() || exts.contains(&tools::ext_lower(&path)) {
                out.push((path, false, m.len(), m.modified().unwrap_or(std::time::UNIX_EPOCH)));
            }
        }
    }
    // i18n: fora
    let places = if cfg!(target_os = "android") {
        vec!["DCIM", "Pictures", "Movies", "Music", "Download", "Documents", "Recordings"]
    } else {
        vec!["Pictures", "Videos", "Music", "Downloads", "Documents", "Desktop"]
    };
    // i18n: dentro
    for sub in places {
        walk(&base.join(sub), 1, exts, &mut out, &mut seen);
    }
    out.sort_by(|a, b| b.3.cmp(&a.3));
    out.truncate(80);
    out
}

fn list_dir(dir: &Path) -> Vec<(PathBuf, bool, u64, std::time::SystemTime)> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((e.path(), m.is_dir(), m.len(), m.modified().unwrap_or(std::time::UNIX_EPOCH)))
        })
        .collect();
    // pastas primeiro (por nome); arquivos do mais novo para o mais velho, como na galeria do celular
    out.sort_by(|a, b| match (a.1, b.1) {
        (true, true) => a.0.file_name().map(|n| n.to_string_lossy().to_lowercase()).cmp(&b.0.file_name().map(|n| n.to_string_lossy().to_lowercase())),
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (false, false) => b.3.cmp(&a.3),
    });
    out
}

fn icon_for(path: &Path, dir: bool) -> &'static str {
    if dir {
        return "pasta";
    }
    let e = tools::ext_lower(path);
    if crate::imaging::IMAGE_EXTS.contains(&e.as_str()) {
        "imagem"
    } else if crate::video::VIDEO_EXTS.contains(&e.as_str()) {
        "video"
    } else if crate::media::AUDIO_EXTS.contains(&e.as_str()) {
        "audio"
    } else {
        "documento"
    }
}

/// Atalhos do topo: (nome, pasta dentro da raiz).
const PLACES: &[(&str, &str)] = &[
    ("Downloads", if cfg!(target_os = "android") { "Download" } else { "Downloads" }),
    ("Câmera", "DCIM/Camera"),
    ("Imagens", "Pictures"),
    ("Vídeos", if cfg!(target_os = "android") { "Movies" } else { "Videos" }),
    ("Música", "Music"),
    ("Documentos", "Documents"),
];

/// Desenha o navegador, se alguém pediu. Chamado uma vez por quadro, depois das telas.
pub fn ui(ctx: &egui::Context, p: &Palette) {
    let _ = CTX.set(ctx.clone());
    let mut g = STATE.lock().unwrap();
    let s = g.get_or_insert_with(State::default);
    question_ui(ctx, p, s);
    let Some(req) = s.open.as_mut() else { return };
    // Android: sem o acesso a todos os arquivos, a lista viria vazia
    #[cfg(target_os = "android")]
    let allowed = crate::android::files_allowed();
    #[cfg(not(target_os = "android"))]
    let allowed = true;
    if req.list.is_none() && allowed {
        req.list = Some(if is_recent(&req.dir) { list_recent(&req.exts) } else { list_dir(&req.dir) });
    }
    let screen = widgets::safe_rect(ctx);
    let compact = widgets::compact();
    let (w, h) = if compact { (screen.width(), screen.height()) } else { (screen.width().min(640.0), (screen.height() * 0.86).min(820.0)) };
    let id = egui::Id::new("navegador_arquivos");
    let area = egui::Modal::default_area(id).fixed_pos(screen.center() - vec2(w, h) / 2.0).default_size(vec2(w, h));
    let mut close = false;
    let mut finish: Option<Vec<PathBuf>> = None;
    let mut go: Option<PathBuf> = None;
    egui::Modal::new(id)
        .area(area)
        .frame(Frame::default().fill(p.bg).stroke(Stroke::new(1.0f32, p.border)).corner_radius(if compact { 0 } else { 12 }).inner_margin(Margin::symmetric(14, 12)))
        .show(ctx, |ui| {
            ui.set_width(w - 28.0);
            ui.set_height(h - 24.0);
            ui.with_layout(widgets::down(), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::i18n::tr(&req.title)).family(bold()).size(18.0).color(p.text));
                    ui.with_layout(widgets::back(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::image(crate::ico::img("fechar", 16.0)).frame(false).min_size(vec2(40.0, 40.0))).clicked() {
                            close = true;
                        }
                    });
                });
                if !allowed {
                    ui.add_space(24.0);
                    widgets::card(ui, p, |ui| {
                        ui.label(RichText::new(crate::i18n::tr("O Conver precisa de acesso aos arquivos")).family(bold()).size(15.0).color(p.text));
                        ui.label(RichText::new(crate::i18n::tr("Para abrir fotos, vídeos e documentos do aparelho e salvar os resultados ao lado deles. Na tela que abrir, ligue a opção do Conver e volte.")).color(p.muted));
                        ui.add_space(8.0);
                        if widgets::primary(ui, p, "Permitir acesso", true) {
                            #[cfg(target_os = "android")]
                            crate::android::ask_files();
                        }
                    });
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
                    return;
                }
                // atalhos
                egui::ScrollArea::horizontal().id_salt("lugares").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let base = root();
                        let mut chip = |ui: &mut egui::Ui, label: &str, to: PathBuf| {
                            let on = req.dir == to;
                            let b = egui::Button::new(RichText::new(crate::i18n::tr(label)).size(14.0).color(p.text))
                                .fill(if on { p.accent_soft } else { p.card })
                                .stroke(Stroke::new(1.0f32, if on { p.accent } else { p.border }))
                                .corner_radius(8)
                                .min_size(vec2(0.0, 36.0));
                            if ui.add(b).clicked() {
                                go = Some(to);
                            }
                        };
                        if req.want == Want::Files {
                            chip(ui, "Recentes", recent_dir());
                        }
                        chip(ui, if cfg!(target_os = "android") { "Aparelho" } else { "Pasta pessoal" }, base.clone());
                        for (label, sub) in PLACES {
                            let to = base.join(sub);
                            if to.is_dir() {
                                chip(ui, label, to);
                            }
                        }
                    });
                });
                ui.add_space(6.0);
                // onde está: voltar uma pasta e o nome
                ui.horizontal(|ui| {
                    let up = req.dir.parent().filter(|_| req.dir != root() && !is_recent(&req.dir)).map(Path::to_path_buf);
                    let arrow = if widgets::rtl() { "chevron_direita" } else { "chevron_esquerda" };
                    if ui.add_enabled(up.is_some(), egui::Button::image(crate::ico::img(arrow, 16.0)).min_size(vec2(40.0, 36.0))).clicked() {
                        go = up;
                    }
                    let name = if is_recent(&req.dir) {
                        crate::i18n::tr("Recentes")
                    } else if req.dir == root() { crate::i18n::tr(if cfg!(target_os = "android") { "Aparelho" } else { "Pasta pessoal" }) } else { tools::file_name(&req.dir) };
                    ui.add(egui::Label::new(RichText::new(name).family(bold()).size(15.0).color(p.text)).truncate());
                });
                ui.add_space(4.0);
                let foot = 60.0;
                let list_h = (ui.available_height() - foot).max(120.0);
                let list = req.list.clone().unwrap_or_default();
                let mut toggle = None;
                egui::ScrollArea::vertical().id_salt(("pasta", req.dir.clone())).max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, false]).show(ui, |ui| {
                    if list.is_empty() {
                        ui.add_space(30.0);
                        let empty = if is_recent(&req.dir) { "Nenhum arquivo recente deste tipo." } else { "Pasta vazia" };
                        ui.vertical_centered(|ui| ui.label(RichText::new(crate::i18n::tr(empty)).color(p.muted)));
                    }
                    for (path, dir, size, _) in &list {
                        // escolhendo pasta, os arquivos aparecem apagados (só para orientar)
                        let dim = !dir && (req.want == Want::Folder || !(req.exts.is_empty() || req.exts.contains(&tools::ext_lower(path))));
                        let on = req.picked.contains(path) || (req.want == Want::Save && !dir && tools::file_name(path) == req.name);
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), if dim { Sense::hover() } else { Sense::click() });
                        let painter = ui.painter();
                        if on {
                            painter.rect_filled(rect, 8, p.accent_soft);
                        } else if resp.is_pointer_button_down_on() || resp.hovered() {
                            painter.rect_filled(rect, 8, p.card);
                        }
                        let rtl = widgets::rtl();
                        let (ix, tx, align) = if rtl { (rect.right() - 22.0, rect.right() - 46.0, Align2::RIGHT_CENTER) } else { (rect.left() + 22.0, rect.left() + 46.0, Align2::LEFT_CENTER) };
                        let color = if dim { p.muted } else if *dir { p.accent } else { p.text };
                        crate::ico::text(&painter, egui::pos2(ix, rect.center().y), Align2::CENTER_CENTER, icon_for(path, *dir), 20.0, color);
                        let room = rect.width() - 46.0 - 44.0;
                        let mut job = egui::text::LayoutJob::simple_singleline(tools::file_name(path), FontId::proportional(15.0), if dim { p.muted } else { p.text });
                        job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                        let galley = ui.fonts(|f| f.layout_job(job));
                        let y = if *dir { rect.center().y - galley.size().y / 2.0 } else { rect.top() + 8.0 };
                        let x = if rtl { tx - galley.size().x } else { tx };
                        painter.galley(egui::pos2(x, y), galley, p.text);
                        if !dir {
                            // nos recentes, a pasta de onde o arquivo é
                            let sub = if is_recent(&req.dir) {
                                format!("{}  •  {}", tools::human_size(*size), path.parent().map(tools::file_name).unwrap_or_default())
                            } else {
                                tools::human_size(*size)
                            };
                            painter.text(egui::pos2(tx, rect.bottom() - 13.0), align, sub, FontId::proportional(12.5), p.muted);
                        }
                        let end = if rtl { rect.left() + 22.0 } else { rect.right() - 22.0 };
                        if *dir {
                            crate::ico::text(&painter, egui::pos2(end, rect.center().y), Align2::CENTER_CENTER, if rtl { "chevron_esquerda" } else { "chevron_direita" }, 16.0, p.muted);
                        } else if on {
                            painter.circle_filled(egui::pos2(end, rect.center().y), 11.0, p.action);
                            crate::ico::text(&painter, egui::pos2(end, rect.center().y), Align2::CENTER_CENTER, "ok", 14.0, Color32::WHITE);
                        }
                        if resp.clicked() {
                            if *dir {
                                go = Some(path.clone());
                            } else {
                                toggle = Some(path.clone());
                            }
                        }
                    }
                });
                if let Some(t) = toggle {
                    if req.want == Want::Save {
                        req.name = tools::file_name(&t);
                    } else if !req.many {
                        finish = Some(vec![t]);
                    } else if let Some(i) = req.picked.iter().position(|x| *x == t) {
                        req.picked.remove(i);
                    } else {
                        req.picked.push(t);
                    }
                }
                ui.add_space(8.0);
                if req.want == Want::Save {
                    let exists = !req.name.trim().is_empty() && req.dir.join(save_name(req)).is_file();
                    ui.add(egui::TextEdit::singleline(&mut req.name).hint_text(crate::i18n::tr("Nome do arquivo")).desired_width(f32::INFINITY).min_size(vec2(0.0, 36.0)));
                    if exists {
                        ui.label(RichText::new(crate::i18n::tr("Já existe um arquivo com esse nome: ele será substituído.")).size(12.5).color(p.muted));
                    }
                }
                ui.horizontal(|ui| {
                    ui.with_layout(widgets::back(egui::Align::Center), |ui| {
                        match req.want {
                            Want::Save => {
                                if widgets::primary(ui, p, "Salvar", !req.name.trim().is_empty()) {
                                    finish = Some(vec![req.dir.join(save_name(req))]);
                                }
                            }
                            Want::Files if !req.many => {}
                            Want::Files => {
                                let n = req.picked.len();
                                let label = if n > 1 { crate::i18n::tr(format!("Abrir {n} arquivos")) } else { crate::i18n::tr("Abrir") };
                                if widgets::primary(ui, p, &label, n > 0) {
                                    finish = Some(req.picked.clone());
                                }
                            }
                            Want::Folder => {
                                if widgets::primary(ui, p, "Usar esta pasta", true) {
                                    finish = Some(vec![req.dir.clone()]);
                                }
                            }
                        }
                        if widgets::secondary(ui, p, "Cancelar", true) {
                            close = true;
                        }
                    });
                });
            });
        });
    if let Some(d) = go {
        req.dir = d;
        req.list = None;
    }
    if let Some(list) = finish {
        if !is_recent(&req.dir) {
            s.last_dir = Some(req.dir.clone());
        }
        s.done.insert(req.key.clone(), list);
        close = true;
    }
    if close {
        s.open = None;
    }
}

/// Nome final ao salvar: sem barras e com a extensão do filtro, se faltar.
fn save_name(req: &Request) -> String {
    let name = req.name.trim().replace(['/', '\\'], "_");
    let ext = tools::ext_lower(Path::new(&name));
    match req.exts.first() {
        Some(first) if !req.exts.contains(&ext) => format!("{name}.{first}"),
        _ => name,
    }
}

/// Pergunta de sim/não ou aviso, no meio da tela.
fn question_ui(ctx: &egui::Context, p: &Palette, s: &mut State) {
    let Some(q) = s.question.as_ref() else { return };
    let screen = widgets::safe_rect(ctx);
    let w = (screen.width() - 32.0).min(420.0);
    let mut answer: Option<bool> = None;
    let id = egui::Id::new("pergunta_conver");
    let area = egui::Modal::default_area(id).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).default_width(w);
    egui::Modal::new(id)
        .area(area)
        .frame(Frame::default().fill(p.bg).stroke(Stroke::new(1.0f32, p.border)).corner_radius(12).inner_margin(Margin::same(18)))
        .show(ctx, |ui| {
            ui.set_width(w - 36.0);
            ui.with_layout(widgets::down(), |ui| {
                ui.label(RichText::new(crate::i18n::tr(&q.text)).size(15.0).color(p.text));
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.with_layout(widgets::back(egui::Align::Center), |ui| {
                        if q.yes_no {
                            if widgets::primary(ui, p, "Sim", true) {
                                answer = Some(true);
                            }
                            if widgets::secondary(ui, p, "Não", true) {
                                answer = Some(false);
                            }
                        } else if widgets::primary(ui, p, "OK", true) {
                            answer = Some(false);
                        }
                    });
                });
            });
        });
    if let Some(a) = answer {
        if a {
            s.answers.insert(q.key.clone(), true);
        }
        s.question = None;
    }
}

/// Fecha o navegador ou a pergunta (o Voltar do Android). Devolve se estava aberto.
pub fn close() -> bool {
    with(|s| s.question.take().is_some() || s.open.take().is_some())
}
