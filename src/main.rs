#![windows_subsystem = "windows"]
//! Conver — conversor universal.

mod ai;
mod ai_api;
mod cut_preset;
mod llm;
mod audioclass;
mod bgpage;
mod bgremove;
mod captions;
mod captions_page;
mod classify;
mod triggers;
mod watermark;
mod captura;
mod cli;
mod dictation;
mod docscan;
mod download;
mod editpage;
mod extras;
mod extras2;
mod extras3;
mod extras4;
mod extras5;
mod extras6;
mod extras7;
mod icons;
mod highlights;
mod reframe;
mod restore;
mod cloud;
mod faces;
mod flow;
mod flows_page;
mod history;
mod i18n;
mod ico;
mod imagegen;
mod imaging;
mod inpaint;
mod info;
mod integration;
mod job;
mod kokoro;
mod media;
mod media_extra;
mod media_page;
mod models;
mod notify;
mod ocr;
mod optimize_page;
mod focus;
mod cleanwin;
mod space;
mod sysmon;
mod winsys;
mod ops;
mod pages;
mod pdf;
mod pdf_extra;
mod pdf_tables;
mod presets;
mod qr;
mod recorder;
mod rename;
mod screenrec;
#[cfg(target_os = "linux")]
mod portal;
mod picker;
#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
mod mic;
#[cfg(target_os = "android")]
mod pyrt;
// no PC o piper.exe continua; este é o do Android (e do teste que compara os dois)
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod piper;
mod search;
mod paste;
mod segment;
mod sfx;
mod subdl;
mod photo;
mod photo_page;
mod vedit;
mod vexport;
mod vfx;
mod beats;
mod vmedia;
mod vplay;
mod vcompose;
mod video_page;
mod smartcut;
mod separate;
mod theme;
mod tools;
mod ui2;
mod trim_page;
mod transcribe;
mod translate;
mod tts;
mod updater;
mod upscale;
mod video;
mod watch;
mod welcome;
mod widgets;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CursorIcon, FontId, Frame, Layout, Margin, ProgressBar, RichText, Sense, Stroke,
    TextureHandle, TextureOptions, Ui, vec2,
};
use serde::{Deserialize, Serialize};

use extras::{HistoryPage, QrPage, RenamePage};
use extras2::{PdfPage, PdfTool, WatchPage};
use extras4::{PresetsPage, ScreenPage, SeparatePage, TranscribePage};
use extras3::{InfoPage, OcrPage, RecorderPage};
use job::Job;
use media_page::{MTool, MediaPage};
use pages::{DownloadPage, ImagePage, ImgTool};
use theme::{Palette, bold};
use widgets::{Durations, FileQueue, Thumbs, card, row};

const LOGO_PNG: &[u8] = include_bytes!("../assets/logo.png");

// ------------------------------------------------------------ configurações

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub(crate) struct Config {
    dark: bool,
    download_dir: Option<PathBuf>,
    notify: bool,
    sound: bool,
    check_updates: bool,
    lang: String,
    /// A tela de boas-vindas já foi vista (quem já usava o Conver antes dela não a vê).
    #[serde(default = "sim")]
    pub(crate) welcome_done: bool,
    /// 2 = interface 2.0 (o padrão, também para quem atualiza), 1 = clássica.
    interface: u8,
    /// Na interface 2.0, o tema acompanha o do Windows (senão vale `dark`).
    follow_system: bool,
    /// Ferramentas usadas por último (ids de `page_id`), para a tela inicial.
    recent: Vec<String>,
    /// Ferramentas fixadas na barra lateral da interface 2.0 (ids de `page_id`), na ordem em que foram fixadas.
    pub(crate) favorites: Vec<String>,
    /// Tema da interface 2.0 (id de `ui2::THEMES`); vazio = deduzir de `follow_system` e `dark` (configurações da 2.0.0).
    theme: String,
    /// Som curto ao soltar arquivos na janela.
    drop_sound: bool,
}

fn sim() -> bool {
    true
}

impl Default for Config {
    fn default() -> Self {
        Self {
            dark: false,
            download_dir: None,
            notify: true,
            sound: true,
            check_updates: true,
            lang: i18n::system_default().into(),
            welcome_done: false,
            interface: 2,
            follow_system: true,
            recent: Vec::new(),
            favorites: Vec::new(),
            theme: "system".into(),
            drop_sound: true,
        }
    }
}

fn config_path() -> PathBuf {
    tools::app_dir().join("config.json")
}

impl Config {
    fn load() -> Self {
        let mut c: Self = std::fs::read_to_string(config_path())
            .ok()
            .and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        if c.theme.is_empty() {
            c.theme = if c.follow_system { "system" } else if c.dark { "dark" } else { "light" }.into();
        }
        c
    }

    fn save(&self) {
        let _ = std::fs::create_dir_all(tools::app_dir());
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(config_path(), s);
        }
    }

    fn download_dir(&self) -> PathBuf {
        self.download_dir.clone().filter(|d| d.is_dir()).unwrap_or_else(|| {
            Some(crate::tools::user_dir("Downloads")).unwrap_or_else(tools::exe_dir)
        })
    }
}

// ------------------------------------------------------------------- app

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    /// Tela inicial da interface 2.0.
    Home,
    Img(ImgTool),
    Media(MTool),
    Download,
    Pdf(PdfTool),
    Watch,
    Recorder,
    Ocr,
    Info,
    Rename,
    Qr,
    History,
    Settings,
    Transcribe,
    Separate,
    Screen,
    Presets,
    Flows,
    Captions,
    Eraser,
    Watermark,
    Faces,
    VideoAdjust,
    Translate,
    Scan,
    BgRemove,
    ImageEdit,
    Tts,
    ImageGen,
    Dictation,
    Icons,
    Reframe,
    Highlights,
    Restore,
    Colorize,
    Photo,
    Video,
    Optimize,
}

const IMG_TOOLS: [ImgTool; 10] = [
    ImgTool::Resize,
    ImgTool::Compress,
    ImgTool::Quality,
    ImgTool::Convert,
    ImgTool::Transform,
    ImgTool::Strip,
    ImgTool::Pdf,
    ImgTool::Adjust,
    ImgTool::RemoveBg,
    ImgTool::Upscale,
];

const MEDIA_TOOLS: [MTool; 18] = [
    MTool::VConvert,
    MTool::VCompress,
    MTool::VTrim,
    MTool::Merge,
    MTool::Speed,
    MTool::AudioFrames,
    MTool::AConvert,
    MTool::ATrim,
    MTool::Normalize,
    MTool::ACompress,
    MTool::Gif,
    MTool::VTransform,
    MTool::Subtitles,
    MTool::Music,
    MTool::AMerge,
    MTool::Denoise,
    MTool::Voice,
    MTool::Silence,
];

const NAV: &[(&str, &[(Page, &str)])] = &[
    ("AUTOMAÇÃO", &[(Page::Flows, "Fluxos de automação")]),
    (
        "IMAGEM",
        &[
            (Page::Photo, "Editor de imagens"),
            (Page::Img(ImgTool::Resize), "Redimensionar"),
            (Page::Img(ImgTool::Compress), "Comprimir"),
            (Page::Img(ImgTool::Quality), "Diminuir qualidade"),
            (Page::Img(ImgTool::Convert), "Converter formato"),
            (Page::BgRemove, "Remover fundo"),
            (Page::Eraser, "Apagar objeto"),
            (Page::Faces, "Desfocar rostos"),
            (Page::ImageGen, "Gerar imagem"),
            (Page::ImageEdit, "Editar imagem"),
            (Page::Img(ImgTool::Upscale), "Ampliar com IA"),
            (Page::Restore, "Restaurar foto"),
            (Page::Colorize, "Colorir foto"),
            (Page::Img(ImgTool::Transform), "Girar / recortar"),
            (Page::Img(ImgTool::Adjust), "Ajustes de cor"),
            (Page::Img(ImgTool::Strip), "Remover metadados"),
            (Page::Img(ImgTool::Pdf), "Imagens → PDF"),
            (Page::Icons, "Ícones e favicon"),
            (Page::Ocr, "Texto de imagem (OCR)"),
            (Page::Scan, "Escanear documento"),
        ],
    ),
    (
        "VÍDEO",
        &[
            (Page::Video, "Editor de vídeo"),
            (Page::Media(MTool::VConvert), "Converter formato"),
            (Page::Media(MTool::VCompress), "Comprimir"),
            (Page::Media(MTool::VTrim), "Cortar trecho"),
            (Page::Media(MTool::Silence), "Cortar silêncios"),
            (Page::Highlights, "Melhores momentos"),
            (Page::Reframe, "Vertical automático"),
            (Page::Media(MTool::Merge), "Juntar vídeos"),
            (Page::Media(MTool::Speed), "Mudar velocidade"),
            (Page::Media(MTool::VTransform), "Girar / recortar"),
            (Page::VideoAdjust, "Cor e desfoque"),
            (Page::Media(MTool::Gif), "Vídeo → GIF"),
            (Page::Media(MTool::Subtitles), "Queimar legenda"),
            (Page::Captions, "Legendas"),
            (Page::Translate, "Traduzir e dublar"),
            (Page::Media(MTool::Music), "Música de fundo"),
            (Page::Media(MTool::AudioFrames), "Remover áudio / frames"),
            (Page::Screen, "Gravar a tela"),
        ],
    ),
    (
        "ÁUDIO",
        &[
            (Page::Recorder, "Gravador de áudio"),
            (Page::Transcribe, "Transcrever / legendar"),
            (Page::Dictation, "Ditado ao vivo"),
            (Page::Tts, "Texto para voz"),
            (Page::Separate, "Separar voz e instrumental"),
            (Page::Media(MTool::AConvert), "Converter formato"),
            (Page::Media(MTool::ATrim), "Cortar áudio"),
            (Page::Media(MTool::AMerge), "Juntar áudios"),
            (Page::Media(MTool::Normalize), "Normalizar volume"),
            (Page::Media(MTool::Denoise), "Remover ruído"),
            (Page::Media(MTool::Voice), "Melhorar voz"),
            (Page::Media(MTool::ACompress), "Comprimir"),
        ],
    ),
    (
        "PDF",
        &[
            (Page::Pdf(PdfTool::Merge), "Juntar PDFs"),
            (Page::Pdf(PdfTool::Split), "Dividir PDF"),
            (Page::Pdf(PdfTool::Organize), "Organizar páginas"),
            (Page::Pdf(PdfTool::Compress), "Comprimir PDF"),
            (Page::Pdf(PdfTool::ToImages), "PDF → imagens"),
            (Page::Pdf(PdfTool::Ocr), "PDF pesquisável (OCR)"),
            (Page::Pdf(PdfTool::Tables), "Tabelas para Excel"),
            (Page::Pdf(PdfTool::Protect), "Proteger com senha"),
            (Page::Pdf(PdfTool::Unlock), "Tirar senha"),
        ],
    ),
    ("DOWNLOAD", &[(Page::Download, "Vídeos e músicas")]),
    (
        "FERRAMENTAS",
        &[
            (Page::Presets, "Predefinições"),
            (Page::Info, "Informações do arquivo"),
            (Page::Watch, "Pasta vigiada"),
            (Page::Rename, "Renomear em lote"),
            (Page::Watermark, "Marca d'água"),
            (Page::Qr, "QR Code"),
            (Page::Optimize, "Otimizar o PC"),
        ],
    ),
];

enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(integration::Release),
    Failed(String),
}

struct About {
    ffmpeg: Option<PathBuf>,
    ytdlp: Option<String>,
}

struct ConverApp {
    cfg: Config,
    pal: Palette,
    page: Page,
    logo: TextureHandle,
    thumbs: Thumbs,
    durs: Durations,
    images: HashMap<ImgTool, ImagePage>,
    medias: HashMap<MTool, MediaPage>,
    download: DownloadPage,
    pdfs: HashMap<PdfTool, PdfPage>,
    watch: WatchPage,
    rename: RenamePage,
    qr: QrPage,
    optimize: optimize_page::OptimizePage,
    history: HistoryPage,
    recorder: RecorderPage,
    ocr: OcrPage,
    info: InfoPage,
    transcribe: TranscribePage,
    separate: SeparatePage,
    screen: ScreenPage,
    presets: PresetsPage,
    flows: flows_page::FlowsPage,
    photo: photo_page::PhotoPage,
    video: video_page::VideoPage,
    /// A pessoa já confirmou que quer fechar mesmo com trabalho rodando ou sem salvar.
    closing_ok: bool,
    captions: captions_page::CaptionsPage,
    eraser: extras5::EraserPage,
    watermark: extras6::WatermarkPage,
    faces: extras6::FacesPage,
    video_adjust: extras6::VideoAdjustPage,
    translate: extras6::TranslatePage,
    scan: extras6::ScanPage,
    bgremove: bgpage::BgPage,
    imageedit: editpage::EditPage,
    tts: extras5::TtsPage,
    imagegen: extras5::ImageGenPage,
    dictation: extras5::DictationPage,
    icons: extras7::IconsPage,
    reframe: extras7::ReframePage,
    highlights: extras7::HighlightsPage,
    restore: extras7::RestorePage,
    colorize: extras7::ColorizePage,
    ai: ai_api::Settings,
    ai_key: String,
    ai_test: Arc<Mutex<Option<Result<String, String>>>>,
    /// Modelos que a conta da IA aceita (do "Testar conexão").
    ai_models: Arc<Mutex<Vec<String>>>,
    about: Arc<Mutex<Option<About>>>,
    inbox: Arc<Mutex<Vec<PathBuf>>>,
    update: Arc<Mutex<UpdateState>>,
    update_dismissed: bool,
    update_job: Job,
    nav_query: String,
    update_ready: Arc<Mutex<Option<updater::Prepared>>>,
    menu_on: bool,
    ytdlp_job: Job,
    captura: Option<captura::Captura>,
    /// Boas-vindas (só na primeira vez).
    welcome: Option<welcome::Welcome>,
    /// Downloads de modelos de IA em segundo plano (boas-vindas e Configurações).
    downloads: models::Downloads,
    /// Ctrl+V seguro no quadro anterior (colar só uma vez por toque).
    #[cfg(windows)]
    paste_held: bool,
    /// Pacote esperando a confirmação para ser apagado.
    confirm_remove: Option<models::Pack>,
    /// Ferramenta que o menu já rolou para mostrar.
    nav_shown: Option<Page>,
    /// Interface 2.0 (protótipo, `CONVER_INTERFACE=2`).
    v2: Option<ui2::State>,
}

impl ConverApp {
    fn new(cc: &eframe::CreationContext, inbox: Arc<Mutex<Vec<PathBuf>>>) -> Self {
        let ctx = &cc.egui_ctx;
        let cfg = Config::load();
        i18n::set(&cfg.lang);
        theme::install_fonts(ctx);
        notify::configure(cfg.notify, cfg.sound);
        let v2 = ui2::decide(cfg.interface).then(|| ui2::State { recent: cfg.recent.iter().filter_map(|id| ui2::page_by_id(id)).collect(), ..Default::default() });
        let pal = if v2.is_some() { ui2::theme_palette(&cfg.theme) } else { Palette::new(cfg.dark) };
        theme::apply(ctx, &pal);

        let logo_img = image::load_from_memory(LOGO_PNG).expect("logo").to_rgba8();
        let logo = ctx.load_texture(
            "logo",
            ColorImage::from_rgba_unmultiplied([logo_img.width() as usize, logo_img.height() as usize], logo_img.as_raw()),
            TextureOptions::LINEAR,
        );

        // informações para a tela de configurações, lidas em segundo plano
        let about: Arc<Mutex<Option<About>>> = Arc::default();
        {
            let (about, ctx) = (about.clone(), ctx.clone());
            std::thread::spawn(move || {
                let info = About { ffmpeg: tools::find_tool("ffmpeg"), ytdlp: download::version() };
                *about.lock().unwrap() = Some(info);
                ctx.request_repaint();
            });
        }

        let mut app = Self {
            download: DownloadPage::new(cfg.download_dir()),
            cfg,
            pal,
            page: if v2.is_some() { Page::Home } else { Page::Img(ImgTool::Resize) },
            logo,
            thumbs: Thumbs::new(ctx),
            durs: Durations::new(ctx),
            images: IMG_TOOLS.iter().map(|t| (*t, ImagePage::new(*t))).collect(),
            medias: MEDIA_TOOLS.iter().map(|t| (*t, MediaPage::new(*t))).collect(),
            pdfs: PdfTool::ALL.iter().map(|t| (*t, PdfPage::new(*t))).collect(),
            watch: WatchPage::new(),
            rename: RenamePage::new(),
            qr: QrPage::new(),
            optimize: optimize_page::OptimizePage::new(pal),
            history: HistoryPage::new(),
            recorder: RecorderPage::new(),
            ocr: OcrPage::new(),
            info: InfoPage::new(),
            transcribe: TranscribePage::new(),
            separate: SeparatePage::new(),
            screen: ScreenPage::new(),
            presets: PresetsPage::new(),
            flows: flows_page::FlowsPage::new(),
            photo: photo_page::PhotoPage::default(),
            video: video_page::VideoPage::default(),
            closing_ok: false,
            captions: captions_page::CaptionsPage::new(),
            eraser: extras5::EraserPage::new(),
            watermark: extras6::WatermarkPage::new(),
            faces: extras6::FacesPage::new(),
            video_adjust: extras6::VideoAdjustPage::new(),
            translate: extras6::TranslatePage::new(),
            scan: extras6::ScanPage::new(),
            bgremove: bgpage::BgPage::new(),
            imageedit: editpage::EditPage::new(),
            tts: extras5::TtsPage::new(),
            imagegen: extras5::ImageGenPage::new(),
            dictation: extras5::DictationPage::new(),
            icons: extras7::IconsPage::new(),
            reframe: extras7::ReframePage::new(),
            highlights: extras7::HighlightsPage::new(),
            restore: extras7::RestorePage::new(),
            colorize: extras7::ColorizePage::new(),
            ai: ai_api::Settings::load(),
            ai_key: String::new(),
            ai_test: Arc::default(),
            ai_models: Arc::default(),
            about,
            inbox,
            update: Arc::new(Mutex::new(UpdateState::Idle)),
            update_dismissed: false,
            update_job: Job::default(),
            nav_query: String::new(),
            update_ready: Arc::default(),
            menu_on: integration::menu_registered(),
            ytdlp_job: Job::default(),
            captura: captura::from_env(),
            welcome: None,
            downloads: models::Downloads::default(),
            #[cfg(windows)]
            paste_held: false,
            confirm_remove: None,
            nav_shown: None,
            v2,
        };
        if !app.cfg.welcome_done && app.captura.is_none() {
            app.welcome = Some(welcome::Welcome::new());
        }
        if app.captura.is_none() {
            // fluxos com pasta vigiada rodam sozinhos enquanto o Conver está aberto
            triggers::start_watcher();
        }
        if app.captura.is_some() {
            app.add_paths(captura::arquivos());
            app.nav_query = std::env::var("CONVER_BUSCA").unwrap_or_default();
        } else if app.cfg.check_updates {
            app.check_updates(ctx);
        }
        std::thread::spawn(updater::cleanup_old);
        // a lista de microfones demora no ffmpeg: começa a montar já, para o gravador abrir na hora
        let _ = recorder::cached_devices(ctx);
        // arquivos arrastados para o ícone do Conver.exe / "Abrir com"
        app.add_paths(std::env::args_os().skip(1).map(PathBuf::from).collect());
        app
    }

    fn check_updates(&self, ctx: &egui::Context) {
        let (state, ctx) = (self.update.clone(), ctx.clone());
        *state.lock().unwrap() = UpdateState::Checking;
        std::thread::spawn(move || {
            let r = match integration::check_update() {
                Ok(Some(rel)) => UpdateState::Available(rel),
                Ok(None) => UpdateState::UpToDate,
                Err(e) => UpdateState::Failed(e),
            };
            *state.lock().unwrap() = r;
            ctx.request_repaint();
        });
    }

    /// Modo de captura (só na depuração, veja `captura.rs`): aplica cada cena, espera, captura a janela e fecha no fim.
    fn captura_frame(&mut self, ctx: &egui::Context) {
        let Some(mut cap) = self.captura.take() else { return };
        let shot = ctx.input(|i| {
            i.raw.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = shot {
            captura::salvar(&cap.dir, &cap.cenas[cap.atual], cap.atual, &img);
            cap.atual += 1;
            cap.quadros = 0;
            cap.pedida = false;
            if cap.atual >= cap.cenas.len() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
        }
        if cap.quadros == 0 {
            let cena = &cap.cenas[cap.atual];
            self.cfg.dark = cena.dark; // sem salvar
            // CONVER_FIXADAS=img_resize,v_compress: ferramentas na barra lateral
            if let Ok(f) = std::env::var("CONVER_FIXADAS") {
                self.cfg.favorites = f.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            }
            // CONVER_TEMA=<id>: captura com um dos temas da 2.0
            self.pal = match (self.v2.is_some(), std::env::var("CONVER_TEMA")) {
                (true, Ok(t)) => ui2::theme_palette(&t),
                (true, _) => ui2::palette(cena.dark),
                _ => Palette::new(cena.dark),
            };
            theme::apply(ctx, &self.pal);
            i18n::set(&cena.lang);
            theme::install_fonts(ctx);
            self.welcome = match cena.page.as_str() {
                "boas_vindas" => Some(welcome::Welcome::demo(0)),
                "boas_vindas_modelos" => Some(welcome::Welcome::demo(1)),
                _ => None,
            };
            self.page = match cena.page.as_str() {
                "settings" => Page::Settings,
                "history" => Page::History,
                "home" | "home_busca" | "home_fila" | "home_mais" | "arquivos" => Page::Home,
                id => NAV.iter().flat_map(|(_, items)| items.iter()).map(|(p, _)| *p).find(|p| page_id(*p) == id).unwrap_or(self.page),
            };
            if let Some(v) = self.v2.as_mut() {
                v.palette = (cena.page == "home_busca").then(|| ("cor".to_string(), 0));
                v.queue_open = cena.page == "home_fila";
                v.more_open = cena.page == "home_mais";
                if cena.page == "arquivos" {
                    picker::ask(picker::Want::Files, "Escolher arquivos");
                }
            }
            if self.page == Page::Recorder && std::env::var_os("CONVER_DEMO_AUDIO").is_some() {
                self.recorder.demo(ctx);
            }
            if self.page == Page::Screen {
                self.screen.demo();
            }
            if self.page == Page::Flows {
                self.flows.demo();
            }
            if self.page == Page::Optimize {
                self.optimize.capture();
            }
            if self.page == Page::Photo {
                self.photo.capture(captura::arquivos());
            }
            if self.page == Page::Video {
                self.video.capture(captura::arquivos());
            }
            if std::env::var_os("CONVER_DEMO_DOWNLOAD").is_some() {
                self.downloads.demo();
            }
            // os arquivos de exemplo entram na tela da cena (se ela aceitar)
            let files = captura::arquivos();
            if self.queue_of(self.page).is_some_and(|q| files.iter().any(|f| q.accepts(f) && !q.files.contains(f))) {
                let page = self.page;
                if let Some(q) = self.queue_of(page) {
                    let _ = q.add(files.into_iter().filter(|f| f.is_file()));
                }
            }
        }
        cap.quadros += 1;
        if cap.quadros >= captura::espera() && !cap.pedida {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            cap.pedida = true;
        }
        ctx.request_repaint();
        self.captura = Some(cap);
    }

    /// Configurações da IA usada pelos nodes de IA dos fluxos.
    fn ai_card(&mut self, ui: &mut Ui) {
        let p = self.pal;
        card(ui, &p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Inteligência artificial (fluxos de automação)")).family(bold()).size(15.0).color(p.text));
            ui.add_space(4.0);
            widgets::hint(ui, &p, "Usada pelos nodes \"IA: instrução\" e \"IA: avaliar\". Os arquivos que passam por esses nodes são enviados ao serviço escolhido; o resto do Conver continua sem internet.");
            let mut s = self.ai.clone();
            row(ui, &p, "Serviço:", |ui| {
                widgets::segmented(ui, &p, &mut s.provider, &[(ai_api::Provider::Anthropic, "Anthropic (Claude)"), (ai_api::Provider::OpenAi, "Compatível com OpenAI")]);
            });
            row(ui, &p, "Modelo:", |ui| {
                let hint = match s.provider {
                    ai_api::Provider::Anthropic => s.provider.default_model().to_string(),
                    ai_api::Provider::OpenAi => crate::i18n::tr("ex.: gpt-4o-mini, llama3.1 (Ollama)"),
                };
                ui.add(egui::TextEdit::singleline(&mut s.model).margin(widgets::field_margin()).hint_text(hint).desired_width(320.0));
            });
            if s.provider == ai_api::Provider::OpenAi {
                // serviços conhecidos: preenchem o endereço (e um modelo, se houver um bom para começar)
                row(ui, &p, "Atalhos:", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (name, url, model) in ai_api::PRESETS {
                            let on = s.base_url.trim().trim_end_matches('/') == *url;
                            if ui.add(egui::Button::new(RichText::new(*name).size(12.5)).selected(on).small()).clicked() {
                                s.base_url = url.to_string();
                                if !model.is_empty() {
                                    s.model = model.to_string();
                                }
                                self.ai_models.lock().unwrap().clear();
                            }
                        }
                    });
                });
            }
            row(ui, &p, "Endereço da API:", |ui| {
                ui.add(egui::TextEdit::singleline(&mut s.base_url).margin(widgets::field_margin()).hint_text(s.provider.default_url()).desired_width(320.0));
            });
            if let Some(problem) = ai_api::url_problem(&s.base_url) {
                ui.label(RichText::new(crate::i18n::tr(problem)).size(12.5).color(p.accent));
            }
            row(ui, &p, "Chave da API:", |ui| {
                let saved = if cfg!(windows) { "salva (protegida pelo Windows)" } else { "salva (protegida)" };
                let hint = crate::i18n::tr(if s.has_key() { saved } else { "cole a chave aqui" });
                ui.add(egui::TextEdit::singleline(&mut self.ai_key).password(true).margin(widgets::field_margin()).hint_text(hint).desired_width(320.0));
                if widgets::secondary(ui, &p, "Salvar chave", !self.ai_key.trim().is_empty()) {
                    match s.set_key(&self.ai_key) {
                        Ok(()) => self.ai_key.clear(),
                        Err(e) => *self.ai_test.lock().unwrap() = Some(Err(e)),
                    }
                }
                if s.has_key() && widgets::secondary(ui, &p, "Remover", true) {
                    s.key_protected.clear();
                }
            });
            if s != self.ai {
                if let Err(e) = s.save() {
                    *self.ai_test.lock().unwrap() = Some(Err(e));
                }
                self.ai = s;
            }
            ui.horizontal(|ui| {
                let testing = self.ai_test.lock().unwrap().as_ref().is_some_and(|r| r.as_ref().is_ok_and(|t| t.is_empty()));
                if widgets::secondary(ui, &p, "Testar conexão", !testing) {
                    let (slot, cfg, ctx, models) = (self.ai_test.clone(), self.ai.config(), ui.ctx().clone(), self.ai_models.clone());
                    *slot.lock().unwrap() = Some(Ok(String::new()));
                    std::thread::spawn(move || {
                        // a lista de modelos ajuda a escolher (e mostra se a chave e o endereço estão certos)
                        if let Ok(c) = &cfg {
                            *models.lock().unwrap() = ai_api::list_models(c).unwrap_or_default();
                        }
// i18n: fora
                        let r = cfg.and_then(|c| ai_api::ask(&c, "Responda só com a palavra: ok", &[ai_api::Part::Text("teste".into())], 20));
// i18n: dentro

                        *slot.lock().unwrap() = Some(r.map(|a| if a.is_empty() { "ok".into() } else { a }));
                        ctx.request_repaint();
                    });
                }
                match &*self.ai_test.lock().unwrap() {
                    Some(Ok(t)) if t.is_empty() => {
                        ui.label(RichText::new(crate::i18n::tr("Testando…")).color(p.muted));
                    }
                    Some(Ok(_)) => {
                        ui.label(RichText::new(crate::i18n::tr("✔ A IA respondeu.")).color(p.ok));
                    }
                    Some(Err(e)) => {
                        ui.label(RichText::new(crate::i18n::tr(format!("✖ {e}"))).color(p.accent));
                    }
                    None => {}
                }
            });
            let models = self.ai_models.lock().unwrap().clone();
            if !models.is_empty() {
                ui.add_space(4.0);
                ui.label(RichText::new(crate::i18n::tr(format!("Modelos desta conta ({}): clique para usar", models.len()))).size(12.5).color(p.muted));
                egui::ScrollArea::vertical().id_salt("ia_modelos").max_height(90.0).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for m in &models {
                            if ui.add(egui::Button::new(RichText::new(m).size(12.0)).selected(self.ai.model == *m).small()).clicked() {
                                let mut s = self.ai.clone();
                                s.model = m.clone();
                                let _ = s.save();
                                self.ai = s;
                            }
                        }
                    });
                });
            }
            if !cfg!(target_os = "android") {
                widgets::hint(ui, &p, "Para uma IA no próprio PC, use \"Compatível com OpenAI\" com o endereço do Ollama (http://localhost:11434/v1) ou do LM Studio: não precisa de chave.");
            }
        });
    }

    /// Modelos de IA: o que está no computador, baixar agora e apagar.
    fn models_card(&mut self, ui: &mut Ui) {
        let p = self.pal;
        card(ui, &p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Modelos de IA")).family(bold()).size(15.0).color(p.text));
            ui.add_space(2.0);
            widgets::hint(ui, &p, "Cada ferramenta baixa o modelo que falta na primeira vez que você usa. Aqui dá para baixar antes ou apagar para liberar espaço.");
            ui.add_space(4.0);
            for (i, pack) in models::Pack::ALL.into_iter().enumerate() {
                if i > 0 {
                    ui.separator();
                }
                let installed = pack.installed();
                // numa tela estreita, estado e botões vão numa linha embaixo da descrição (ao lado, passavam por cima dela)
                let narrow = ui.available_width() < 520.0;
                let title = |ui: &mut Ui, w: f32| {
                    widgets::vt(ui, |ui| {
                        ui.set_max_width(w.max(120.0));
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tr(pack.title())).family(bold()).color(p.text)).wrap());
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tr(pack.used_by())).size(12.5).color(p.muted)).wrap());
                    });
                };
                if narrow {
                    title(ui, ui.available_width());
                }
                ui.horizontal(|ui| {
                    if !narrow {
                        title(ui, ui.available_width() - 260.0);
                    }
                    ui.with_layout(widgets::back(Align::Center), |ui| {
                        if self.confirm_remove == Some(pack) {
                            if widgets::secondary(ui, &p, "Cancelar", true) {
                                self.confirm_remove = None;
                            }
                            if widgets::secondary(ui, &p, "Apagar", true) {
                                self.confirm_remove = None;
                                if let Err(e) = pack.remove() {
                                    self.downloads.job.state().log.push((job::LogKind::Err, crate::i18n::tr(format!("✖ {e}"))));
                                }
                            }
                            ui.label(RichText::new(crate::i18n::tr(format!("Apagar {}?", models_size(pack.disk())))).color(p.text));
                        } else if installed {
                            if pack.removable() && widgets::secondary(ui, &p, "Apagar", !self.downloads.queued(pack)) {
                                self.confirm_remove = Some(pack);
                            }
                            let size = if pack.removable() { pack.disk() } else { pack.size() };
                            ui.label(RichText::new(crate::i18n::tr(format!("✔ Baixado • {}", models_size(size)))).color(p.ok));
                        } else if self.downloads.current() == Some(pack) {
                            ui.add(ProgressBar::new(self.downloads.progress()).desired_width(120.0).desired_height(6.0).fill(p.accent));
                            ui.label(RichText::new(crate::i18n::tr(format!("Baixando… {:.0}%", self.downloads.progress() * 100.0))).color(p.text));
                        } else if self.downloads.queued(pack) {
                            ui.label(RichText::new(crate::i18n::tr("Na fila")).color(p.muted));
                        } else {
                            if widgets::secondary(ui, &p, "Baixar", true) {
                                self.downloads.add(ui.ctx(), &[pack]);
                            }
                            ui.label(RichText::new(models_size(pack.size())).color(p.muted));
                        }
                    });
                });
            }
            ui.add_space(4.0);
            let used: u64 = models::Pack::ALL.iter().map(|k| k.disk()).sum();
            ui.horizontal(|ui| {
                ui.label(RichText::new(crate::i18n::tr(format!("Espaço usado: {}", models_size(used)))).color(p.muted));
                // no Android a pasta é interna do app: nenhum outro app a abre
                if !cfg!(target_os = "android") && widgets::secondary(ui, &p, "Abrir pasta", true) {
                    let dir = tools::app_dir().join("modelos");
                    let _ = std::fs::create_dir_all(&dir);
                    tools::open_folder(&dir);
                }
                if self.downloads.busy() && widgets::secondary(ui, &p, "Cancelar downloads", true) {
                    self.downloads.job.cancel();
                }
            });
            let st = self.downloads.job.state();
            for (kind, line) in st.log.iter().rev().take(3) {
                let color = match kind {
                    job::LogKind::Err => p.accent,
                    job::LogKind::Ok => p.ok,
                    job::LogKind::Info => p.muted,
                };
                ui.label(RichText::new(crate::i18n::tr(line)).size(12.5).color(color));
            }
            drop(st);
            widgets::hint(ui, &p, models::BUNDLED);
        });
    }

    /// Tema da interface clássica (claro ou escuro).
    fn set_theme(&mut self, ctx: &egui::Context, follow: bool, dark: bool) {
        self.cfg.follow_system = follow;
        self.cfg.dark = dark;
        self.cfg.save();
        self.pal = if self.v2.is_some() { ui2::theme_palette(&self.cfg.theme) } else { Palette::new(dark) };
        theme::apply(ctx, &self.pal);
    }

    /// Tema da interface 2.0 (id de `ui2::THEMES`).
    fn set_theme2(&mut self, ctx: &egui::Context, id: &str) {
        self.cfg.theme = id.into();
        self.cfg.save();
        self.pal = ui2::theme_palette(id);
        theme::apply(ctx, &self.pal);
    }

    /// Troca entre a interface 2.0 e a clássica, na hora.
    fn set_interface(&mut self, ctx: &egui::Context, new: bool) {
        self.cfg.interface = if new { 2 } else { 1 };
        ui2::set_enabled(new);
        self.v2 = new.then(|| ui2::State { recent: self.cfg.recent.iter().filter_map(|id| ui2::page_by_id(id)).collect(), ..Default::default() });
        let (follow, dark) = (self.cfg.follow_system, self.cfg.dark);
        self.set_theme(ctx, follow, dark);
    }

    /// Ctrl+V fora de um campo de texto: cola arquivos copiados ou um print na tela atual, como se fossem soltos nela.
    fn handle_paste(&mut self, ctx: &egui::Context) {
        #[cfg(windows)]
        let pressed = {
            let held = ctx.input(|i| i.focused && i.modifiers.command) && paste::v_key_down();
            let pressed = held && !self.paste_held;
            self.paste_held = held;
            pressed
        };
        // Linux: o egui-winit engole o Ctrl+V apertado (vira texto colado, ou nada), mas o soltar da tecla V chega
        #[cfg(not(windows))]
        let pressed = ctx.input(|i| {
            i.focused && i.events.iter().any(|e| matches!(e, egui::Event::Key { key: egui::Key::V, pressed: false, modifiers, .. } if modifiers.command))
        });
        // no editor, Ctrl+0, Ctrl+= e Ctrl+- são o zoom da imagem, não o da interface
        ctx.options_mut(|o| o.zoom_with_keyboard = !matches!(self.page, Page::Photo | Page::Video));
        if pressed && !ctx.wants_keyboard_input() {
            // camadas copiadas no editor (se nada mais foi copiado depois)
            if self.page == Page::Video && self.video.paste_copied() {
                return;
            }
            if self.page == Page::Photo && self.photo.paste_layers() {
                return;
            }
            if let Ok(files) = paste::from_clipboard() {
                self.add_paths(files);
            }
        }
    }

    fn handle_drop(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() && self.cfg.drop_sound {
            sfx::play_drop();
        }
        self.add_paths(dropped);
    }

    fn queue_of(&mut self, page: Page) -> Option<&mut FileQueue> {
        match page {
            Page::Img(t) => self.images.get_mut(&t).map(|p| &mut p.queue),
            Page::Media(t) => self.medias.get_mut(&t).map(|p| &mut p.queue),
            Page::Pdf(t) => self.pdfs.get_mut(&t).map(|p| &mut p.queue),
            Page::Rename => Some(&mut self.rename.queue),
            Page::Ocr => Some(&mut self.ocr.queue),
            Page::Info => Some(&mut self.info.queue),
            Page::Transcribe => Some(&mut self.transcribe.queue),
            Page::Separate => Some(&mut self.separate.queue),
            Page::Presets => Some(&mut self.presets.queue),
            Page::Captions => Some(&mut self.captions.queue),
            Page::Eraser => Some(&mut self.eraser.queue),
            Page::Watermark => Some(&mut self.watermark.queue),
            Page::Faces => Some(&mut self.faces.queue),
            Page::VideoAdjust => Some(&mut self.video_adjust.queue),
            Page::Translate => Some(&mut self.translate.queue),
            Page::Scan => Some(&mut self.scan.queue),
            Page::BgRemove => Some(&mut self.bgremove.queue),
            Page::ImageEdit => Some(&mut self.imageedit.queue),
            Page::Icons => Some(&mut self.icons.queue),
            Page::Reframe => Some(&mut self.reframe.queue),
            Page::Highlights => Some(&mut self.highlights.queue),
            Page::Restore => Some(&mut self.restore.queue),
            Page::Colorize => Some(&mut self.colorize.queue),
            _ => None,
        }
    }

    /// Arquivos soltos na janela (ou abertos com o Conver) vão para a tela atual;
    /// se ela não aceitar, para a ferramenta certa.
    fn add_paths(&mut self, dropped: Vec<PathBuf>) {
        if dropped.is_empty() {
            return;
        }
        // pastas: entram os arquivos de dentro
        let mut paths = Vec::new();
        for p in dropped {
            if p.is_dir() {
                if let Ok(rd) = std::fs::read_dir(&p) {
                    let mut inner: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
                    inner.sort();
                    paths.extend(inner);
                }
            } else {
                paths.push(p);
            }
        }
        let page = self.page;
        // interface 2.0: na tela inicial os arquivos esperam a escolha da ferramenta
        if page == Page::Home {
            if let Some(v) = self.v2.as_mut() {
                for f in paths {
                    if !v.files.contains(&f) {
                        v.files.push(f);
                    }
                }
                return;
            }
        }
        // um arquivo de cortes solto em "Cortar" é lido, junto ou não com o vídeo
        if let Page::Media(t @ (MTool::VTrim | MTool::ATrim)) = page {
            let (json, rest): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| tools::ext_lower(p) == "json");
            paths = rest;
            if let (Some(f), Some(p)) = (json.last(), self.medias.get_mut(&t)) {
                p.load_cuts(f);
            }
            if paths.is_empty() {
                return;
            }
        }
        if page == Page::Flows {
            self.flows.add_files(paths);
            return;
        }
        if page == Page::Photo && paths.iter().any(|p| photo_page::PhotoPage::accepts(p)) {
            self.photo.open(paths);
            return;
        }
        if page == Page::Video && paths.iter().any(|p| video_page::VideoPage::accepts(p) || video_page::VideoPage::is_subtitle(p)) {
            self.video.open(paths);
            return;
        }
        // um texto ou legenda solto em "Texto para voz" vira o texto a narrar
        if page == Page::Tts {
            if let Some(f) = paths.iter().find(|p| extras5::TtsPage::accepts(p)) {
                self.tts.load_file(f);
                return;
            }
        }
        let current_accepts = self.queue_of(page).is_some_and(|q| paths.iter().any(|p| q.accepts(p)));
        if !current_accepts {
            let has = |exts: &[&str]| paths.iter().any(|p| exts.contains(&tools::ext_lower(p).as_str()));
            self.page = if has(imaging::IMAGE_EXTS) {
                Page::Img(ImgTool::Convert)
            } else if has(video::VIDEO_EXTS) {
                Page::Media(MTool::VConvert)
            } else if has(media::AUDIO_EXTS) {
                Page::Media(MTool::AConvert)
            } else if has(&["pdf"]) {
                Page::Pdf(PdfTool::Merge)
            } else {
                return;
            };
        }
        let page = self.page;
        if let Some(queue) = self.queue_of(page) {
            let first_new = queue.files.len();
            if queue.add(paths) > 0 {
                queue.selected = first_new;
            }
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let p = self.pal;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add(egui::Image::new((self.logo.id(), vec2(38.0, 38.0))));
            crate::widgets::vt(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(RichText::new(crate::i18n::tr("Conver")).family(bold()).size(24.0).color(p.accent));
                ui.label(RichText::new(crate::i18n::tr("conversor universal")).size(12.0).color(p.muted));
            });
        });
        ui.add_space(8.0);
        // busca: nome, seção e sinônimos ("cortar", "tirar fundo", "youtube"…); Ctrl+F foca, Enter abre a primeira
        let search_id = egui::Id::new("nav_search");
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F)) {
            ui.memory_mut(|m| m.request_focus(search_id));
        }
        let resp = ui.add(
            egui::TextEdit::singleline(&mut self.nav_query).margin(crate::widgets::field_margin())
                .id(search_id)
                .hint_text(crate::i18n::tr("🔍  Buscar ferramenta…"))
                .desired_width(f32::INFINITY),
        )
        .on_hover_text("Ctrl+F");
        if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.nav_query.clear();
        }
        let query = search::normalize(self.nav_query.trim());
        let searching = !query.trim().is_empty();
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        // rodapé fixo (Histórico e Configurações) e, durante downloads de modelos, a linha com o andamento
        let bottom = 86.0 + if self.downloads.busy() { 34.0 } else { 0.0 };
        egui::ScrollArea::vertical()
            .id_salt("nav")
            .max_height(ui.available_height() - bottom)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                let mut first: Option<Page> = None;
                for (section, items) in NAV {
                    let shown: Vec<&(Page, &str)> = items
                        .iter()
                        .filter(|(page, label)| {
                            !searching || {
                                let hay = search::haystack(label, &crate::i18n::tr(*label), section, &crate::i18n::tr(*section), search::keywords(page_id(*page)));
                                search::matches(&query, &hay)
                            }
                        })
                        .collect();
                    if shown.is_empty() {
                        continue;
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new(crate::i18n::tr(*section)).family(bold()).size(11.5).color(p.muted));
                    for (page, label) in shown {
                        first.get_or_insert(*page);
                        let label = match page {
                            Page::Watch if self.watch.running() => "Pasta vigiada  ●",
                            Page::Recorder if self.recorder.recording() => "Gravador de áudio  ●",
                            Page::Screen if self.screen.recording() => "Gravar a tela  ●",
                            Page::Dictation if self.dictation.listening() => "Ditado ao vivo  ●",
                            _ => label,
                        };
                        let selected = self.page == *page;
                        let r = nav_item_resp(ui, &p, label, selected);
                        // a ferramenta aberta fica à vista no menu (também quando ela é aberta por arquivo solto ou busca)
                        if selected && self.nav_shown != Some(self.page) {
                            r.scroll_to_me(None);
                            self.nav_shown = Some(self.page);
                        }
                        if r.clicked() {
                            self.page = *page;
                            self.nav_shown = Some(*page);
                        }
                    }
                }
                if searching {
                    match first {
                        None => {
                            ui.add_space(10.0);
                            ui.label(RichText::new(crate::i18n::tr("Nenhuma ferramenta encontrada.")).color(p.muted));
                        }
                        Some(page) if enter => {
                            self.page = page;
                            self.nav_query.clear();
                        }
                        _ => {}
                    }
                }
                ui.add_space(6.0);
            });
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space(4.0);
            if nav_item(ui, &p, "⚙  Configurações", self.page == Page::Settings) {
                self.page = Page::Settings;
            }
            if nav_item(ui, &p, "🕘  Histórico", self.page == Page::History) {
                self.page = Page::History;
            }
            if self.downloads.busy() {
                // download de modelos em segundo plano, acima de Histórico (de baixo para cima: barra, texto);
                // um clique leva às Configurações
                ui.add_space(4.0);
                ui.add(ProgressBar::new(self.downloads.progress()).desired_height(4.0).fill(p.accent));
                let text = crate::i18n::tr(format!("Baixando modelos de IA… {:.0}%", self.downloads.progress() * 100.0));
                let r = ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p.muted)).sense(Sense::click()).truncate());
                if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.page = Page::Settings;
                }
            }
            ui.separator();
        });
    }

    fn settings_ui(&mut self, ui: &mut Ui) {
        let p = self.pal;
        widgets::header(ui, &p, "Configurações", "Personalize o Conver.");
        // no celular ficam de fora o que não existe lá: interface clássica, avisos do sistema, MCP e menu do Windows
        let android = cfg!(target_os = "android");

        card(ui, &p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Idioma")).family(bold()).size(15.0).color(p.text));
            ui.add_space(4.0);
            let current = i18n::current();
            // o nome na própria escrita e, entre parênteses, no idioma da interface (já prontos para a tela: sem tr())
            let label = |l: &i18n::Lang| {
                let (native, here) = (i18n::native_name(l), crate::i18n::tr(l.pt_name));
                if l.code == "pt" || native == here {
                    native
                } else if widgets::rtl() {
                    format!("({here})  {native}")
                } else {
                    format!("{native}  ({here})")
                }
            };
            let mut chosen = current.code;
            egui::ComboBox::from_id_salt("lang").wrap_mode(egui::TextWrapMode::Truncate).selected_text(label(current)).width(300.0f32.min(ui.available_width() - 4.0)).show_ui(ui, |ui| {
                for l in i18n::LANGS.iter() {
                    ui.selectable_value(&mut chosen, l.code, label(l));
                }
            });
            if chosen != current.code {
                i18n::set(chosen);
                theme::install_fonts(ui.ctx());
                self.cfg.lang = chosen.to_string();
                self.cfg.save();
            }
            widgets::hint(ui, &p, "Os 20 idiomas mais falados do mundo. Nomes de arquivos e mensagens do FFmpeg e do yt-dlp não são traduzidos.");
        });
        ui.add_space(4.0);

        card(ui, &p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Aparência")).family(bold()).size(15.0).color(p.text));
            ui.add_space(6.0);
            if self.v2.is_some() {
                // 2.0: igual ao Windows, clara, escura e temas de cores próprias
                let mut chosen = None;
                // dois por linha no celular, do tamanho que couber
                let size = if widgets::compact() {
                    let w = ((ui.available_width() - 10.0) / 2.0).floor();
                    vec2(w, (w * 0.62).round())
                } else {
                    vec2(190.0, 130.0)
                };
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                    for (id, name) in ui2::THEMES {
                        let name = if id == "system" && !cfg!(windows) { "Igual ao sistema" } else { name };
                        if theme_card(ui, &p, ui2::theme_palette(id), name, size, self.cfg.theme == id) {
                            chosen = Some(id);
                        }
                    }
                });
                if let Some(id) = chosen.filter(|id| *id != self.cfg.theme) {
                    self.set_theme2(ui.ctx(), id);
                }
            } else {
                let mut dark = self.cfg.dark;
                ui.horizontal(|ui| {
                    for (value, name) in [(false, "Clara"), (true, "Escura")] {
                        if theme_card(ui, &p, Palette::new(value), name, vec2(190.0, 130.0), dark == value) {
                            dark = value;
                        }
                        ui.add_space(8.0);
                    }
                });
                if dark != self.cfg.dark {
                    self.set_theme(ui.ctx(), false, dark);
                }
            }
            // a clássica não foi feita para o toque
            if !android {
                ui.add_space(10.0);
                ui.label(RichText::new(crate::i18n::tr("Interface")).family(bold()).size(14.0).color(p.text));
                let mut new = self.v2.is_some();
                if crate::widgets::segmented(ui, &p, &mut new, &[(true, "Nova (Windows 11)"), (false, "Clássica")]) {
                    self.set_interface(ui.ctx(), new);
                }
                crate::widgets::hint(ui, &p, "A nova começa pelo arquivo: solte ou cole e veja só as ferramentas que servem. Ctrl+K busca qualquer ferramenta, e a Fila mostra todas as tarefas.");
            }
        });
        ui.add_space(4.0);

        self.models_card(ui);
        ui.add_space(4.0);

        let p = self.pal;
        if !android {
        card(ui, &p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Avisos")).family(bold()).size(15.0).color(p.text));
            ui.add_space(4.0);
            let (mut n, mut snd) = (self.cfg.notify, self.cfg.sound);
            crate::widgets::check(ui, &mut n, crate::i18n::tr("Notificação do Windows quando uma tarefa demorada terminar (com o Conver em segundo plano)"));
            crate::widgets::check(ui, &mut snd, crate::i18n::tr("Tocar um som ao terminar"));
            if crate::widgets::check(ui, &mut self.cfg.drop_sound, crate::i18n::tr("Tocar um som ao soltar arquivos na janela")).changed() {
                self.cfg.save();
                if self.cfg.drop_sound {
                    sfx::play_drop();
                }
            }
            if (n, snd) != (self.cfg.notify, self.cfg.sound) {
                self.cfg.notify = n;
                self.cfg.sound = snd;
                self.cfg.save();
                notify::configure(n, snd);
            }
            ui.horizontal(|ui| {
                if widgets::secondary(ui, &p, "Testar aviso", true) {
                    notify::toast("Conver", "Assim vai aparecer o aviso quando uma tarefa terminar.");
                    notify::finished("teste", true);
                }
                if cfg!(windows) {
                    widgets::hint(ui, &p, "a notificação aparece com o nome \"Windows PowerShell\"; é o jeito do Windows para apps sem instalador.");
                }
            });
        });
        ui.add_space(4.0);
        }

        card(ui, &p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Downloads")).family(bold()).size(15.0).color(p.text));
            ui.add_space(4.0);
            row(ui, &p, "Pasta padrão:", |ui| {
                let dir = self.cfg.download_dir().display().to_string();
                ui.add(egui::TextEdit::singleline(&mut dir.as_str()).margin(widgets::field_margin()).desired_width((ui.available_width() - 110.0).clamp(160.0, 460.0)));
                if widgets::secondary(ui, &p, "Alterar…", true) {
                    crate::picker::Dialog::new("downloads_pasta").title("Pasta padrão dos downloads").pick_folder();
                }
                if let Some(d) = crate::picker::got_one("downloads_pasta") {
                    self.cfg.download_dir = Some(d.clone());
                    self.cfg.save();
                    self.download.out.path = Some(d);
                }
            });
        });
        ui.add_space(4.0);

        card(ui, &p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Sobre")).family(bold()).size(15.0).color(p.text));
            ui.add_space(4.0);
            row(ui, &p, "Versão:", |ui| ui.label(crate::i18n::tr(format!("Conver {}", env!("CARGO_PKG_VERSION")))));
            let about = self.about.lock().unwrap();
            let (ff, yt) = match &*about {
                Some(a) => (
                    match &a.ffmpeg {
                        Some(_) if android => "incluído".into(),
                        Some(f) if f.starts_with(tools::exe_dir()) => "incluído (bin\\ffmpeg.exe)".into(),
                        Some(f) => f.display().to_string(),
                        None => "não encontrado".into(),
                    },
                    // no celular ele vem no primeiro download (com o Python que o roda)
                    a.ytdlp.clone().unwrap_or_else(|| if android { "baixado no primeiro download" } else { "não encontrado" }.into()),
                ),
                None => ("verificando…".into(), "verificando…".into()),
            };
            row(ui, &p, "ffmpeg:", |ui| ui.add(egui::Label::new(crate::i18n::tr(ff)).truncate()));
            row(ui, &p, "yt-dlp:", |ui| ui.label(crate::i18n::tr(yt)));
            drop(about);
            row(ui, &p, "Projeto:", |ui| {
                ui.hyperlink_to(crate::i18n::tr(integration::repo_url().replace("https://", "")), integration::repo_url());
            });
        });
        ui.add_space(4.0);

        self.ai_card(ui);
        ui.add_space(4.0);

        if !android {
        card(ui, &p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Automação (agentes de IA e linha de comando)")).family(bold()).size(15.0).color(p.text));
            ui.add_space(4.0);
            widgets::hint(ui, &p, "Agentes de IA (Claude, Cursor, VS Code…) podem usar todas as ferramentas do Conver pelo MCP. Cole a configuração abaixo no arquivo de MCP do seu agente.");
            let cli = tools::exe_dir().join(tools::exe("conver-cli"));
            row(ui, &p, "Programa:", |ui| ui.add(egui::Label::new(RichText::new(cli.display().to_string()).color(p.text)).truncate()));
            let snippet = serde_json::to_string_pretty(&serde_json::json!({ "mcpServers": { "conver": { "command": cli.display().to_string(), "args": ["mcp"] } } })).unwrap_or_default();
            ui.add(egui::TextEdit::multiline(&mut snippet.as_str()).code_editor().desired_rows(6).desired_width(f32::INFINITY));
            ui.horizontal(|ui| {
                if widgets::secondary(ui, &p, "Copiar configuração do MCP", true) {
                    let _ = arboard::Clipboard::new().and_then(|mut c| c.set_text(snippet.clone()));
                }
                if widgets::secondary(ui, &p, "Copiar exemplo de linha de comando", true) {
                    let ex = format!("\"{}\" image_convert foto.png --format webp", cli.display());
                    let _ = arboard::Clipboard::new().and_then(|mut c| c.set_text(ex));
                }
            });
            if !cli.is_file() {
                widgets::hint(ui, &p, "⚠ conver-cli.exe não está ao lado do Conver.exe (ele vem no instalador e na versão portátil).");
            }
            widgets::hint(ui, &p, "Na linha de comando: conver-cli help  •  conver-cli <ferramenta> arquivos… --opção valor");
        });
        ui.add_space(4.0);

        card(ui, &p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Integração com o Windows")).family(bold()).size(15.0).color(p.text));
            ui.add_space(4.0);
            let mut on = self.menu_on;
            crate::widgets::check(ui, &mut on, crate::i18n::tr("Mostrar \"Abrir com Conver\" no menu do botão direito (imagens, vídeos, áudios e PDFs)"));
            if on != self.menu_on {
                let r = if on { integration::register_menu() } else { integration::unregister_menu(); Ok(()) };
                match r {
                    Ok(()) => self.menu_on = on,
                    Err(e) => {
                        crate::picker::alert(format!("Não foi possível alterar o menu: {e}"));
                    }
                }
            }
            widgets::hint(ui, &p, "No Windows 11, a opção fica em \"Mostrar mais opções\". Se você mover a pasta do Conver, desmarque e marque de novo.");
        });
        ui.add_space(4.0);
        }

        card(ui, &p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Atualizações")).family(bold()).size(15.0).color(p.text));
            ui.add_space(4.0);
            let mut check = self.cfg.check_updates;
            crate::widgets::check(ui, &mut check, crate::i18n::tr("Verificar se há uma versão nova do Conver ao abrir (consulta o GitHub)"));
            if check != self.cfg.check_updates {
                self.cfg.check_updates = check;
                self.cfg.save();
            }
            // quebra linha no celular (a frase da versão não cabe ao lado do botão)
            ui.horizontal_wrapped(|ui| {
                let state = self.update.lock().unwrap();
                let checking = matches!(*state, UpdateState::Checking);
                let (text, color) = match &*state {
                    UpdateState::Idle => (String::new(), p.muted),
                    UpdateState::Checking => ("verificando…".into(), p.muted),
                    UpdateState::UpToDate => (format!("✔ você está na versão mais nova ({})", env!("CARGO_PKG_VERSION")), p.ok),
                    UpdateState::Available(r) => (format!("versão {} disponível", r.version), p.accent),
                    UpdateState::Failed(e) => (format!("✖ {e}"), p.accent),
                };
                let rel = match &*state {
                    UpdateState::Available(r) => Some(r.clone()),
                    _ => None,
                };
                drop(state);
                if widgets::secondary(ui, &p, "Verificar agora", !checking && !self.update_job.state().running) {
                    self.update_dismissed = false;
                    self.check_updates(ui.ctx());
                }
                ui.label(RichText::new(crate::i18n::tr(text)).color(color));
                if let Some(rel) = rel {
                    self.update_controls(ui, &rel);
                }
            });
            let how = if android {
                "\"Baixar\" abre a página da versão nova: baixe o APK e instale por cima deste. As configurações e os modelos baixados ficam."
            } else {
                match updater::mode() {
                updater::Mode::Instalado => "\"Atualizar agora\" baixa o instalador novo, confere a assinatura e instala sem perguntas: o Conver fecha e abre de novo sozinho, com as mesmas configurações.",
                updater::Mode::Portatil => "\"Atualizar agora\" baixa a versão portátil nova, confere a assinatura e troca os arquivos desta pasta (a pasta dados é mantida): o Conver fecha e abre de novo sozinho.",
                updater::Mode::Manual => "Esta cópia não foi instalada pelo instalador nem é a versão portátil: baixe a versão nova pelo site.",
                }
            };
            widgets::hint(ui, &p, how);
            ui.add_space(8.0);
            ui.label(RichText::new(crate::i18n::tr("yt-dlp (motor dos downloads)")).family(bold()).color(p.text));
            widgets::hint(ui, &p, "Os sites mudam com frequência. Se os downloads pararem de funcionar, atualize o yt-dlp (baixa a versão oficial do GitHub e confere a assinatura).");
            match widgets::action_bar(ui, &p, &self.ytdlp_job, "Atualizar yt-dlp", true) {
                widgets::Act::Start => {
                    let about = self.about.clone();
                    self.ytdlp_job.start(ui.ctx(), move |ctl| {
                        ctl.status("Baixando a versão mais nova do yt-dlp…");
                        match integration::update_ytdlp(&|f| ctl.progress(f)) {
                            Ok((before, after)) => {
                                ctl.progress(1.0);
                                let text = if before == after {
                                    format!("Você já tinha a versão mais nova ({after}).")
                                } else {
                                    format!("Atualizado: {before} → {after}.")
                                };
                                ctl.log(job::LogKind::Ok, format!("✔ {text}"));
                                ctl.status(text);
                                if let Some(a) = about.lock().unwrap().as_mut() {
                                    a.ytdlp = Some(after);
                                }
                            }
                            Err(e) => {
                                ctl.log(job::LogKind::Err, format!("✖ {e}"));
                                ctl.status("Erro ao atualizar.");
                            }
                        }
                    });
                }
                widgets::Act::Cancel => self.ytdlp_job.cancel(),
                widgets::Act::None => {}
            }
        });
    }
}

impl ConverApp {
    /// Baixa e confere a atualização em segundo plano; quando estiver pronta, `poll_update` instala.
    fn start_update(&mut self, ctx: &egui::Context, rel: integration::Release) {
        let ready = self.update_ready.clone();
        let mode = updater::mode();
        self.update_job.start(ctx, move |ctl| {
            ctl.status(format!("Baixando o Conver {}…", rel.version));
            match updater::prepare(&rel, mode, &|f| ctl.progress(f), &|| ctl.cancelled()) {
                Ok(prep) => {
                    ctl.status("Instalando… o Conver vai fechar e abrir de novo sozinho.");
                    *ready.lock().unwrap() = Some(prep);
                }
                Err(e) => {
                    ctl.log(job::LogKind::Err, format!("✖ {e}"));
                    ctl.status(e);
                }
            }
        });
    }

    /// Atualização pronta: inicia a instalação e fecha o app (ele é reaberto no fim).
    fn poll_update(&mut self, ctx: &egui::Context) {
        let Some(prep) = self.update_ready.lock().unwrap().take() else { return };
        // a instalação fecha o app: com trabalho rodando ou algo sem salvar, só com a confirmação da pessoa
        if let Some(why) = self.close_warning() {
            if !ask_yes_no(&format!("{why}

{}", crate::i18n::tr("A atualização está pronta e vai fechar o Conver."))) {
                return;
            }
        }
        self.closing_ok = true;
        match updater::apply(&prep) {
            Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => {
                crate::picker::alert(e);
            }
        }
    }

    /// O motivo para confirmar antes de fechar, se houver.
    fn close_warning(&self) -> Option<String> {
        let running = job::all().iter().filter(|(_, j)| j.state().running).count();
        let mut v = Vec::new();
        if running > 0 {
            v.push(crate::i18n::tr("Há trabalhos em andamento (exportação, conversão…) que serão interrompidos."));
        }
        if self.video.dirty() {
            v.push(crate::i18n::tr("O projeto do editor de vídeo tem mudanças que não foram salvas."));
        }
        if self.photo.dirty() {
            v.push(crate::i18n::tr("A imagem do editor de imagens tem mudanças que não foram salvas."));
        }
        (!v.is_empty()).then(|| format!("{}

{}", v.join("
"), crate::i18n::tr("Fechar mesmo assim?")))
    }

    /// "Atualizar agora" (ou "Baixar", quando esta cópia não se atualiza sozinha) e o andamento.
    fn update_controls(&mut self, ui: &mut Ui, rel: &integration::Release) {
        let p = self.pal;
        let (running, progress, status) = {
            let st = self.update_job.state();
            let err = st.log.iter().any(|(k, _)| *k == job::LogKind::Err);
            (st.running, st.progress, (!st.running && err).then(|| st.status.clone()).or(st.running.then(|| st.status.clone())))
        };
        if running {
            if widgets::secondary(ui, &p, "Cancelar", true) {
                self.update_job.cancel();
            }
            ui.add(egui::ProgressBar::new(progress).desired_width(160.0).show_percentage());
        } else if updater::mode() == updater::Mode::Manual {
            if widgets::primary(ui, &p, "Baixar", true) {
                tools::open_url(&rel.url);
            }
        } else if widgets::primary(ui, &p, "Atualizar agora", true) {
            self.start_update(ui.ctx(), rel.clone());
        }
        if let Some(text) = status {
            ui.label(RichText::new(crate::i18n::tr(text)).size(12.5).color(if running { p.muted } else { p.accent }));
        }
        if running {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    fn update_banner(&mut self, ui: &mut Ui) {
        let p = self.pal;
        if self.optimize.reverted_banner(ui, &p) {
            self.page = Page::Optimize;
        }
        self.poll_update(ui.ctx());
        let rel = match &*self.update.lock().unwrap() {
            UpdateState::Available(r) if !self.update_dismissed || self.update_job.state().running => r.clone(),
            _ => return,
        };
        Frame::default()
            .fill(p.accent_soft)
            .stroke(Stroke::new(1.0f32, p.accent))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(14, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(crate::i18n::tr(format!("Nova versão do Conver disponível: {}", rel.version))).family(bold()).color(p.text));
                    ui.hyperlink_to(crate::i18n::tr("O que mudou"), &rel.url);
                    ui.with_layout(crate::widgets::back(Align::Center), |ui| {
                        if !self.update_job.state().running && widgets::secondary(ui, &p, "Agora não", true) {
                            self.update_dismissed = true;
                        }
                        self.update_controls(ui, &rel);
                    });
                });
            });
        ui.add_space(8.0);
    }
}

/// Nome de cada tela para as palavras de busca (`search::keywords`).
fn page_id(page: Page) -> &'static str {
    match page {
        Page::Home => "home",
        Page::Img(t) => match t {
            ImgTool::Resize => "img_resize",
            ImgTool::Compress => "img_compress",
            ImgTool::Quality => "img_quality",
            ImgTool::Convert => "img_convert",
            ImgTool::Transform => "img_transform",
            ImgTool::Strip => "img_strip",
            ImgTool::Pdf => "img_pdf",
            ImgTool::Adjust => "img_adjust",
            ImgTool::RemoveBg => "img_removebg_lote",
            ImgTool::Upscale => "img_upscale",
        },
        Page::Media(t) => match t {
            MTool::VConvert => "v_convert",
            MTool::VCompress => "v_compress",
            MTool::VTrim => "v_trim",
            MTool::Merge => "v_merge",
            MTool::Speed => "v_speed",
            MTool::AudioFrames => "v_audioframes",
            MTool::Gif => "v_gif",
            MTool::VTransform => "v_transform",
            MTool::Subtitles => "v_subs",
            MTool::Music => "v_music",
            MTool::AConvert => "a_convert",
            MTool::ATrim => "a_trim",
            MTool::AMerge => "a_merge",
            MTool::Normalize => "a_normalize",
            MTool::ACompress => "a_compress",
            MTool::Denoise => "a_denoise",
            MTool::Voice => "a_voice",
            MTool::Silence => "v_silence",
        },
        Page::Pdf(t) => match t {
            PdfTool::Merge => "pdf_merge",
            PdfTool::Split => "pdf_split",
            PdfTool::Compress => "pdf_compress",
            PdfTool::ToImages => "pdf_images",
            PdfTool::Protect => "pdf_protect",
            PdfTool::Unlock => "pdf_unlock",
            PdfTool::Ocr => "pdf_ocr",
            PdfTool::Tables => "pdf_tables",
            PdfTool::Organize => "pdf_organize",
        },
        Page::Download => "download",
        Page::Watch => "watch",
        Page::Recorder => "recorder",
        Page::Ocr => "ocr",
        Page::Info => "info",
        Page::Rename => "rename",
        Page::Qr => "qr",
        Page::Optimize => "optimize",
        Page::Transcribe => "transcribe",
        Page::Separate => "separate",
        Page::Screen => "screen",
        Page::Presets => "presets",
        Page::Flows => "flows",
        Page::Captions => "v_captions",
        Page::Eraser => "img_erase",
        Page::Watermark => "watermark",
        Page::Faces => "img_faces",
        Page::VideoAdjust => "v_adjust",
        Page::Translate => "v_translate",
        Page::Scan => "img_scan",
        Page::BgRemove => "img_removebg",
        Page::ImageEdit => "img_edit",
        Page::Tts => "tts",
        Page::ImageGen => "img_generate",
        Page::Dictation => "dictation",
        Page::Icons => "img_icons",
        Page::Reframe => "v_reframe",
        Page::Highlights => "v_highlights",
        Page::Restore => "img_restore",
        Page::Colorize => "img_colorize",
        Page::Photo => "photo",
        Page::Video => "video",
        Page::History | Page::Settings => "",
    }
}

fn models_size(bytes: u64) -> String {
    tools::human_size(bytes)
}

fn nav_item(ui: &mut Ui, p: &Palette, label: &str, selected: bool) -> bool {
    nav_item_resp(ui, p, label, selected).clicked()
}

fn nav_item_resp(ui: &mut Ui, p: &Palette, label: &str, selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::click());
    let fill = if selected {
        p.action
    } else if resp.hovered() {
        p.card
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 8, fill);
    // nomes longos (inglês, alemão…) não passam da borda do menu: uma linha só, cortada com "…", e o nome
    // inteiro aparece ao passar o mouse
    let text = crate::i18n::tr(label);
    let color = if selected { p.on_accent } else { p.text };
    let mut job = egui::text::LayoutJob::simple_singleline(text.clone(), FontId::proportional(14.5), color);
    job.wrap = egui::text::TextWrapping { max_width: rect.width() - 24.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    if widgets::rtl() {
        // em árabe, urdu e persa o texto já vem em ordem visual: cortar o fim apagaria o começo da leitura
        job.wrap.overflow_character = None;
    }
    let galley = ui.fonts(|f| f.layout_job(job));
    let elided = galley.elided;
    let y = rect.center().y - galley.size().y / 2.0;
    let x = if widgets::rtl() { rect.right() - 14.0 - galley.size().x } else { rect.left() + 14.0 };
    ui.painter().with_clip_rect(rect.shrink2(vec2(6.0, 0.0))).galley(egui::pos2(x, y), galley, color);
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    if elided { resp.on_hover_text(text) } else { resp }
}

/// Cartão com uma miniatura do tema.
fn theme_card(ui: &mut Ui, current: &Palette, t: Palette, name: &str, size: egui::Vec2, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, 12, t.bg);
    // a miniatura acompanha o layout: menu à direita em árabe, urdu e persa
    let m = |r: egui::Rect| widgets::mirror(r, rect);
    if widgets::compact() {
        // no celular, a miniatura é a de uma tela de celular: título, um cartão e a navegação embaixo
        let screen = egui::Rect::from_min_max(rect.min + vec2(8.0, 8.0), egui::pos2(rect.right() - 8.0, rect.bottom() - 30.0));
        let w = screen.width();
        painter.rect_filled(m(egui::Rect::from_min_size(screen.min + vec2(2.0, 2.0), vec2(w * 0.4, 6.0))), 3, t.text);
        let body = egui::Rect::from_min_max(screen.min + vec2(0.0, 13.0), egui::pos2(screen.right(), screen.bottom() - 13.0));
        painter.rect_filled(m(body), 5, t.card);
        painter.rect_filled(m(egui::Rect::from_min_size(body.min + vec2(6.0, 6.0), vec2(w * 0.55, 5.0))), 2, t.muted);
        painter.rect_filled(m(egui::Rect::from_min_size(egui::pos2(body.right() - 6.0 - w * 0.3, body.bottom() - 13.0), vec2(w * 0.3, 8.0))), 3, t.accent);
        let nav = egui::Rect::from_min_max(egui::pos2(screen.left(), screen.bottom() - 9.0), screen.max);
        painter.rect_filled(nav, 3, t.sidebar);
        for i in 0..5 {
            let c = egui::pos2(nav.left() + w * (i as f32 + 0.5) / 5.0, nav.center().y);
            painter.circle_filled(c, 2.2, if i == 0 { t.accent } else { t.muted });
        }
    } else {
    let side = egui::Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(46.0, rect.height() - 40.0));
    painter.rect_filled(m(side), 6, t.sidebar);
    painter.rect_filled(m(egui::Rect::from_min_size(side.min + vec2(6.0, 10.0), vec2(34.0, 8.0))), 3, t.accent);
    for i in 0..3 {
        painter.rect_filled(m(egui::Rect::from_min_size(side.min + vec2(6.0, 26.0 + i as f32 * 12.0), vec2(30.0, 6.0))), 3, t.muted);
    }
    let main = egui::Rect::from_min_max(egui::pos2(side.right() + 8.0, side.top()), egui::pos2(rect.right() - 8.0, side.bottom()));
    painter.rect_filled(m(main), 6, t.card);
    painter.rect_filled(m(egui::Rect::from_min_size(main.min + vec2(8.0, 10.0), vec2(70.0, 8.0))), 3, t.text);
    painter.rect_filled(m(egui::Rect::from_min_size(main.min + vec2(8.0, 26.0), vec2(100.0, 6.0))), 3, t.muted);
    painter.rect_filled(m(egui::Rect::from_min_size(main.right_bottom() - vec2(50.0, 20.0), vec2(42.0, 12.0))), 4, t.accent);
    }
    // o nome corta antes do ✔ do escolhido
    let mut job = egui::text::LayoutJob::simple_singleline(crate::i18n::tr(name), FontId::new(14.0, bold()), t.text);
    job.wrap = egui::text::TextWrapping { max_width: rect.width() - 24.0 - if selected { 26.0 } else { 0.0 }, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.fonts(|f| f.layout_job(job));
    let y = rect.bottom() - 16.0 - galley.size().y / 2.0;
    let x = if widgets::rtl() { rect.right() - 12.0 - galley.size().x } else { rect.left() + 12.0 };
    painter.galley(egui::pos2(x, y), galley, t.text);
    let stroke = if selected {
        Stroke::new(2.5f32, current.accent)
    } else if resp.hovered() {
        Stroke::new(1.5f32, current.muted)
    } else {
        Stroke::new(1.0f32, current.border)
    };
    painter.rect_stroke(rect, 12, stroke, egui::StrokeKind::Inside);
    if selected {
        let tick = if widgets::rtl() { rect.left_bottom() + vec2(18.0, -16.0) } else { rect.right_bottom() - vec2(18.0, 16.0) };
        painter.circle_filled(tick, 9.0, current.accent);
        painter.text(tick, Align2::CENTER_CENTER, crate::i18n::tr("✔"), FontId::proportional(11.0), Color32::WHITE);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

impl eframe::App for ConverApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        crate::ico::set_frame(ctx, self.pal.text);
        // "Igual ao sistema" no celular: acompanha a troca de tema do aparelho com o app aberto
        if cfg!(target_os = "android") && self.v2.is_some() && self.cfg.theme == "system" && ui2::system_dark() != self.pal.dark {
            self.pal = ui2::theme_palette("system");
            theme::apply(ctx, &self.pal);
        }
        // fechar com exportação rodando ou editor sem salvar: pergunta antes
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing_ok && !captura::active() {
            if let Some(why) = self.close_warning() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                if ask_yes_no(&why) {
                    self.closing_ok = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        self.captura_frame(ctx);
        self.handle_drop(ctx);
        self.handle_paste(ctx);
        // Android: o que outro app compartilhou com o Conver (link → Download; arquivos → como se fossem soltos)
        #[cfg(target_os = "android")]
        {
            let files: Vec<PathBuf> = std::mem::take(&mut *android::SHARED_FILES.lock().unwrap());
            self.inbox.lock().unwrap().extend(files);
            let texts: Vec<String> = std::mem::take(&mut *android::SHARED_TEXT.lock().unwrap());
            let links: Vec<String> = texts.iter().flat_map(|t| t.split_whitespace()).filter(|w| w.starts_with("http://") || w.starts_with("https://")).map(String::from).collect();
            if !links.is_empty() {
                self.download.add_links(&links);
                self.page = Page::Download;
            }
        }
        // arquivos enviados por outra instância (menu do botão direito com o Conver já aberto)
        let received: Vec<PathBuf> = std::mem::take(&mut *self.inbox.lock().unwrap());
        if !received.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.add_paths(received.into_iter().filter(|p| !p.as_os_str().is_empty()).collect());
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        let pal = self.pal;
        self.optimize.viewports(ctx, &pal);
        notify::set_focused(ctx.input(|i| i.viewport().focused.unwrap_or(true)));
        let p = self.pal;

        // celular em pé (menos de 600 dp): navegação embaixo, uma coluna e a Fila em tela cheia; o tablet fica como o PC
        let compact = self.v2.is_some() && ctx.screen_rect().width() < widgets::COMPACT_WIDTH;
        widgets::set_compact(compact);
        // Android: faixas vazias no lugar da barra de status e da barra de gestos (ou do teclado, que empurra a tela)
        #[cfg(target_os = "android")]
        {
            let (top, bottom) = android::insets(ctx.input(|i| i.time));
            let ppp = ctx.pixels_per_point();
            let screen = ctx.screen_rect();
            widgets::set_safe(Some(egui::Rect::from_min_max(screen.min + egui::vec2(0.0, top / ppp), screen.max - egui::vec2(0.0, bottom / ppp))));
            // ícones da barra de status escuros no tema claro
            android::dark_bar_icons(!p.dark);
            let fill = if compact || self.welcome.is_some() { p.bg } else { p.sidebar };
            if top > 0.0 {
                egui::TopBottomPanel::top("barra_status").exact_height(top / ppp).show_separator_line(false).frame(Frame::NONE.fill(fill)).show(ctx, |_| {});
            }
            if bottom > 0.0 {
                let fill = if compact && self.welcome.is_none() { p.sidebar } else { fill };
                egui::TopBottomPanel::bottom("barra_gestos").exact_height(bottom / ppp).show_separator_line(false).frame(Frame::NONE.fill(fill)).show(ctx, |_| {});
            }
        }
        if let Some(w) = self.welcome.as_mut() {
            widgets::set_crumb(None);
            let mut done = None;
            egui::CentralPanel::default()
                .frame(Frame::default().fill(p.bg).inner_margin(if compact { Margin::symmetric(14, 12) } else { Margin::symmetric(26, 20) }))
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        if let welcome::Outcome::Done(packs) = w.ui(ui, &p, &self.downloads) {
                            done = Some(packs);
                        }
                    });
                });
            if let Some(packs) = done {
                self.downloads.add(ctx, &packs);
                self.welcome = None;
                if self.captura.is_none() {
                    self.cfg.welcome_done = true;
                    self.cfg.save();
                }
            }
            return;
        }

        // árabe, urdu e persa: o menu fica à direita e as colunas se alinham pela direita (veja `widgets::rtl`)
        let side = if widgets::rtl() { egui::panel::Side::Right } else { egui::panel::Side::Left };
        job::set_origin(page_id(self.page));
        widgets::set_crumb(Some(ui2::crumb(self.page)));
        if self.v2.is_some() && widgets::take_go_home() {
            self.open_tool(Page::Home);
        }
        // estrela do cabeçalho: fixa a ferramenta aberta na barra lateral
        if self.v2.is_some() && widgets::take_star_click() {
            self.toggle_favorite(self.page);
        }
        widgets::set_star((self.v2.is_some() && ui2::can_pin(self.page)).then(|| self.is_favorite(self.page)));
        // Voltar do Android (chega como Esc): fecha o que está por cima ou volta ao Início; no Início, sai
        if self.v2.is_some() && widgets::touch() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !self.go_back() && cfg!(target_os = "android") {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if compact {
            // com o teclado da tela aberto, a navegação some (sobra lugar para o campo e o que ele muda)
            if !(widgets::touch() && ctx.wants_keyboard_input()) {
                egui::TopBottomPanel::bottom("nav_baixo")
                    .resizable(false)
                    .show_separator_line(false)
                    .frame(Frame::default().fill(p.sidebar).inner_margin(Margin { left: 0, right: 0, top: 4, bottom: 8 }))
                    .show(ctx, |ui| self.bottom_nav(ui));
            }
            self.palette_ui(ctx);
            self.more_sheet(ctx);
        } else if self.v2.is_some() {
            egui::SidePanel::new(side, "nav2")
                .exact_width(76.0)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::default().fill(p.sidebar).inner_margin(Margin::symmetric(4, 8)))
                .show(ctx, |ui| self.rail(ui));
            if self.v2.as_ref().is_some_and(|v| v.queue_open) {
                let other = if widgets::rtl() { egui::panel::Side::Left } else { egui::panel::Side::Right };
                egui::SidePanel::new(other, "fila")
                    .exact_width(300.0)
                    .resizable(false)
                    .frame(Frame::default().fill(p.sidebar).inner_margin(Margin::symmetric(14, 16)))
                    .show(ctx, |ui| ui.with_layout(widgets::down(), |ui| self.queue_ui(ui)));
            }
            self.palette_ui(ctx);
        } else {
            egui::SidePanel::new(side, "nav")
                .exact_width(232.0)
                .resizable(false)
                .show_separator_line(false)
                .frame(Frame::default().fill(p.sidebar).inner_margin(Margin::symmetric(14, 16)))
                .show(ctx, |ui| {
                    ui.with_layout(widgets::down(), |ui| self.sidebar(ui));
                });
        }

        egui::CentralPanel::default()
            .frame(Frame::default().fill(p.bg).inner_margin(if compact { Margin::symmetric(14, 12) } else { Margin::symmetric(26, 20) }))
            .show(ctx, |ui| ui.with_layout(widgets::down(), |ui| {
                if compact && self.v2.as_ref().is_some_and(|v| v.queue_open) {
                    self.queue_ui(ui);
                    return;
                }
                if self.page == Page::Photo {
                    self.update_banner(ui);
                    self.photo.ui(ui, &p);
                    return;
                }
                // gravando a tela ou tocando a prévia: miniaturas e cópias leves esperam (não disputam a CPU)
                crate::vmedia::hold(self.screen.recording() || self.recorder.recording() || self.video.playing());
                // "Abrir no editor de vídeo" no resultado de outra ferramenta
                if let Some(f) = widgets::OPEN_IN_VIDEO.lock().unwrap().take() {
                    let name = f.to_string_lossy().to_string();
                    // o .cortes.json fica ao lado do vídeo: abre o vídeo, que já entra cortado
                    let file = match name.strip_suffix(".cortes.json") {
                        Some(base) => std::fs::read_dir(f.parent().unwrap_or(std::path::Path::new(".")))
                            .into_iter()
                            .flatten()
                            .flatten()
                            .map(|e| e.path())
                            .find(|p| p.file_stem().is_some_and(|s| p.with_file_name(s).to_string_lossy() == base) && crate::vmedia::accepts(p) && tools::ext_lower(p) != "json")
                            .unwrap_or(f),
                        None => f,
                    };
                    self.video.open_external(file);
                    self.page = Page::Video;
                }
                if self.page == Page::Video {
                    self.update_banner(ui);
                    self.video.ui(ui, &p);
                    // "Abrir este quadro no editor de imagens"
                    if let Some(f) = self.video.to_photo.take() {
                        self.photo.open(vec![f]);
                        self.page = Page::Photo;
                    }
                    return;
                }
                // ferramentas de imagem no layout de prévia fixa: a página não rola, só o painel de ajustes
                if matches!(self.page, Page::BgRemove | Page::Eraser | Page::ImageEdit | Page::Scan | Page::Restore | Page::Colorize | Page::Icons | Page::Faces | Page::Watermark | Page::Img(_)) {
                    self.update_banner(ui);
                    match self.page {
                        Page::BgRemove => self.bgremove.ui(ui, &p),
                        Page::Eraser => self.eraser.ui(ui, &p),
                        Page::ImageEdit => self.imageedit.ui(ui, &p),
                        Page::Scan => self.scan.ui(ui, &p),
                        Page::Restore => self.restore.ui(ui, &p, &self.thumbs),
                        Page::Colorize => self.colorize.ui(ui, &p, &self.thumbs),
                        Page::Icons => self.icons.ui(ui, &p),
                        Page::Faces => self.faces.ui(ui, &p),
                        Page::Watermark => self.watermark.ui(ui, &p),
                        Page::Img(t) => {
                            if let Some(page) = self.images.get_mut(&t) {
                                page.ui(ui, &p, &self.thumbs);
                            }
                        }
                        _ => {}
                    }
                    return;
                }
                if self.page == Page::Flows {
                    self.update_banner(ui);
                    self.flows.ui(ui, &p);
                    if self.flows.take_go_settings() {
                        self.page = Page::Settings;
                    }
                    return;
                }
                let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
                if let Some(off) = self.captura.as_ref().and_then(|c| c.cenas.get(c.atual)).and_then(|c| c.scroll) {
                    area = area.vertical_scroll_offset(off);
                }
                area.show(ui, |ui| {
                    // folga para a barra de rolagem, que fica à direita mesmo em árabe, urdu e persa
                    let full = ui.available_rect_before_wrap();
                    let gap = if widgets::rtl() { 16.0 } else { 6.0 };
                    let content = egui::Rect::from_min_max(full.min, egui::pos2(full.max.x - gap, full.max.y));
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(content).layout(widgets::down()), |ui| {
                    ui.set_width(content.width());
                    self.update_banner(ui);
                    match self.page {
                        Page::Home => self.home_ui(ui),
                        Page::Img(t) => {
                            if let Some(page) = self.images.get_mut(&t) {
                                page.ui(ui, &p, &self.thumbs);
                            }
                        }
                        Page::Media(t) => {
                            if let Some(page) = self.medias.get_mut(&t) {
                                page.ui(ui, &p, &self.durs);
                            }
                        }
                        Page::Download => self.download.ui(ui, &p),
                        Page::Pdf(t) => {
                            if let Some(page) = self.pdfs.get_mut(&t) {
                                page.ui(ui, &p);
                            }
                        }
                        Page::Watch => self.watch.ui(ui, &p),
                        Page::Rename => self.rename.ui(ui, &p),
                        Page::Qr => self.qr.ui(ui, &p),
                        Page::Optimize => self.optimize.ui(ui, &p),
                        Page::History => self.history.ui(ui, &p),
                        Page::Recorder => self.recorder.ui(ui, &p),
                        Page::Ocr => self.ocr.ui(ui, &p, &self.thumbs),
                        Page::Info => self.info.ui(ui, &p),
                        Page::Transcribe => self.transcribe.ui(ui, &p, &self.durs),
                        Page::Separate => self.separate.ui(ui, &p, &self.durs),
                        Page::Screen => self.screen.ui(ui, &p),
                        Page::Presets => self.presets.ui(ui, &p),
                        Page::Flows => {}
                        Page::Captions => self.captions.ui(ui, &p, &self.durs),
                        Page::Eraser => self.eraser.ui(ui, &p),
                        Page::Watermark => self.watermark.ui(ui, &p),
                        Page::Faces => self.faces.ui(ui, &p),
                        Page::VideoAdjust => self.video_adjust.ui(ui, &p),
                        Page::Translate => self.translate.ui(ui, &p),
                        Page::Scan => self.scan.ui(ui, &p),
                        Page::BgRemove => self.bgremove.ui(ui, &p),
                        Page::ImageEdit => self.imageedit.ui(ui, &p),
                        Page::Tts => self.tts.ui(ui, &p),
                        Page::ImageGen => {
                            self.imagegen.ui(ui, &p);
                            // "Editar" num resultado: abre a imagem em "Editar imagem"
                            if let Some(f) = self.imagegen.edit_request.take() {
                                self.imageedit.open_file(f);
                                self.page = Page::ImageEdit;
                            }
                        }
                        Page::Dictation => self.dictation.ui(ui, &p),
                        Page::Icons => self.icons.ui(ui, &p),
                        Page::Reframe => self.reframe.ui(ui, &p, &self.durs),
                        Page::Highlights => self.highlights.ui(ui, &p, &self.durs),
                        Page::Restore => self.restore.ui(ui, &p, &self.thumbs),
                        Page::Colorize => self.colorize.ui(ui, &p, &self.thumbs),
                        Page::Photo | Page::Video => {}
                        Page::Settings => self.settings_ui(ui),
                    }
                    });
                });
            }));

        // navegador de arquivos do Conver (toque), por cima de tudo
        picker::ui(ctx, &self.pal);
        #[cfg(target_os = "android")]
        android::keyboard(ctx.wants_keyboard_input());
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            widgets::paint_drop_overlay(ctx, &self.pal);
        }
    }
}

/// Pergunta com Sim e Não (janela do Windows).
fn ask_yes_no(text: &str) -> bool {
    rfd::MessageDialog::new()
        .set_title("Conver")
        .set_level(rfd::MessageLevel::Warning)
        .set_description(text)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}

/// Entrada no Android: o sistema carrega o Conver como biblioteca (`libconver.so`) e chama esta função.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use std::sync::atomic::{AtomicBool, Ordering};
    // o Conver já está aberto e alguém compartilhou com ele: esta segunda Activity só entrega e fecha
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::SeqCst) {
        android::hand_over(&app);
        return;
    }
    android::init(&app);
    android::remember_task();
    android::take_intent(&app);
    // dados e temporários ficam na pasta interna do app
    if let Some(dir) = app.internal_data_path() {
        // SAFETY: ainda não há outras threads
        unsafe {
            std::env::set_var("HOME", &dir);
            std::env::set_var("XDG_DATA_HOME", &dir);
            std::env::set_var("TMPDIR", dir.join("tmp"));
        }
        let _ = std::fs::create_dir_all(dir.join("tmp"));
    }
    let inbox: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let options = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
    let _ = eframe::run_native("Conver", options, Box::new(move |cc| Ok(Box::new(ConverApp::new(cc, inbox)))));
    RUNNING.store(false, Ordering::SeqCst);
}

#[allow(dead_code)]
fn main() -> eframe::Result {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    // linha de comando e MCP (chamados pelo conver-cli.exe, que repassa o terminal)
    if args.first().and_then(|a| a.to_str()) == Some("--cli") {
        if let Ok(cfg) = std::fs::read_to_string(tools::app_dir().join("config.json")) {
            if let Some(lang) = serde_json::from_str::<serde_json::Value>(&cfg).ok().and_then(|v| v["lang"].as_str().map(String::from)) {
                i18n::set(&lang);
            }
        }
        let rest: Vec<String> = args[1..].iter().map(|a| a.to_string_lossy().into_owned()).collect();
        tools::kill_children_on_exit();
        tools::exit_now(cli::main(rest));
    }
    // atualização da versão portátil: este é o Conver.exe novo, rodando da pasta temporária
    if args.first().and_then(|a| a.to_str()) == Some("--aplicar-atualizacao") {
        let rest: Vec<String> = args[1..].iter().map(|a| a.to_string_lossy().into_owned()).collect();
        std::process::exit(updater::run_apply(&rest));
    }
    // ajudante da aba Otimizar, já como administrador (o Windows perguntou ao abrir)
    if args.first().and_then(|a| a.to_str()) == Some("--otimizar-admin") {
        let rest: Vec<String> = args[1..].iter().map(|a| a.to_string_lossy().into_owned()).collect();
        std::process::exit(winsys::admin_main(&rest));
    }
    // usados pelo instalador
    match args.first().and_then(|a| a.to_str()) {
        Some("--registrar-menu") => {
            let _ = integration::register_menu();
            return Ok(());
        }
        Some("--remover-menu") => {
            integration::unregister_menu();
            return Ok(());
        }
        _ => {}
    }
    let inbox: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    // fechar a janela (ou o app cair) encerra os ffmpeg, o microfone do ditado e os servidores de IA
    tools::kill_children_on_exit();
    if !captura::active() && integration::single_instance(&args, inbox.clone()) {
        return Ok(()); // o Conver já estava aberto e recebeu os arquivos
    }
    let icon = eframe::icon_data::from_png_bytes(LOGO_PNG).unwrap_or_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Conver")
            .with_inner_size(captura::janela().unwrap_or([1140.0, 740.0]))
            .with_min_inner_size(if captura::active() { [320.0, 480.0] } else { [920.0, 600.0] })
            .with_drag_and_drop(true)
            .with_icon(Arc::new(icon)),
        ..Default::default()
    };
    let r = eframe::run_native("Conver", options, Box::new(move |cc| Ok(Box::new(ConverApp::new(cc, inbox)))));
    // a janela já fechou e o app (com as gravações e o ffmpeg) já foi descartado: veja `tools::exit_now`
    crate::vmedia::shutdown();
    if r.is_ok() {
        tools::exit_now(0);
    }
    r
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_new;
#[cfg(test)]
mod tests_new2;
#[cfg(test)]
mod tests_v1;
#[cfg(test)]
mod tests_v11;
#[cfg(test)]
mod tests_v12;
#[cfg(test)]
mod tests_v13;
#[cfg(test)]
mod tests_v14;
#[cfg(test)]
mod tests_v15;
#[cfg(test)]
mod tests_v16;
#[cfg(test)]
mod tests_v17;
#[cfg(test)]
mod tests_v18;
#[cfg(test)]
mod tests_v22;
#[cfg(test)]
mod tests_v23;
