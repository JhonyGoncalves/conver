//! Aba "Otimizar o PC": monitor (e o mini monitor sobreposto, sempre por cima), Modo foco, Liberar espaço e
//! Clean Windows. Só no Windows (`ui2::offered`).

use crate::cleanwin::{self, Group, Item, Level};
use crate::focus::{self, Settings};
use crate::space::{self, SGroup, Spot};
use crate::sysmon::{self, Session, Totals};
use crate::theme::{Palette, bold};
use crate::widgets::{self, card, hint};
use eframe::egui::{self, Align, Color32, Rect, RichText, Sense, Stroke, Ui, vec2};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Monitor,
    Focus,
    Space,
    Clean,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sort {
    Ram,
    Vram,
    Cpu,
    Gpu,
}

#[derive(Default)]
struct CleanState {
    items: Option<Vec<Item>>,
    busy: Option<&'static str>,
    log: Vec<(bool, String)>,
    has_backup: bool,
}

#[derive(Default)]
struct SpaceState {
    spots: Option<Vec<Spot>>,
    busy: Option<String>,
    result: Option<String>,
}

/// O que o mini monitor (outra janela) divide com a tela.
struct Mini {
    open: bool,
    pal: Palette,
    pos: Option<[f32; 2]>,
    moved: bool,
}

pub struct OptimizePage {
    tab: Tab,
    cfg: Settings,
    sort: Sort,
    sessions: Option<Vec<(PathBuf, Session)>>,
    report: Option<(PathBuf, Session)>,
    picking: Option<bool>,
    filter: String,
    clean: Arc<Mutex<CleanState>>,
    space: Arc<Mutex<SpaceState>>,
    mini: Arc<Mutex<Mini>>,
    /// Itens do Clean Windows que uma atualização religou (aviso no topo).
    reverted: Arc<Mutex<Vec<String>>>,
    reverted_dismissed: bool,
    pending_compact: Option<usize>,
    /// Captura: procura sozinho ao abrir "Liberar espaço".
    auto_scan: bool,
}

impl OptimizePage {
    pub fn new(pal: Palette) -> Self {
        let cfg = focus::load();
        let reverted: Arc<Mutex<Vec<String>>> = Arc::default();
        // ao abrir o app: o Windows religou algo do Clean Windows?
        if cfg!(windows) && cleanwin::has_backup() && !crate::captura::active() {
            let r = reverted.clone();
            std::thread::spawn(move || *r.lock().unwrap() = cleanwin::reverted());
        }
        let mini = Mini { open: false, pal, pos: cfg.mini_pos, moved: false };
        Self {
            tab: Tab::Monitor,
            cfg,
            sort: Sort::Ram,
            sessions: None,
            report: None,
            picking: None,
            filter: String::new(),
            clean: Arc::default(),
            space: Arc::default(),
            mini: Arc::new(Mutex::new(mini)),
            reverted,
            reverted_dismissed: false,
            pending_compact: None,
            auto_scan: false,
        }
    }

    /// Captura: abre numa aba (`CONVER_OTIMIZAR=monitor|foco|espaco|clean`).
    pub fn capture(&mut self) {
        self.tab = match std::env::var("CONVER_OTIMIZAR").as_deref() {
            Ok("foco") => Tab::Focus,
            Ok("espaco") => Tab::Space,
            Ok("clean") => Tab::Clean,
            _ => Tab::Monitor,
        };
        self.auto_scan = true;
    }

    fn save(&self) {
        focus::save(&self.cfg);
    }

    /// Chamado a cada quadro do app: mantém o mini monitor (janela própria) aberto.
    pub fn viewports(&mut self, ctx: &egui::Context, pal: &Palette) {
        let (open, pos, moved) = {
            let mut m = self.mini.lock().unwrap();
            m.pal = *pal;
            (m.open, m.pos, std::mem::take(&mut m.moved))
        };
        if moved && pos != self.cfg.mini_pos {
            self.cfg.mini_pos = pos;
            self.save();
        }
        if !open {
            return;
        }
        let rows = 5.0;
        let mut b = egui::ViewportBuilder::default()
            .with_title("Conver")
            .with_inner_size([228.0, 34.0 + rows * 25.0 + 10.0])
            .with_resizable(false)
            .with_decorations(false)
            .with_taskbar(false)
            .with_window_level(egui::WindowLevel::AlwaysOnTop);
        if let Some([x, y]) = pos {
            b = b.with_position([x, y]);
        }
        let mini = self.mini.clone();
        ctx.show_viewport_deferred(egui::ViewportId::from_hash_of("conver_mini_monitor"), b, move |ctx, _| mini_ui(ctx, &mini));
    }

    /// Aviso no topo das telas quando uma atualização do Windows religou o que o Clean Windows desligou.
    /// Devolve `true` se a pessoa pediu para ver (abrir esta tela).
    pub fn reverted_banner(&mut self, ui: &mut Ui, p: &Palette) -> bool {
        let n = self.reverted.lock().unwrap().len();
        if n == 0 || self.reverted_dismissed {
            return false;
        }
        let mut go = false;
        egui::Frame::default().fill(p.accent_soft).stroke(Stroke::new(1.0f32, p.accent)).corner_radius(8).inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(crate::i18n::tr(format!("Uma atualização do Windows religou {n} itens do Clean Windows."))).color(p.text));
                ui.with_layout(widgets::back(Align::Center), |ui| {
                    if widgets::secondary(ui, p, "Agora não", true) {
                        self.reverted_dismissed = true;
                    }
                    if widgets::primary(ui, p, "Desligar de novo", true) {
                        go = true;
                        self.reverted_dismissed = true;
                        self.tab = Tab::Clean;
                        self.start_clean_scan(ui.ctx(), true);
                    }
                });
            });
        });
        ui.add_space(8.0);
        go
    }

    pub fn ui(&mut self, ui: &mut Ui, p: &Palette) {
        widgets::header(ui, p, "Otimizar o PC", "Acompanhe o uso do PC, libere memória antes de trabalhar, apague caches e desligue o que o Windows roda à toa.");
        widgets::segmented(ui, p, &mut self.tab, &[(Tab::Monitor, "Monitor"), (Tab::Focus, "Modo foco"), (Tab::Space, "Liberar espaço"), (Tab::Clean, "Clean Windows")]);
        ui.add_space(10.0);
        let idle = {
            let c = self.clean.lock().unwrap();
            c.items.is_none() && c.busy.is_none()
        };
        if self.tab == Tab::Clean && idle {
            self.start_clean_scan(ui.ctx(), false);
        }
        match self.tab {
            Tab::Monitor => self.monitor_ui(ui, p),
            Tab::Focus => self.focus_ui(ui, p),
            Tab::Space => self.space_ui(ui, p),
            Tab::Clean => self.clean_ui(ui, p),
        }
    }

    // ------------------------------------------------------------ monitor

    fn monitor_ui(&mut self, ui: &mut Ui, p: &Palette) {
        sysmon::want(true);
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(1000));
        if let Some((path, s)) = self.report.clone() {
            self.report_ui(ui, p, &path, &s);
            return;
        }
        let now = sysmon::now();
        let hist = sysmon::history();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            for (label, value, sub, pct, f) in tiles(&now) {
                tile(ui, p, label, &value, &sub, pct, &hist.iter().map(f).collect::<Vec<_>>());
            }
        });
        ui.add_space(6.0);
        if now.swapping() {
            ui.label(RichText::new(crate::i18n::tr("A RAM acabou: o Windows está usando o disco como memória, e tudo fica lento.")).color(p.accent));
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let open = self.mini.lock().unwrap().open;
            if widgets::secondary(ui, p, if open { "Fechar o mini monitor" } else { "Mini monitor" }, true) {
                self.mini.lock().unwrap().open = !open;
            }
            match sysmon::recording() {
                Some(secs) => {
                    if widgets::primary(ui, p, &crate::i18n::tr(format!("Parar e salvar ({})", clock(secs))), true) {
                        sysmon::stop_recording();
                        self.sessions = None;
                    }
                }
                None => {
                    if widgets::secondary(ui, p, "Gravar sessão", true) {
                        sysmon::start_recording();
                    }
                }
            }
            widgets::info(ui, p, "Gravar sessão guarda o uso do PC a cada segundo (de uma compilação ou de um teste do jogo, por exemplo) e mostra os picos e os programas que mais pesaram.");
        });
        ui.add_space(12.0);
        // programas
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(crate::i18n::tr("Programas")).family(bold()).color(p.text));
                ui.with_layout(widgets::back(Align::Center), |ui| {
                    widgets::segmented(ui, p, &mut self.sort, &[(Sort::Gpu, "GPU"), (Sort::Cpu, "CPU"), (Sort::Vram, "VRAM"), (Sort::Ram, "RAM")]);
                });
            });
            ui.add_space(4.0);
            let mut list = sysmon::procs();
            match self.sort {
                Sort::Ram => list.sort_by(|a, b| b.ram.cmp(&a.ram)),
                Sort::Vram => list.sort_by(|a, b| b.vram.cmp(&a.vram)),
                Sort::Cpu => list.sort_by(|a, b| b.cpu.total_cmp(&a.cpu)),
                Sort::Gpu => list.sort_by(|a, b| b.gpu.total_cmp(&a.gpu)),
            }
            proc_table(ui, p, &list.iter().take(14).map(|x| (x.name.clone(), x.count, x.ram, x.vram, x.cpu, x.gpu)).collect::<Vec<_>>());
        });
        ui.add_space(12.0);
        // sessões gravadas
        let sessions = self.sessions.get_or_insert_with(sysmon::sessions).clone();
        if !sessions.is_empty() {
            card(ui, p, |ui| {
                ui.label(RichText::new(crate::i18n::tr("Sessões gravadas")).family(bold()).color(p.text));
                ui.add_space(4.0);
                for (path, s) in sessions.iter().take(12) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&s.started).color(p.text));
                        ui.label(RichText::new(clock(s.secs)).color(p.muted));
                        ui.label(RichText::new(crate::i18n::tr(format!("RAM até {:.0}%", s.peak(Totals::ram_pct)))).color(p.muted));
                        ui.label(RichText::new(crate::i18n::tr(format!("VRAM até {:.0}%", s.peak(Totals::vram_pct)))).color(p.muted));
                        ui.with_layout(widgets::back(Align::Center), |ui| {
                            if widgets::secondary(ui, p, "Ver", true) {
                                self.report = Some((path.clone(), s.clone()));
                            }
                        });
                    });
                }
            });
        }
    }

    fn report_ui(&mut self, ui: &mut Ui, p: &Palette, path: &PathBuf, s: &Session) {
        ui.horizontal(|ui| {
            if widgets::secondary(ui, p, "Voltar", true) {
                self.report = None;
            }
            ui.label(RichText::new(crate::i18n::tr(format!("Sessão de {}", s.started))).family(bold()).size(16.0).color(p.text));
            ui.label(RichText::new(clock(s.secs)).color(p.muted));
            ui.with_layout(widgets::back(Align::Center), |ui| {
                if widgets::secondary(ui, p, "Apagar", true) {
                    let _ = std::fs::remove_file(path);
                    self.report = None;
                    self.sessions = None;
                }
            });
        });
        ui.add_space(8.0);
        // picos
        let last = s.samples.last().copied().unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
            let peak_ram = s.samples.iter().map(|t| t.ram_used).max().unwrap_or(0);
            let peak_vram = s.samples.iter().map(|t| t.vram_used).max().unwrap_or(0);
            let swaps = s.samples.iter().filter(|t| t.swapping()).count();
            let lines: Vec<(&str, String, String)> = vec![
                ("Pico de RAM", format!("{:.0}%", s.peak(Totals::ram_pct)), crate::i18n::tr(format!("{} de {}", gb(peak_ram), gb(last.ram_total)))),
                ("Pico de VRAM", format!("{:.0}%", s.peak(Totals::vram_pct)), crate::i18n::tr(format!("{} de {}", gb(peak_vram), gb(last.vram_total)))),
                ("Pico de CPU", format!("{:.0}%", s.peak(|t| t.cpu)), String::new()),
                ("Pico de GPU", format!("{:.0}%", s.peak(|t| t.gpu)), String::new()),
                ("Disco como memória", if swaps == 0 { crate::i18n::tr("nunca") } else { clock(swaps as f32) }, String::new()),
            ];
            for (label, value, sub) in lines {
                tile(ui, p, label, &value, &sub, None, &[]);
            }
        });
        ui.add_space(10.0);
        card(ui, p, |ui| {
            let h = 180.0;
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            let series: [(&str, Color32, fn(&Totals) -> f32); 5] = [
                ("RAM", p.action, Totals::ram_pct),
                ("VRAM", Color32::from_rgb(0x8E, 0x5C, 0xD9), Totals::vram_pct),
                ("CPU", Color32::from_rgb(0x2F, 0x8F, 0xD8), |t| t.cpu),
                ("GPU", Color32::from_rgb(0x3C, 0xA8, 0x6B), |t| t.gpu),
                ("Disco", Color32::from_rgb(0xD9, 0x9A, 0x2B), |t| t.disk),
            ];
            let painter = ui.painter_at(rect);
            for i in 0..=4 {
                let y = rect.bottom() - rect.height() * i as f32 / 4.0;
                painter.line_segment([egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)], Stroke::new(1.0f32, p.border));
            }
            for (_, color, f) in series {
                line(&painter, rect, &s.samples.iter().map(f).collect::<Vec<_>>(), 100.0, color);
            }
            ui.horizontal(|ui| {
                for (name, color, _) in series {
                    let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    ui.painter().rect_filled(r, 2, color);
                    ui.label(RichText::new(crate::i18n::tr(name)).size(12.0).color(p.muted));
                    ui.add_space(6.0);
                }
            });
        });
        ui.add_space(10.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Programas que mais pesaram (picos)")).family(bold()).color(p.text));
            ui.add_space(4.0);
            proc_table(ui, p, &s.top.iter().take(15).map(|x| (x.name.clone(), x.count, x.ram, x.vram, x.cpu, x.gpu)).collect::<Vec<_>>());
        });
    }

    // ------------------------------------------------------------ Modo foco

    fn focus_ui(&mut self, ui: &mut Ui, p: &Palette) {
        let (active, busy, log, left) = focus::status();
        if busy {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
        }
        card(ui, p, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 5.0, if active { p.ok } else { p.border });
                ui.label(RichText::new(crate::i18n::tr(if active { "Modo foco ligado" } else { "Modo foco desligado" })).family(bold()).size(16.0).color(p.text));
                ui.with_layout(widgets::back(Align::Center), |ui| {
                    let ctx = ui.ctx().clone();
                    let repaint = move || ctx.request_repaint();
                    if busy {
                        ui.spinner();
                    } else if active {
                        if widgets::primary(ui, p, "Desligar", true) {
                            focus::off(repaint);
                        }
                    } else if widgets::primary(ui, p, "Ligar", true) {
                        focus::on(self.cfg.clone(), repaint);
                    }
                });
            });
            for (ok, t) in &log {
                ui.horizontal(|ui| {
                    ui.add(crate::ico::img_c(if *ok { "ok" } else { "erro" }, 14.0, if *ok { p.ok } else { p.accent }));
                    ui.label(RichText::new(t).size(13.0).color(p.text));
                });
            }
            if !left.is_empty() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(crate::i18n::tr(format!("Não fecharam: {} (podem estar perguntando se quer salvar).", left.join(", ")))).color(p.accent));
                    if widgets::secondary(ui, p, "Fechar à força", true) {
                        focus::force_close();
                    }
                });
            }
            if !active && log.is_empty() {
                hint(ui, p, "Desligar devolve o plano de energia, a indexação, o Windows Update e a prioridade. Os programas fechados não reabrem sozinhos.");
            }
        });
        ui.add_space(10.0);
        let mut changed = false;
        card(ui, p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Fechar ao ligar")).family(bold()).color(p.text));
            hint(ui, p, "Cada programa recebe o pedido de fechar (como o X da janela). O que não fechar em 8 s fica para você decidir.");
            changed |= names_editor(ui, p, &mut self.cfg.close, &mut self.picking, false, &mut self.filter);
        });
        ui.add_space(10.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Prioridade alta para")).family(bold()).color(p.text));
            hint(ui, p, "O seu editor, compilador ou jogo. Os que abrirem com o foco ligado também ganham.");
            changed |= names_editor(ui, p, &mut self.cfg.boost, &mut self.picking, true, &mut self.filter);
        });
        ui.add_space(10.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Também")).family(bold()).color(p.text));
            changed |= widgets::check(ui, &mut self.cfg.power, crate::i18n::tr("Plano de energia de alto desempenho")).changed();
            changed |= widgets::check(ui, &mut self.cfg.pause, crate::i18n::tr("Pausar a indexação e o Windows Update")).changed();
            changed |= widgets::check(ui, &mut self.cfg.purge, crate::i18n::tr("Esvaziar a memória em espera")).changed();
            hint(ui, p, "Pausar e esvaziar precisam de administrador: o Windows pergunta ao ligar.");
        });
        if changed {
            self.save();
        }
        if let Some(boost) = self.picking {
            self.pick_window(ui.ctx(), p, boost);
        }
    }

    /// Lista de programas abertos para escolher (fechar ou prioridade).
    fn pick_window(&mut self, ctx: &egui::Context, p: &Palette, boost: bool) {
        sysmon::want(true);
        let mut open = true;
        let w = widgets::modal_width(ctx, 380.0);
        egui::Modal::new(egui::Id::new("otim_escolher")).show(ctx, |ui| {
            ui.set_width(w);
            ui.label(RichText::new(crate::i18n::tr("Programas abertos")).family(bold()).size(15.0).color(p.text));
            ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(crate::i18n::tr("Buscar")).desired_width(f32::INFINITY));
            ui.add_space(4.0);
            let list = if boost { &mut self.cfg.boost } else { &mut self.cfg.close };
            let f = self.filter.to_lowercase();
            let mut procs: Vec<sysmon::Proc> = sysmon::procs().into_iter().filter(|x| !SYSTEM.contains(&x.name.to_lowercase().as_str()) && x.name.to_lowercase().contains(&f)).collect();
            procs.sort_by(|a, b| b.ram.cmp(&a.ram));
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for x in procs.iter().take(60) {
                    let mut on = list.iter().any(|n| crate::winsys::exe_eq(n, &x.name));
                    ui.horizontal(|ui| {
                        if widgets::check(ui, &mut on, &x.name).changed() {
                            if on {
                                list.push(format!("{}.exe", x.name));
                            } else {
                                list.retain(|n| !crate::winsys::exe_eq(n, &x.name));
                            }
                        }
                        ui.with_layout(widgets::back(Align::Center), |ui| {
                            ui.label(RichText::new(crate::tools::human_size(x.ram)).size(12.0).color(p.muted));
                        });
                    });
                }
            });
            ui.add_space(6.0);
            if widgets::primary(ui, p, "Pronto", true) {
                open = false;
            }
        });
        if !open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.picking = None;
            self.filter.clear();
            self.save();
        }
    }

    // ------------------------------------------------------------ Liberar espaço

    fn space_ui(&mut self, ui: &mut Ui, p: &Palette) {
        ui.horizontal_wrapped(|ui| {
            for (d, free, total) in drives() {
                ui.label(RichText::new(crate::i18n::tr(format!("{d} {} livres de {}", gb(free), gb(total)))).color(if free < total / 10 { p.accent } else { p.muted }));
                ui.add_space(10.0);
            }
        });
        ui.add_space(6.0);
        card(ui, p, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Pastas de projetos")).family(bold()).color(p.text));
            hint(ui, p, "Onde procurar compilações (Rust, Node, CMake, Unity, Unreal, Godot, .NET, Gradle). Elas voltam ao compilar de novo.");
            let mut remove = None;
            for (i, f) in self.cfg.folders.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(f.display().to_string()).color(p.text));
                    if crate::ico::button(ui, "fechar", "Tirar da lista", true) {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                self.cfg.folders.remove(i);
                self.save();
            }
            if widgets::secondary(ui, p, "+ Pasta", true) {
                crate::picker::Dialog::new("otim_pasta").title("Pasta de projetos").pick_folder();
            }
            if let Some(f) = crate::picker::got_one("otim_pasta") {
                if !self.cfg.folders.contains(&f) {
                    self.cfg.folders.push(f);
                    self.save();
                }
            }
        });
        ui.add_space(10.0);
        if std::mem::take(&mut self.auto_scan) {
            self.start_space_scan(ui.ctx());
        }
        let (busy, result, has) = {
            let s = self.space.lock().unwrap();
            (s.busy.clone(), s.result.clone(), s.spots.is_some())
        };
        ui.horizontal(|ui| {
            if let Some(b) = &busy {
                ui.spinner();
                ui.add(egui::Label::new(RichText::new(b).color(p.muted)).truncate());
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            } else if widgets::primary(ui, p, if has { "Procurar de novo" } else { "Procurar" }, true) {
                self.start_space_scan(ui.ctx());
            }
            if let Some(r) = &result {
                ui.label(RichText::new(r).color(p.ok));
            }
        });
        let Some(mut spots) = self.space.lock().unwrap().spots.clone() else { return };
        ui.add_space(8.0);
        let mut changed = false;
        let mut compact = None;
        for (g, name) in space::SGROUPS {
            let idx: Vec<usize> = (0..spots.len()).filter(|&i| spots[i].group == g).collect();
            if idx.is_empty() {
                continue;
            }
            let total: u64 = idx.iter().map(|&i| spots[i].size).sum();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(crate::i18n::tr(name)).family(bold()).color(p.text));
                ui.label(RichText::new(gb(total)).color(p.muted));
            });
            card(ui, p, |ui| {
                for &i in &idx {
                    let s = &mut spots[i];
                    ui.horizontal(|ui| {
                        if g == SGroup::Wsl {
                            ui.label(RichText::new(&s.label).color(p.text));
                        } else {
                            changed |= widgets::check(ui, &mut s.marked, crate::i18n::tr(&s.label)).changed();
                        }
                        ui.with_layout(widgets::back(Align::Center), |ui| {
                            ui.label(RichText::new(gb(s.size)).color(p.text));
                            if g == SGroup::Wsl && busy.is_none() && widgets::secondary(ui, p, "Compactar", true) {
                                compact = Some(i);
                            }
                            if let Some(a) = s.age {
                                ui.label(RichText::new(crate::i18n::tr(format!("mexida há {a} dias"))).size(12.0).color(p.muted));
                            }
                            let path = if g == SGroup::Wsl || s.path.as_os_str().is_empty() { String::new() } else { s.path.display().to_string() };
                            ui.add(egui::Label::new(RichText::new(path).size(12.0).color(p.muted)).truncate());
                        });
                    });
                }
                if g == SGroup::Wsl {
                    hint(ui, p, "O disco do WSL só cresce. Compactar fecha o WSL e devolve ao Windows o espaço que ele não usa mais.");
                }
            });
        }
        if changed {
            self.space.lock().unwrap().spots = Some(spots.clone());
        }
        let marked: Vec<&Spot> = spots.iter().filter(|s| s.marked).collect();
        let sum: u64 = marked.iter().map(|s| s.size).sum();
        ui.add_space(10.0);
        if busy.is_none() && widgets::primary(ui, p, &crate::i18n::tr(format!("Apagar marcados ({})", gb(sum))), !marked.is_empty()) {
            crate::picker::confirm("otim_apagar", &crate::i18n::tr(format!("Apagar {} itens ({})? Não dá para desfazer.", marked.len(), gb(sum))));
        }
        if crate::picker::confirmed("otim_apagar") {
            self.start_space_clean(ui.ctx(), spots.clone());
        }
        if let Some(i) = compact {
            crate::picker::confirm("otim_compactar", &crate::i18n::tr(format!("Compactar o disco de {}? O WSL vai ser fechado.", spots[i].label)));
            self.space.lock().unwrap().result = None;
            self.pending_compact = Some(i);
        }
        if crate::picker::confirmed("otim_compactar") {
            if let Some(i) = self.pending_compact.take() {
                self.start_compact(ui.ctx(), spots[i].clone());
            }
        }
    }

    fn start_space_scan(&mut self, ctx: &egui::Context) {
        let st = self.space.clone();
        let folders = self.cfg.folders.clone();
        let ctx = ctx.clone();
        {
            let mut s = st.lock().unwrap();
            s.busy = Some(crate::i18n::tr("Procurando…"));
            s.result = None;
        }
        std::thread::spawn(move || {
            let prog = |t: String| st.lock().unwrap().busy = Some(t);
            let spots = space::scan(&folders, &prog);
            let mut s = st.lock().unwrap();
            s.spots = Some(spots);
            s.busy = None;
            ctx.request_repaint();
        });
    }

    fn start_space_clean(&mut self, ctx: &egui::Context, spots: Vec<Spot>) {
        let st = self.space.clone();
        let folders = self.cfg.folders.clone();
        let ctx = ctx.clone();
        st.lock().unwrap().busy = Some(crate::i18n::tr("Apagando…"));
        std::thread::spawn(move || {
            let prog = |t: String| st.lock().unwrap().busy = Some(t);
            let (freed, errors) = space::clean(&spots, &prog);
            let spots = space::scan(&folders, &prog);
            let mut s = st.lock().unwrap();
            s.result = Some(if errors.is_empty() { crate::i18n::tr(format!("Liberou {}", gb(freed))) } else { crate::i18n::tr(format!("Liberou {} ({} itens em uso ficaram)", gb(freed), errors.len())) });
            s.spots = Some(spots);
            s.busy = None;
            ctx.request_repaint();
        });
    }

    fn start_compact(&mut self, ctx: &egui::Context, spot: Spot) {
        let st = self.space.clone();
        let ctx = ctx.clone();
        st.lock().unwrap().busy = Some(crate::i18n::tr("Compactando o disco do WSL (pode levar minutos)…"));
        std::thread::spawn(move || {
            let r = space::compact_wsl(&spot.label, &spot.path);
            let mut s = st.lock().unwrap();
            s.result = Some(match r {
                Ok(after) => {
                    if let Some(x) = s.spots.as_mut().and_then(|v| v.iter_mut().find(|x| x.path == spot.path)) {
                        x.size = after;
                    }
                    crate::i18n::tr(format!("Liberou {}", gb(spot.size.saturating_sub(after))))
                }
                Err(e) => e,
            });
            s.busy = None;
            ctx.request_repaint();
        });
    }

    // ------------------------------------------------------------ Clean Windows

    fn start_clean_scan(&mut self, ctx: &egui::Context, mark_reverted: bool) {
        let st = self.clean.clone();
        let reverted = self.reverted.clone();
        let ctx = ctx.clone();
        st.lock().unwrap().busy = Some("Verificando…");
        std::thread::spawn(move || {
            let mut items = cleanwin::scan();
            if mark_reverted {
                let r = reverted.lock().unwrap().clone();
                for i in items.iter_mut() {
                    i.marked = r.contains(&i.id) || (i.marked && !i.ours);
                }
            }
            let mut s = st.lock().unwrap();
            s.items = Some(items);
            s.has_backup = cleanwin::has_backup();
            s.busy = None;
            ctx.request_repaint();
        });
    }

    fn clean_ui(&mut self, ui: &mut Ui, p: &Palette) {
        let (busy, log, has_backup) = {
            let s = self.clean.lock().unwrap();
            (s.busy, s.log.clone(), s.has_backup)
        };
        hint(ui, p, "Desliga o que quase ninguém usa. Tudo volta em \"Restaurar tudo\", e um ponto de restauração do Windows é criado antes.");
        if let Some(b) = busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(crate::i18n::tr(b)).color(p.muted));
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        for (ok, t) in &log {
            ui.horizontal(|ui| {
                ui.add(crate::ico::img_c(if *ok { "ok" } else { "erro" }, 14.0, if *ok { p.ok } else { p.accent }));
                ui.label(RichText::new(t).size(13.0).color(p.text));
            });
        }
        let Some(mut items) = self.clean.lock().unwrap().items.clone() else { return };
        let mut changed = false;
        for (g, name) in cleanwin::GROUPS {
            let idx: Vec<usize> = (0..items.len()).filter(|&i| items[i].group == g).collect();
            if idx.is_empty() {
                continue;
            }
            ui.add_space(10.0);
            ui.label(RichText::new(crate::i18n::tr(name)).family(bold()).color(p.text));
            ui.add_space(2.0);
            card(ui, p, |ui| {
                for &i in &idx {
                    changed |= clean_row(ui, p, &mut items[i]);
                }
                if g == Group::Services {
                    ui.add_space(4.0);
                    let names: Vec<String> = cleanwin::PROTECTED.iter().map(|s| crate::i18n::tr(s)).collect();
                    hint(ui, p, &crate::i18n::tr(format!("Nunca mexe em: {}.", names.join(", "))));
                }
                if g == Group::Startup {
                    hint(ui, p, "O programa continua instalado; só deixa de abrir sozinho.");
                }
            });
        }
        if changed {
            self.clean.lock().unwrap().items = Some(items.clone());
        }
        let todo = items.iter().filter(|i| i.marked && !i.off).count();
        let ram: u64 = items.iter().filter(|i| i.marked && !i.off).map(|i| i.ram).sum();
        ui.add_space(12.0);
        ui.horizontal_wrapped(|ui| {
            let label = if ram > 0 { crate::i18n::tr(format!("Aplicar ({} itens, ≈ {} de RAM)", todo, mb(ram))) } else { crate::i18n::tr(format!("Aplicar ({} itens)", todo)) };
            if widgets::primary(ui, p, &label, busy.is_none() && todo > 0) {
                let st = self.clean.clone();
                let ctx = ui.ctx().clone();
                st.lock().unwrap().busy = Some("Aplicando…");
                std::thread::spawn(move || {
                    let log = cleanwin::apply(&items);
                    let fresh = cleanwin::scan();
                    let mut s = st.lock().unwrap();
                    s.log = log;
                    s.items = Some(fresh);
                    s.has_backup = cleanwin::has_backup();
                    s.busy = None;
                    ctx.request_repaint();
                });
                self.reverted.lock().unwrap().clear();
            }
            if has_backup && widgets::secondary(ui, p, "Restaurar tudo", busy.is_none()) {
                crate::picker::confirm("otim_restaurar", "Voltar tudo o que o Clean Windows desligou?");
            }
            if busy.is_none() && widgets::secondary(ui, p, "Verificar de novo", true) {
                self.clean.lock().unwrap().log.clear();
                self.start_clean_scan(ui.ctx(), false);
            }
        });
        if crate::picker::confirmed("otim_restaurar") {
            let st = self.clean.clone();
            let ctx = ui.ctx().clone();
            st.lock().unwrap().busy = Some("Restaurando…");
            std::thread::spawn(move || {
                let log = cleanwin::restore_all();
                let fresh = cleanwin::scan();
                let mut s = st.lock().unwrap();
                s.log = log;
                s.items = Some(fresh);
                s.has_backup = cleanwin::has_backup();
                s.busy = None;
                ctx.request_repaint();
            });
        }
    }
}

/// Processos do sistema que não fazem sentido fechar nem priorizar.
const SYSTEM: [&str; 24] = [
    "system", "registry", "smss", "csrss", "wininit", "winlogon", "services", "lsass", "svchost", "fontdrvhost", "dwm", "memory compression", "conhost", "sihost",
    "ctfmon", "explorer", "runtimebroker", "searchhost", "startmenuexperiencehost", "textinputhost", "audiodg", "spoolsv", "dllhost", "conver",
];

fn clean_row(ui: &mut Ui, p: &Palette, it: &mut Item) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        if it.off {
            let mut on = false;
            widgets::check_enabled(ui, false, &mut on, crate::i18n::tr(&it.label));
        } else {
            changed = widgets::check(ui, &mut it.marked, crate::i18n::tr(&it.label)).changed();
        }
        widgets::info(ui, p, it.what);
        ui.with_layout(widgets::back(Align::Center), |ui| {
            if it.ram > 0 && !it.off {
                ui.label(RichText::new(mb(it.ram)).color(p.text));
            }
            let (text, color) = if it.off && it.ours {
                (crate::i18n::tr("desligado pelo Conver"), p.ok)
            } else if it.off {
                (crate::i18n::tr("já desligado"), p.muted)
            } else if let Some(u) = it.used {
                (crate::i18n::tr(u), p.muted)
            } else if it.level == Level::Safe {
                (crate::i18n::tr("seguro"), p.muted)
            } else {
                (crate::i18n::tr("depende do uso"), p.muted)
            };
            ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).truncate());
        });
    });
    changed
}

/// Editor da lista de programas (fechar ou prioridade): etiquetas com × e "+ Adicionar".
fn names_editor(ui: &mut Ui, p: &Palette, list: &mut Vec<String>, picking: &mut Option<bool>, boost: bool, filter: &mut String) -> bool {
    let mut changed = false;
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let mut remove = None;
        for (i, n) in list.iter().enumerate() {
            egui::Frame::default().fill(p.input).corner_radius(4).inner_margin(egui::Margin::symmetric(8, 3)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new(n.trim_end_matches(".exe")).color(p.text));
                    if crate::ico::button(ui, "fechar", "Tirar", true) {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            list.remove(i);
            changed = true;
        }
        if widgets::secondary(ui, p, "+ Adicionar", true) {
            *picking = Some(boost);
            filter.clear();
        }
    });
    changed
}

/// As cinco medidas do monitor: nome, valor, detalhe, porcentagem (para a cor) e como ler do histórico.
#[allow(clippy::type_complexity)]
fn tiles(t: &Totals) -> Vec<(&'static str, String, String, Option<f32>, fn(&Totals) -> f32)> {
    vec![
        ("RAM", format!("{:.0}%", t.ram_pct()), crate::i18n::tr(format!("{} de {}", gb(t.ram_used), gb(t.ram_total))), Some(t.ram_pct()), Totals::ram_pct),
        ("VRAM", format!("{:.0}%", t.vram_pct()), crate::i18n::tr(format!("{} de {}", gb(t.vram_used), gb(t.vram_total))), Some(t.vram_pct()), Totals::vram_pct),
        ("CPU", format!("{:.0}%", t.cpu), String::new(), Some(t.cpu), |t| t.cpu),
        ("GPU", format!("{:.0}%", t.gpu), String::new(), Some(t.gpu), |t| t.gpu),
        ("Disco", format!("{:.0}%", t.disk), crate::i18n::tr("o mais ocupado"), Some(t.disk), |t| t.disk),
    ]
}

/// Cor pela carga: normal, perto do limite, no limite.
fn load_color(p: &Palette, pct: f32) -> Color32 {
    if pct >= 90.0 {
        p.action
    } else if pct >= 75.0 {
        Color32::from_rgb(0xD9, 0x9A, 0x2B)
    } else {
        p.ok
    }
}

fn tile(ui: &mut Ui, p: &Palette, label: &str, value: &str, sub: &str, pct: Option<f32>, spark: &[f32]) {
    egui::Frame::default().fill(p.card).stroke(Stroke::new(1.0f32, p.border)).corner_radius(6).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
        ui.set_width(150.0);
        ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(RichText::new(crate::i18n::tr(label)).size(12.0).color(p.muted));
        ui.label(RichText::new(value).family(bold()).size(22.0).color(pct.map_or(p.text, |v| if v >= 75.0 { load_color(p, v) } else { p.text })));
        ui.label(RichText::new(if sub.is_empty() { " " } else { sub }).size(12.0).color(p.muted));
        if !spark.is_empty() {
            let (r, _) = ui.allocate_exact_size(vec2(150.0, 26.0), Sense::hover());
            line(&ui.painter_at(r), r, spark, 100.0, pct.map_or(p.muted, |v| load_color(p, v)));
        }
        });
    });
}

/// Linha de um gráfico (valores de 0 a `max`, espalhados na largura).
fn line(painter: &egui::Painter, r: Rect, v: &[f32], max: f32, color: Color32) {
    if v.len() < 2 {
        return;
    }
    // muitas amostras: uma por pixel (o maior do trecho, para os picos não sumirem)
    let w = r.width().max(1.0) as usize;
    let pts: Vec<f32> = if v.len() > w { (0..w).map(|i| v[i * v.len() / w..((i + 1) * v.len() / w).max(i * v.len() / w + 1)].iter().copied().fold(0.0, f32::max)).collect() } else { v.to_vec() };
    let n = pts.len() as f32 - 1.0;
    let points: Vec<egui::Pos2> = pts.iter().enumerate().map(|(i, y)| egui::pos2(r.left() + r.width() * i as f32 / n, r.bottom() - r.height() * (y / max).clamp(0.0, 1.0))).collect();
    painter.add(egui::Shape::line(points, Stroke::new(1.5f32, color)));
}

fn proc_table(ui: &mut Ui, p: &Palette, rows: &[(String, u32, u64, u64, f32, f32)]) {
    if rows.is_empty() {
        ui.label(RichText::new(crate::i18n::tr("Medindo…")).color(p.muted));
        return;
    }
    let cols = [90.0, 90.0, 60.0, 60.0];
    let gap = ui.spacing().item_spacing.x;
    let name_w = (ui.available_width() - cols.iter().sum::<f32>() - gap * 4.0).max(120.0);
    let cell = |ui: &mut Ui, w: f32, first: bool, text: RichText| {
        ui.allocate_ui_with_layout(vec2(w, 20.0), if first { widgets::fwd(Align::Center) } else { widgets::back(Align::Center) }, |ui| {
            ui.set_min_width(w);
            ui.add(egui::Label::new(text).truncate());
        });
    };
    ui.horizontal(|ui| {
        cell(ui, name_w, true, RichText::new(crate::i18n::tr("Programa")).size(12.0).color(p.muted));
        for (t, w) in ["RAM", "VRAM", "CPU", "GPU"].iter().zip(cols) {
            cell(ui, w, false, RichText::new(*t).size(12.0).color(p.muted));
        }
    });
    for (name, count, ram, vram, cpu, gpu) in rows {
        ui.horizontal(|ui| {
            let name = if *count > 1 { format!("{name} ({count})") } else { name.clone() };
            cell(ui, name_w, true, RichText::new(name).color(p.text));
            let cells = [mb(*ram), if *vram > 0 { mb(*vram) } else { "–".into() }, format!("{cpu:.0}%"), format!("{gpu:.0}%")];
            for (t, w) in cells.iter().zip(cols) {
                cell(ui, w, false, RichText::new(t).color(p.text));
            }
        });
    }
}

// ------------------------------------------------------------ mini monitor

fn mini_ui(ctx: &egui::Context, mini: &Arc<Mutex<Mini>>) {
    sysmon::want(false);
    ctx.request_repaint_after(std::time::Duration::from_millis(1000));
    let p = mini.lock().unwrap().pal;
    if ctx.input(|i| i.viewport().close_requested()) {
        mini.lock().unwrap().open = false;
        return;
    }
    let t = sysmon::now();
    egui::CentralPanel::default().frame(egui::Frame::default().fill(p.card).stroke(Stroke::new(1.0f32, p.border)).inner_margin(egui::Margin::symmetric(10, 6))).show(ctx, |ui| {
        // arrastar em qualquer lugar move a janela
        let all = ui.max_rect();
        let drag = ui.interact(all, egui::Id::new("mini_arrastar"), Sense::drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if drag.drag_stopped() || ctx.input(|i| i.pointer.any_released()) {
            if let Some(r) = ctx.input(|i| i.viewport().outer_rect) {
                let mut m = mini.lock().unwrap();
                m.pos = Some([r.min.x, r.min.y]);
                m.moved = true;
            }
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            match sysmon::recording() {
                Some(secs) => {
                    let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 4.0, p.action);
                    ui.label(RichText::new(clock(secs)).size(12.0).color(p.text));
                }
                None => {
                    ui.label(RichText::new("Conver").size(12.0).family(bold()).color(p.muted));
                }
            }
            ui.with_layout(widgets::back(Align::Center), |ui| {
                if crate::ico::button(ui, "fechar", "Fechar", true) {
                    mini.lock().unwrap().open = false;
                }
                let rec = sysmon::recording().is_some();
                if crate::ico::button(ui, if rec { "pausar" } else { "gravar" }, if rec { "Parar e salvar" } else { "Gravar sessão" }, true) {
                    if rec {
                        sysmon::stop_recording();
                    } else {
                        sysmon::start_recording();
                    }
                }
            });
        });
        for (label, value, sub, pct, _) in tiles(&t) {
            let pct = pct.unwrap_or(0.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 25.0), Sense::hover());
            let painter = ui.painter();
            let text = if sub.is_empty() || label == "Disco" { value.clone() } else { sub.clone() };
            painter.text(egui::pos2(r.left(), r.top() + 1.0), egui::Align2::LEFT_TOP, crate::i18n::tr(label), egui::FontId::proportional(12.0), p.muted);
            painter.text(egui::pos2(r.right(), r.top() + 1.0), egui::Align2::RIGHT_TOP, text, egui::FontId::proportional(12.0), p.text);
            let bar = Rect::from_min_size(egui::pos2(r.left(), r.top() + 18.0), vec2(r.width(), 3.0));
            painter.rect_filled(bar, 1, p.border);
            painter.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * (pct / 100.0).clamp(0.0, 1.0), 3.0)), 1, load_color(&p, pct));
        }
        if t.swapping() {
            ui.label(RichText::new(crate::i18n::tr("RAM cheia: usando o disco")).size(11.5).color(p.action));
        }
    });
}

// ------------------------------------------------------------ números

// i18n: fora
fn gb(b: u64) -> String {
    let g = b as f64 / 1_073_741_824.0;
    if g >= 10.0 { format!("{g:.0} GB") } else if g >= 1.0 { format!("{g:.1} GB").replace('.', ",") } else { mb(b) }
}

fn mb(b: u64) -> String {
    let m = b as f64 / 1_048_576.0;
    if m >= 1024.0 { gb(b) } else { format!("{m:.0} MB") }
}

fn clock(secs: f32) -> String {
    let s = secs as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{:02}:{:02}", s / 60, s % 60) }
}
// i18n: dentro

/// Unidades fixas: letra, livre e total.
fn drives() -> Vec<(String, u64, u64)> {
    #[allow(unused_mut)]
    let mut v = Vec::new();
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
        // SAFETY: consultas simples; as cadeias vivem durante cada chamada.
        let mask = unsafe { GetLogicalDrives() };
        for i in 0..26 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let root = format!("{}:\\", (b'A' + i as u8) as char);
            let h = windows::core::HSTRING::from(root.as_str());
            if unsafe { GetDriveTypeW(&h) } != 3 {
                continue; // só discos fixos
            }
            let (mut free, mut total) = (0u64, 0u64);
            if unsafe { GetDiskFreeSpaceExW(&h, Some(&mut free), Some(&mut total), None) }.is_ok() {
                v.push((root.trim_end_matches('\\').to_string(), free, total));
            }
        }
    }
    v
}
