//! Editor de vídeo usado de verdade: a tela roda num egui sem janela, com o mouse e o teclado simulados.

use super::*;

const W: f32 = 1600.0;
const H: f32 = 900.0;

struct Rig {
    ctx: egui::Context,
    v: VideoPage,
    time: f64,
    p: Palette,
    mods: egui::Modifiers,
}

fn sample(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join("conver_teste_video");
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join(name);
    if !f.is_file() {
        // um quadrado vermelho no meio de um fundo azul
        let st = crate::tools::command(&crate::tools::find_tool("ffmpeg").unwrap())
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "color=c=blue:s=640x360:r=30:d=10,drawbox=x=280:y=140:w=80:h=80:color=red:t=fill"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440:d=10", "-c:v", "libx264", "-preset", "ultrafast", "-g", "30", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"])
            .arg(&f)
            .status()
            .unwrap();
        assert!(st.success());
    }
    f
}

impl Rig {
    /// Três clipes: 0–4, 4–7 e 7–10 s.
    fn new() -> Rig {
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let p = crate::ui2::palette(true);
        crate::theme::apply(&ctx, &p);
        let mut v = VideoPage { recovery: Some(false), ..VideoPage::default() };
        v.open(vec![sample("quadro.mp4")]);
        v.p.split(4.0);
        v.p.split(7.0);
        v.hist.clear();
        let mut r = Rig { ctx, v, time: 0.0, p, mods: Default::default() };
        r.step(vec![]);
        r.step(vec![]);
        r
    }

    fn step(&mut self, events: Vec<egui::Event>) {
        self.time += 0.05;
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(W, H))), time: Some(self.time), events, focused: true, modifiers: self.mods, ..Default::default() };
        let (v, p) = (&mut self.v, &self.p);
        // os salvamentos automáticos não tocam nos dados do usuário
        v.last_save = std::time::Instant::now();
        let _ = self.ctx.clone().run(input, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| v.ui(ui, p));
        });
    }

    fn button(&mut self, q: Pos2, b: egui::PointerButton, down: bool) {
        self.step(vec![egui::Event::PointerMoved(q), egui::Event::PointerButton { pos: q, button: b, pressed: down, modifiers: self.mods }]);
    }

    fn click(&mut self, q: Pos2) {
        self.time += 1.0; // não emendar com o clique anterior (dois cliques)
        self.step(vec![egui::Event::PointerMoved(q)]);
        self.button(q, egui::PointerButton::Primary, true);
        self.button(q, egui::PointerButton::Primary, false);
        self.step(vec![]);
    }

    fn drag(&mut self, a: Pos2, b: Pos2) {
        self.time += 1.0;
        self.step(vec![egui::Event::PointerMoved(a)]);
        self.button(a, egui::PointerButton::Primary, true);
        for i in 1..=20 {
            self.step(vec![egui::Event::PointerMoved(a + (b - a) * i as f32 / 20.0)]);
        }
        self.button(b, egui::PointerButton::Primary, false);
        self.step(vec![]);
    }

    fn key(&mut self, key: K) {
        for pressed in [true, false] {
            self.step(vec![egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: self.mods }]);
        }
    }

    fn key_with(&mut self, key: K, mods: egui::Modifiers) {
        self.mods = mods;
        self.key(key);
        self.mods = Default::default();
    }

    /// Canto de cima da linha do tempo.
    fn tl_top(&self) -> f32 {
        H - self.v.tl_h.min(self.v.tl_content_h)
    }
    fn x(&self, t: f64) -> f32 {
        34.0 + ((t - self.v.scroll) * self.v.pps) as f32
    }
    fn ruler(&self, t: f64) -> Pos2 {
        pos2(self.x(t), self.tl_top() + 36.0 + 8.0)
    }
    fn marks(&self, t: f64) -> Pos2 {
        pos2(self.x(t), self.tl_top() + 36.0 + 22.0 + 8.0)
    }
    /// Um ponto da faixa principal (`dy` a partir do topo dela).
    fn main(&self, t: f64, dy: f32) -> Pos2 {
        let lanes = self.v.p.items.iter().map(|i| i.lane + 1).max().unwrap_or(0).max(1) + 1;
        pos2(self.x(t), self.tl_top() + 36.0 + 22.0 + 16.0 + (lanes + self.fx_lanes()) as f32 * 26.0 + 2.0 + dy)
    }

    fn fx_lanes(&self) -> u32 {
        self.v.p.effects.iter().filter(|e| !e.kind.is_sound()).map(|e| e.lane + 1).max().unwrap_or(0).max(1)
    }
    /// Um ponto da faixa de efeitos de baixo.
    fn fx(&self, t: f64) -> Pos2 {
        self.main(t, -15.0)
    }

    /// O quadro do projeto na tela, como a prévia o desenha.
    fn frame(&self) -> Rect {
        let area = self.v.pv_area;
        let (pw, ph) = (self.v.p.width as f32, self.v.p.height as f32);
        let k = ((area.width() - 8.0) / pw).min((area.height() - 8.0) / ph);
        Rect::from_center_size(area.center(), vec2(pw * k, ph * k))
    }

    /// Espera a imagem da agulha chegar (o quadro é decodificado noutra thread).
    fn wait_frame(&mut self) {
        for _ in 0..400 {
            self.step(vec![]);
            let h = self.v.p.at(self.v.player.t).0.unwrap();
            if self.v.frames.contains_key(&self.v.p.main[self.v.p.run_start(h.index)].id) {
                self.step(vec![]);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        panic!("o quadro não chegou");
    }
}

#[test]
fn editor_click_selects_without_moving_needle() {
    let mut r = Rig::new();
    let q = r.ruler(2.0);
    r.click(q);
    assert!((r.v.player.t - 2.0).abs() < 0.04, "a régua leva a agulha: {}", r.v.player.t);
    let at = r.v.player.t;
    let q = r.main(5.5, 50.0);
    r.click(q);
    assert_eq!(r.v.sel, Sel::Clip(r.v.p.main[1].id));
    assert_eq!(r.v.player.t, at, "escolher um clipe não mexe na agulha");
    // a régua não tira a seleção
    let q = r.ruler(3.0);
    r.click(q);
    assert_eq!(r.v.sel, Sel::Clip(r.v.p.main[1].id));
    // o vazio move a agulha e tira a seleção
    let q = r.main(5.0, -12.0);
    r.click(q);
    assert_eq!(r.v.sel, Sel::Nada);
    assert!((r.v.player.t - 5.0).abs() < 0.04);
}

#[test]
fn editor_magnet() {
    let mut r = Rig::new();
    let near = r.ruler(4.0) + vec2(4.0, 0.0);
    r.click(near);
    assert_eq!(r.v.player.t, 4.0, "gruda no corte");
    r.key(K::N);
    assert!(!r.v.magnet);
    r.click(near);
    assert!(r.v.player.t > 4.0 && r.v.player.t < 4.2, "sem o ímã, para onde clicou: {}", r.v.player.t);
    let f = r.v.player.t * 30.0;
    assert!((f - f.round()).abs() < 1e-6, "num quadro inteiro");
}

#[test]
fn editor_trim_follows_the_mouse() {
    let mut r = Rig::new();
    // a ponta direita do primeiro clipe, pelo lado de dentro (antes pegava a do vizinho); poucos pixels já contam
    let (a, pps) = (r.main(4.0, 50.0) - vec2(3.0, 0.0), r.v.pps);
    r.drag(a, a - vec2(12.0, 0.0));
    assert_eq!(r.v.p.main[0].id, 1 + r.v.p.media[0].id, "o primeiro clipe");
    let want = 4.0 - 15.0 / pps;
    assert!((r.v.p.main[0].src_out - want).abs() < 3.5 / pps, "{} em vez de {want}", r.v.p.main[0].src_out);
    assert_eq!(r.v.p.main[1].src_in, 4.0, "o vizinho não muda");
}

#[test]
fn editor_cut_button_and_transition() {
    let mut r = Rig::new();
    let t = r.v.player.t;
    let q = r.main(4.0, 25.0);
    r.click(q);
    let id = r.v.p.main[1].id;
    assert_eq!(r.v.sel, Sel::Cut(id));
    assert_eq!(r.v.drawer, Some(Drawer::Transicoes));
    assert_eq!(r.v.player.t, t, "o botão não mexe na agulha");
    r.v.p.set_transition(1, Some(Transition { kind: TransKind::Zoom, dur: 0.5 }));
    r.step(vec![]);
    // estica pela ponta esquerda da faixa
    let s = r.v.p.starts()[1];
    assert!((s - 3.5).abs() < 1e-6);
    let a = r.main(s, 5.0) + vec2(3.0, 0.0);
    let b = a - vec2((0.5 * r.v.pps) as f32, 0.0);
    r.drag(a, b);
    let d = r.v.p.main[1].transition.unwrap().dur;
    assert!((d - 1.0).abs() < 0.03, "duração {d}");
    assert_eq!(r.v.p.main[1].src_in, 4.0, "não aparou o clipe");
    // Delete tira só a transição
    r.key(K::Delete);
    assert!(r.v.p.main.len() == 3 && r.v.p.main[1].transition.is_none());
}

#[test]
fn editor_markers_on_timeline() {
    let mut r = Rig::new();
    let q = r.ruler(6.0);
    r.click(q);
    r.key(K::M);
    assert_eq!(r.v.p.markers.len(), 1);
    let q = r.ruler(1.0);
    r.click(q);
    let m = r.marks(6.0);
    r.click(m);
    assert_eq!(r.v.player.t, r.v.p.markers[0].t, "clicar no marcador vai até ele");
    // dois cliques: renomear ali mesmo
    r.time += 1.0;
    for _ in 0..2 {
        r.button(m, egui::PointerButton::Primary, true);
        r.button(m, egui::PointerButton::Primary, false);
    }
    r.step(vec![]);
    r.step(vec![]);
    assert!(r.v.rename.is_some());
    r.step(vec![egui::Event::Text(" abertura".into())]);
    r.key(K::Enter);
    r.step(vec![]);
    assert!(r.v.rename.is_none());
    assert!(r.v.p.markers[0].name.contains("abertura"), "{}", r.v.p.markers[0].name);
    // botão direito escolhe o marcador, e Delete apaga
    r.button(m, egui::PointerButton::Secondary, true);
    r.button(m, egui::PointerButton::Secondary, false);
    assert!(matches!(r.v.menu_on, Sel::Marker(_)));
    r.key(K::Escape);
    r.click(m);
    r.key(K::Delete);
    assert!(r.v.p.markers.is_empty());
}

#[test]
fn editor_cut_before_and_after() {
    let mut r = Rig::new();
    let q = r.ruler(5.0);
    r.click(q);
    let t = r.v.player.t;
    r.key(K::Q);
    assert_eq!(r.v.p.main.len(), 3);
    assert!((r.v.p.main[1].src_in - t).abs() < 1e-6);
    assert!((r.v.player.t - 4.0).abs() < 1e-6, "a agulha fica no mesmo quadro: {}", r.v.player.t);
    assert!((r.v.p.duration() - (10.0 - (t - 4.0))).abs() < 0.1);
    let q = r.ruler(5.0);
    r.click(q);
    let len = r.v.player.t - 4.0;
    r.key(K::W);
    assert!((r.v.p.main[1].len() - len).abs() < 1e-6);
    assert_eq!(r.v.p.main.len(), 3);
    for _ in 0..2 {
        r.v.hist.undo(&mut r.v.p);
    }
    assert!((r.v.p.duration() - 10.0).abs() < 0.1, "dois passos desfazem tudo");
}

#[test]
fn editor_frame_on_preview() {
    let mut r = Rig::new();
    let q = r.ruler(5.0);
    r.click(q);
    r.wait_frame();
    let f = r.frame();
    let k = f.width() / 640.0;
    // sem escolher, arrastar não muda nada
    r.drag(f.center(), f.center() + vec2(60.0, 0.0));
    assert!(r.v.p.main.iter().all(|c| !c.free && c.keys.is_empty()));
    r.click(f.center());
    assert_eq!(r.v.sel, Sel::Clip(r.v.p.main[1].id));
    // um canto até a metade do caminho: metade do tamanho, em volta do meio
    r.drag(f.right_bottom(), f.center() + (f.right_bottom() - f.center()) / 2.0);
    let c = &r.v.p.main[1];
    let v = view_at(&c.keys, 0.5);
    assert!(c.free && (v.zoom - 0.5).abs() < 0.02, "{v:?}");
    let [x, y, w, _] = c.place((640.0, 360.0), (640, 360), v, c.fill);
    assert!((x + w / 2.0 - 320.0).abs() < 1.0 && y > 80.0);
    // mover 100 px do projeto para a direita
    r.drag(f.center(), f.center() + vec2(100.0 * k, 0.0));
    let c = &r.v.p.main[1];
    let [x2, ..] = c.place((640.0, 360.0), (640, 360), view_at(&c.keys, 0.5), c.fill);
    assert!((x2 - x - 100.0).abs() < 1.5, "andou {}", x2 - x);
    assert!(!c.animated() && c.keys.len() == 1, "sem o losango, vale no clipe todo");
    assert!(r.v.p.main[0].keys.is_empty() && r.v.p.main[2].keys.is_empty());
}

#[test]
fn editor_crop_with_mouse() {
    let mut r = Rig::new();
    let q = r.ruler(5.0);
    r.click(q);
    r.wait_frame();
    r.v.toggle_crop();
    r.step(vec![]);
    r.step(vec![]);
    let f = r.frame();
    let at = |x: f32, y: f32| pos2(f.min.x + x * f.width(), f.min.y + y * f.height());
    // qualquer ponto da borda esquerda, longe do meio
    r.drag(at(0.0, 0.2), at(0.2, 0.2));
    let c = r.v.p.main[1].crop;
    assert!((c[0] - 0.2).abs() < 0.01 && c[1..] == [0.0; 3], "{c:?}");
    // um canto
    r.drag(at(1.0, 1.0), at(0.8, 0.7));
    let c = r.v.p.main[1].crop;
    assert!((c[2] - 0.2).abs() < 0.01 && (c[3] - 0.3).abs() < 0.01, "{c:?}");
    // o meio move
    r.drag(at(0.5, 0.35), at(0.6, 0.35));
    let c = r.v.p.main[1].crop;
    assert!((c[0] - 0.3).abs() < 0.01 && (c[2] - 0.1).abs() < 0.01, "{c:?}");
    // fora do recorte: desenha outro
    r.drag(at(0.05, 0.1), at(0.25, 0.5));
    let c = r.v.p.main[1].crop;
    assert!((c[0] - 0.05).abs() < 0.01 && (c[1] - 0.1).abs() < 0.01 && (c[2] - 0.75).abs() < 0.01 && (c[3] - 0.5).abs() < 0.01, "{c:?}");
    assert!(r.v.cropping);
    r.key(K::Enter);
    assert!(!r.v.cropping, "Enter conclui");
    assert!(!r.v.p.main[1].free, "recortar não mexe na posição");
}

#[test]
fn editor_crop_math() {
    let p = pos2;
    // com proporção, todo arraste a mantém e não sai do quadro
    for r in [0.4f32, 1.0, 1.8] {
        for mode in [CROP_L, CROP_T, CROP_R, CROP_B, CROP_L | CROP_T, CROP_R | CROP_T, CROP_L | CROP_B, CROP_R | CROP_B, CROP_NEW] {
            for to in [p(0.1, 0.1), p(0.9, 0.3), p(-2.0, 0.5), p(0.4, 3.0), p(0.5, 0.5)] {
                let base = ratio_crop([0.2, 0.2, 0.3, 0.1], r);
                let c = drag_crop(base, mode, p(0.5, 0.5), to, Some(r));
                let (w, h) = (1.0 - c[0] - c[2], 1.0 - c[1] - c[3]);
                assert!(c.iter().all(|v| (-1e-4..=1.0).contains(v)) && w > 0.01 && h > 0.01, "{mode} {to:?}: {c:?}");
                assert!((w / h / r - 1.0).abs() < 0.02, "{mode} {to:?} {r}: {w}×{h}");
            }
        }
    }
    let c = drag_crop([0.2, 0.0, 0.0, 0.0], CROP_MOVE, p(0.5, 0.5), p(0.0, 0.5), None);
    assert!(c[0] == 0.0 && (c[2] - 0.2).abs() < 1e-5, "{c:?}");
}

#[test]
fn editor_keyframes_and_split() {
    let mut r = Rig::new();
    let c = &mut r.v.p.main[1];
    c.set_view(1.0, View { zoom: 1.5, x: 0.4, y: 0.5 });
    assert!(!c.animated());
    // dividir e aparar um enquadramento parado: continua parado, com o mesmo zoom
    r.v.p.split(5.0);
    assert!(r.v.p.main[1..3].iter().all(|c| !c.animated() && c.keys.len() == 1 && c.keys[0].zoom == 1.5));
    let id = r.v.p.main[1].id;
    r.v.p.trim_clip(id, true, 0.3, 10.0);
    assert_eq!(view_at(&r.v.p.main[1].keys, 0.0).zoom, 1.5);
    // o losango: um ponto, e mudar noutro tempo cria o segundo
    let c = &mut r.v.p.main[2];
    c.add_key(0.5, View { zoom: 1.0, x: 0.5, y: 0.5 });
    c.set_view(1.5, View { zoom: 2.0, x: 0.5, y: 0.5 });
    assert_eq!(c.keys.iter().map(|k| k.t).collect::<Vec<_>>(), [0.5, 1.5]);
    assert!((view_at(&c.keys, 1.0).zoom - 1.5).abs() < 1e-3);
    c.remove_key(0);
    c.remove_key(0);
    assert!(!c.animated() && view_at(&c.keys, 1.0).zoom == 2.0, "o último ponto vira o enquadramento parado");
}

/// O quadro posto à mão sai na exportação no mesmo lugar da prévia, parado e animado.
#[test]
fn editor_free_frame_exports_in_place() {
    let mut r = Rig::new();
    let p = &mut r.v.p;
    p.background = [0, 200, 0];
    for i in 0..2 {
        p.main[i].free = true;
    }
    p.main[0].set_view(0.0, View { zoom: 0.5, x: 0.2, y: 0.7 });
    p.main[1].add_key(0.0, View { zoom: 0.4, x: 0.0, y: 0.5 });
    p.main[1].add_key(2.0, View { zoom: 1.6, x: 0.6, y: 0.4 });
    p.main[1].keys[0].ease = Ease::Linear;
    let out = std::env::temp_dir().join("conver_teste_video").join("livre.mp4");
    let o = crate::vexport::Opts { out, quality: crate::vexport::Quality::Alta, kind: crate::vexport::OutKind::Video, range: None, gpu: false, height: None };
    let (_, f) = crate::vexport::export(p, &o, &|_| {}, &|| false).unwrap();
    for t in [1.0, 4.5, 5.0, 5.6, 6.5] {
        let img = crate::video::frame_at(&f, t, None).unwrap();
        let h = p.at(t).0.unwrap();
        let c = &p.main[h.index];
        let [x, y, w, hh] = c.place((640.0, 360.0), (640, 360), view_at(&c.keys, h.local), c.fill);
        // o centro do quadrado vermelho
        let (mut sx, mut sy, mut n) = (0.0f64, 0.0f64, 0.0f64);
        for (px, py, v) in img.enumerate_pixels() {
            if v.0[0] > 150 && v.0[1] < 90 && v.0[2] < 90 {
                (sx, sy, n) = (sx + px as f64 + 0.5, sy + py as f64 + 0.5, n + 1.0);
            }
        }
        assert!(n > 100.0, "em {t} s o quadrado sumiu");
        let (ex, ey) = (x + w / 2.0, y + hh / 2.0);
        println!("{t} s: quadrado em {:.1},{:.1}; na prévia {ex:.1},{ey:.1}; lado {:.1} e {:.1}", sx / n, sy / n, n.sqrt(), 80.0 * w / 640.0);
        assert!((sx / n - ex as f64).abs() < 3.0 && (sy / n - ey as f64).abs() < 3.0);
        assert!((n.sqrt() - (80.0 * w / 640.0) as f64).abs() < 4.0);
    }
    // fora do quadro: a cor do projeto
    let img = crate::video::frame_at(&f, 1.0, None).unwrap();
    let v = img.get_pixel(8, 8).0;
    assert!(v[1] > 150 && v[0] < 60 && v[2] < 60, "{v:?}");
}

/// Só mostrar os painéis não muda o projeto (nem cria passos para desfazer).
#[test]
fn editor_panels_do_not_change_anything() {
    let mut r = Rig::new();
    let c = &mut r.v.p.main[1];
    c.volume = 0.333;
    c.speed = 1.237;
    c.color.brightness = 0.1234;
    c.add_key(0.2, View { zoom: 1.2345, x: 0.412, y: 0.533 });
    c.add_key(1.1, View { zoom: 1.9, x: 0.6, y: 0.5 });
    r.v.sel = Sel::Clip(r.v.p.main[1].id);
    r.v.player.seek(4.7);
    let before = r.v.p.clone();
    for tab in [ClipTab::Video, ClipTab::Audio, ClipTab::Velocidade, ClipTab::Cor] {
        r.v.clip_tab = tab;
        for _ in 0..3 {
            r.step(vec![]);
        }
        let (a, b) = (&r.v.p.main[1], &before.main[1]);
        assert_eq!(a.keys, b.keys);
        assert!((a.speed - b.speed).abs() < 1e-9 && (a.volume - b.volume).abs() < 1e-6 && a.color == b.color, "{a:?}");
        assert!(!r.v.hist.can_undo());
    }
}

/// Cartões da gaveta Mídia: pôr no fim, arrastar para a linha do tempo e tirar do projeto.
#[test]
fn editor_media_cards() {
    let mut r = Rig::new();
    let id = r.v.p.media[0].id;
    let card = r.v.cards[&id];
    let ih = card.height() - 20.0;
    r.click(pos2(card.min.x + 16.0, card.min.y + ih - 16.0));
    assert_eq!(r.v.p.main.len(), 4, "+ põe no fim");
    // arrastar para o começo da faixa principal
    let to = r.main(0.1, 50.0);
    r.drag(card.center(), to);
    assert_eq!(r.v.p.main.len(), 5);
    assert!((r.v.p.main[0].len() - 10.0).abs() < 0.1, "entrou no começo");
    // a lixeira, no canto de cima
    r.click(pos2(card.max.x - 16.0, card.min.y + 16.0));
    assert!(r.v.p.media.is_empty() && r.v.p.main.is_empty());
    r.v.hist.undo(&mut r.v.p);
    assert!(r.v.p.media.len() == 1 && r.v.p.main.len() == 5, "Ctrl+Z traz de volta");
}

/// Efeitos pela gaveta, na faixa deles e apontados na prévia.
#[test]
fn editor_effects_track() {
    let mut r = Rig::new();
    r.v.drawer = Some(Drawer::Efeitos);
    r.v.player.seek(1.0);
    r.step(vec![]);
    r.step(vec![]);
    let before = r.v.p.main.clone();
    let card = r.v.fx_rects[&FxKind::ZoomRapido];
    r.click(card.center());
    assert_eq!(r.v.p.effects.len(), 1);
    r.v.player.pause();
    let e = r.v.p.effects[0].clone();
    assert!((e.start - 1.0).abs() < 1e-6 && r.v.sel == Sel::Fx(e.id), "{e:?}");
    // mover e esticar o bloco, sem mexer na agulha nem no vídeo
    r.v.magnet = false;
    r.v.player.seek(0.2);
    let (a, b) = (r.fx(1.7), r.fx(2.7));
    r.drag(a, b);
    let m = r.v.p.effects[0].clone();
    assert!((m.start - 2.0).abs() < 0.05 && (m.dur - e.dur).abs() < 1e-6, "{m:?}");
    let (a, b) = (r.fx(m.end()) - vec2(2.0, 0.0), r.fx(m.end() + 1.0));
    r.drag(a, b);
    let m = r.v.p.effects[0].clone();
    assert!((m.dur - e.dur - 1.0).abs() < 0.08, "{m:?}");
    assert!((r.v.player.t - 0.2).abs() < 1e-6 && r.v.p.main == before);
    // um clique na prévia escolhe o ponto do zoom (o que está embaixo do ponteiro, já com o zoom)
    r.v.player.seek(m.start + 1.0);
    r.wait_frame();
    let q = r.frame().lerp_inside(vec2(0.8, 0.3));
    let z = m.zoom_at(m.start + 1.0);
    r.click(q);
    let n = r.v.p.effects[0].clone();
    assert!((n.x - (0.5 + 0.3 / z)).abs() < 0.01 && (n.y - (0.5 - 0.2 / z)).abs() < 0.01, "{n:?}");
    assert!(r.v.sel == Sel::Fx(n.id), "o efeito continua escolhido");
    // dividir, apagar e desfazer
    r.key(K::S);
    assert_eq!(r.v.p.effects.len(), 2);
    r.key(K::Delete);
    assert_eq!(r.v.p.effects.len(), 1);
    r.v.hist.undo(&mut r.v.p);
    assert_eq!(r.v.p.effects.len(), 2);
    assert!(r.v.p.main == before);
}

/// Desenhar a área e a seta com o mouse.
#[test]
fn editor_effects_aim() {
    let mut r = Rig::new();
    let put = |r: &mut Rig, k: FxKind| {
        r.v.p.effects.clear();
        let mut e = Effect::new(k, 0.5);
        e.id = r.v.p.new_id();
        r.v.sel = Sel::Fx(e.id);
        r.v.p.effects.push(e);
        r.v.player.seek(2.0);
        r.step(vec![]);
    };
    put(&mut r, FxKind::Circulo);
    r.wait_frame();
    let at = |r: &Rig, x: f32, y: f32| r.frame().lerp_inside(vec2(x, y));
    // fora da área: desenha outra
    let (a, b) = (at(&r, 0.05, 0.1), at(&r, 0.25, 0.28));
    r.drag(a, b);
    let e = r.v.p.effects[0].clone();
    assert!((e.x - 0.15).abs() < 0.01 && (e.y - 0.19).abs() < 0.01 && (e.w - 0.2).abs() < 0.01 && (e.h - 0.18).abs() < 0.01, "{e:?}");
    // o canto de baixo à direita: o de cima à esquerda fica parado
    let (a, b) = (at(&r, 0.25, 0.28), at(&r, 0.45, 0.5));
    r.drag(a, b);
    let e = r.v.p.effects[0].clone();
    assert!((e.x - e.w / 2.0 - 0.05).abs() < 0.01 && (e.w - 0.4).abs() < 0.012 && (e.h - 0.4).abs() < 0.012, "{e:?}");
    // o meio move
    let (a, b) = (at(&r, 0.25, 0.3), at(&r, 0.55, 0.5));
    r.drag(a, b);
    let m = r.v.p.effects[0].clone();
    assert!((m.x - e.x - 0.3).abs() < 0.01 && (m.y - e.y - 0.2).abs() < 0.01 && m.w == e.w, "{m:?}");
    put(&mut r, FxKind::Seta);
    let (a, b) = (at(&r, 0.1, 0.9), at(&r, 0.3, 0.6));
    r.drag(a, b);
    let e = r.v.p.effects[0].clone();
    assert!((e.x - 0.3).abs() < 0.01 && (e.y - 0.6).abs() < 0.01 && (e.x + e.w - 0.1).abs() < 0.01, "a ponta onde soltou, a cauda onde começou: {e:?}");
    put(&mut r, FxKind::Lupa);
    let (a, b) = (at(&r, 0.1, 0.1), at(&r, 0.3, 0.2));
    r.drag(a, b);
    assert!(r.v.p.effects[0].h > 0.3, "a lupa continua redonda");
}

/// Só abrir a gaveta e os ajustes de cada efeito não muda nada.
#[test]
fn editor_effects_panels_are_passive() {
    let mut r = Rig::new();
    for k in FxKind::all() {
        let mut e = Effect::new(k, 0.5);
        (e.strength, e.ease_in, e.bpm) = (0.3337, 0.1234, 97.3);
        e.id = r.v.p.new_id();
        r.v.p.effects = vec![e];
        r.v.sel = Sel::Fx(r.v.p.effects[0].id);
        r.v.drawer = Some(Drawer::Efeitos);
        r.v.player.seek(1.0);
        let before = r.v.p.clone();
        for _ in 0..3 {
            r.step(vec![]);
        }
        let (a, b) = (&r.v.p.effects[0], &before.effects[0]);
        assert!((a.strength - b.strength).abs() < 1e-6 && (a.ease_in - b.ease_in).abs() < 1e-9 && (a.bpm - b.bpm).abs() < 1e-3, "{a:?}");
        assert!(!r.v.hist.can_undo());
    }
}

fn scene(w: u32, h: u32, second: bool) -> Frame {
    let mut f = Frame { w, h, rgba: sample_scene(w as usize, h as usize) };
    if second {
        Color { look: Look::Quente, brightness: -0.2, saturation: 0.4, ..Color::default() }.apply(&mut f.rgba);
        let n = w as usize * 4;
        for row in f.rgba.chunks_exact_mut(n) {
            let old = row.to_vec();
            for x in 0..w as usize {
                row[x * 4..x * 4 + 4].copy_from_slice(&old[n - x * 4 - 4..n - x * 4]);
            }
        }
    }
    f
}

/// Folhas com todos os efeitos e transições, em %TEMP%, para olhar. `CONVER_FX_A` e `_B`: duas imagens no lugar das cenas.
#[test]
fn vfx_sheets() {
    let load = |v: &str, second: bool| match std::env::var(v).ok().and_then(|f| image::open(f).ok()) {
        Some(i) => {
            let i = i.resize_to_fill(480, 270, image::imageops::FilterType::Triangle).to_rgba8();
            Frame { w: 480, h: 270, rgba: i.into_raw() }
        }
        None => scene(480, 270, second),
    };
    let (a, b) = (load("CONVER_FX_A", false), load("CONVER_FX_B", true));
    let save = |name: &str, cols: u32, list: Vec<Frame>| {
        let rows = (list.len() as u32).div_ceil(cols);
        let mut sheet = image::RgbaImage::new(cols * 484, rows * 274);
        for (i, f) in list.into_iter().enumerate() {
            let img = image::RgbaImage::from_raw(f.w, f.h, f.rgba).unwrap();
            image::imageops::replace(&mut sheet, &img, (i as u32 % cols * 484) as i64, (i as u32 / cols * 274) as i64);
        }
        sheet.save(std::env::temp_dir().join(name)).unwrap();
    };
    let mut fx = Vec::new();
    for k in FxKind::all().filter(|k| !k.is_sound()) {
        let mut e = Effect::new(k, 0.0);
        e.id = 3;
        let t = e.best_time();
        let on = vfx::apply(a.clone(), &vfx::active(std::slice::from_ref(&e), t), t);
        assert!(on.rgba != a.rgba, "{k:?} não muda nada");
        // no fim do bloco nada sobra
        assert!(vfx::active(std::slice::from_ref(&e), e.end()).is_empty());
        e.strength = 0.0;
        if !matches!(k.aim(), Aim::Area | Aim::Seta) {
            let off = vfx::apply(a.clone(), &[e], t);
            let d = off.rgba.iter().zip(&a.rgba).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
            assert!(d <= 3, "{k:?} com força 0 muda o quadro ({d})");
        }
        fx.push(on);
    }
    save("conver_efeitos.png", 4, fx);
    let mut tr = Vec::new();
    for k in TransKind::ALL {
        assert!(vfx::transition(k, &a, &b, 0.0).rgba == a.rgba && vfx::transition(k, &a, &b, 1.0).rgba == b.rgba, "{k:?}");
        for u in [0.2, 0.35, 0.5, 0.65, 0.8] {
            tr.push(vfx::transition(k, &a, &b, u));
        }
        // perto das pontas não há salto
        let near = vfx::transition(k, &a, &b, 0.02);
        let d: u64 = near.rgba.iter().zip(&a.rgba).map(|(x, y)| x.abs_diff(*y) as u64).sum::<u64>() / a.rgba.len() as u64;
        assert!(d < 6, "{k:?} começa com um salto ({d})");
    }
    save("conver_transicoes.png", 5, tr);
}

/// O que sai na exportação é o que o `vfx` desenha, no tempo certo, e o resto do vídeo não muda.
#[test]
fn editor_effects_export() {
    let mut r = Rig::new();
    let p = &mut r.v.p;
    p.set_transition(1, Some(Transition { kind: TransKind::Empurrar, dur: 1.0 }));
    let mut z = Effect::new(FxKind::ZoomRapido, 1.2);
    (z.id, z.strength, z.dur) = (p.new_id(), 1.0, 1.0);
    let mut bars = Effect::new(FxKind::BarrasCinema, 6.5);
    (bars.id, bars.strength) = (p.new_id(), 1.0);
    p.effects = vec![z.clone(), bars];
    let out = std::env::temp_dir().join("conver_teste_video").join("efeitos.mp4");
    let o = crate::vexport::Opts { out, quality: crate::vexport::Quality::Alta, kind: crate::vexport::OutKind::Video, range: None, gpu: false, height: None };
    let t0 = std::time::Instant::now();
    let (_, f) = crate::vexport::export(p, &o, &|_| {}, &|| false).unwrap();
    let dur = crate::video::probe(&f).duration.unwrap();
    println!("exportado em {:.1} s, {:.2} s de vídeo", t0.elapsed().as_secs_f64(), dur);
    assert!((dur - p.duration()).abs() < 0.1);
    let side = |t: f64| {
        let img = crate::video::frame_at(&f, t, None).unwrap();
        let red = img.pixels().filter(|v| v.0[0] > 150 && v.0[1] < 90 && v.0[2] < 90).count() as f64;
        (red.sqrt(), img)
    };
    let (plain, img) = side(0.5);
    assert!((plain - 80.0).abs() < 4.0, "{plain}");
    let blue = img.get_pixel(20, 200).0;
    let (zoomed, img) = side(1.7);
    assert!((zoomed - 160.0).abs() < 6.0, "com o zoom: {zoomed}");
    let same = img.get_pixel(20, 200).0;
    assert!(blue.iter().zip(same).all(|(a, b)| a.abs_diff(b) <= 4), "a cor não muda ao passar pelo efeito: {blue:?} {same:?}");
    assert!((side(2.5).0 - 80.0).abs() < 4.0, "depois do bloco volta ao normal");
    let (_, img) = side(8.0);
    assert!(img.get_pixel(320, 20).0[2] < 30 && img.get_pixel(320, 100).0[2] > 150, "as barras");
    // no meio do empurrão, metade de cada clipe: dois pedaços do quadrado, nas bordas
    let (_, img) = side(3.5);
    assert!(img.get_pixel(320, 180).0[0] < 120, "o quadrado saiu do meio");
    // um trecho no meio do efeito continua de onde estava
    let cut = p.slice(1.6, 2.6);
    let e = &cut.effects[0];
    assert!((e.zoom_at(0.1) - z.zoom_at(1.7)).abs() < 1e-5 && cut.effects.len() == 1);
}

/// Quanto cada efeito e transição demora por quadro, no tamanho da prévia tocando e em 1080p.
#[test]
#[ignore]
fn vfx_speed() {
    for (w, h) in [(998, 560), (1920, 1080)] {
        let (a, b) = (scene(w, h, false), scene(w, h, true));
        let mut line = Vec::new();
        for k in FxKind::all().filter(|k| !k.is_sound()) {
            let e = Effect::new(k, 0.0);
            let t = e.best_time();
            let i = std::time::Instant::now();
            for _ in 0..4 {
                std::hint::black_box(vfx::apply(a.clone(), std::slice::from_ref(&e), t));
            }
            line.push((i.elapsed().as_secs_f64() * 250.0, format!("{k:?}")));
        }
        for k in TransKind::ALL {
            let i = std::time::Instant::now();
            for _ in 0..4 {
                std::hint::black_box(vfx::transition(k, &a, &b, 0.48));
            }
            line.push((i.elapsed().as_secs_f64() * 250.0, format!("T:{k:?}")));
        }
        line.sort_by(|a, b| b.0.total_cmp(&a.0));
        println!("{w}x{h}: {}", line.iter().map(|(t, n)| format!("{n} {t:.1}")).collect::<Vec<_>>().join(", "));
    }
}

/// Os agentes usam os mesmos efeitos e transições pelo nome.
#[test]
fn editor_effects_compose() {
    let f = sample("quadro.mp4").display().to_string();
    for k in TransKind::ALL {
        let a = serde_json::json!({ "clips": [{ "file": f, "end": 3 }, { "file": f, "start": 4, "transition": { "type": k.id(), "duration": 0.5 } }] });
        assert_eq!(crate::vcompose::build(&a).unwrap().main[1].transition.unwrap().kind, k);
    }
    let list: Vec<_> = FxKind::all().map(|k| serde_json::json!({ "type": k.id(), "start": 1, "strength": 70, "x": 0.2 })).collect();
    let p = crate::vcompose::build(&serde_json::json!({ "clips": [{ "file": f }], "effects": list })).unwrap();
    assert_eq!(p.effects.iter().map(|e| e.kind).collect::<Vec<_>>(), FxKind::all().collect::<Vec<_>>());
    assert!(p.effects.iter().all(|e| (e.strength - 0.7).abs() < 1e-6 && e.x == 0.2));
    assert!(crate::vcompose::build(&serde_json::json!({ "clips": [{ "file": f }], "effects": [{ "type": "nada" }] })).is_err());
    assert_eq!(Project::from_json(&serde_json::to_string(&p).unwrap()).unwrap(), p);
}

/// Som mono de um arquivo, 48 kHz.
fn pcm(f: &Path) -> Vec<f32> {
    let out = crate::tools::command(&crate::tools::find_tool("ffmpeg").unwrap()).args(["-v", "error", "-i"]).arg(f).args(["-ac", "1", "-ar", "48000", "-f", "f32le", "-"]).output().unwrap();
    out.stdout.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect()
}

fn sound_of(p: &Project, name: &str, range: Option<(f64, f64)>) -> Vec<f32> {
    let out = std::env::temp_dir().join("conver_teste_video").join(name);
    let o = crate::vexport::Opts { out, quality: crate::vexport::Quality::Alta, kind: crate::vexport::OutKind::Audio, range, gpu: false, height: None };
    let (_, f) = crate::vexport::export(p, &o, &|_| {}, &|| false).unwrap();
    pcm(&f)
}

fn rms(v: &[f32], a: f64, b: f64) -> f64 {
    let (a, b) = ((a * 48000.0) as usize, ((b * 48000.0) as usize).min(v.len()));
    (v[a..b].iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / (b - a) as f64).sqrt()
}

/// Frequência de um tom, pelas passagens por zero.
fn pitch(v: &[f32], a: f64, b: f64) -> f64 {
    let s = &v[(a * 48000.0) as usize..(b * 48000.0) as usize];
    s.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64 / (b - a)
}

/// Efeitos de som: só mudam o trecho do bloco, sem buraco nas emendas, e a voz não mexe na música.
#[test]
fn editor_sound_effects() {
    let mut r = Rig::new();
    let p = &mut r.v.p;
    let plain = sound_of(p, "som_normal.m4a", None);
    let level = rms(&plain, 1.0, 1.9);
    let put = |p: &mut Project, k: FxKind, a: f64, dur: f64| {
        let mut e = Effect::new(k, a);
        (e.id, e.dur, e.lane) = (p.new_id(), dur, p.free_fx_lane(a, dur, true));
        p.effects.push(e);
    };
    for k in FxKind::all().filter(|k| k.is_sound()) {
        p.effects.clear();
        // por cima do corte em 4 s
        put(p, k, 3.0, 2.0);
        let v = sound_of(p, "som_fx.m4a", None);
        assert!((v.len() as f64 - plain.len() as f64).abs() < 4800.0, "{k:?}: {} e {}", v.len(), plain.len());
        for (a, b) in [(1.0, 2.9), (5.1 + p.effects[0].tail(), 9.8)] {
            assert!((rms(&v, a, b) / level - 1.0).abs() < 0.05, "{k:?} mexeu fora do bloco: {}", rms(&v, a, b) / level);
            assert!((pitch(&v, a, b) - 440.0).abs() < 3.0);
        }
        // nas emendas não some nem dobra
        for t in [2.97, 5.0] {
            let q = rms(&v, t, t + 0.02) / level;
            assert!(q > 0.1 && q < 2.5, "{k:?} em {t}: {q}");
        }
        println!("{k:?}: nível {:.2}, tom {:.0} Hz", rms(&v, 3.3, 4.7) / level, pitch(&v, 3.3, 4.7));
        match k {
            FxKind::VozGrave => assert!((pitch(&v, 3.4, 4.0) - 440.0 * (-5f64 / 12.0).exp2()).abs() < 12.0),
            FxKind::VozFina => assert!((pitch(&v, 3.4, 4.0) - 440.0 * (5.5f64 / 12.0).exp2()).abs() < 15.0),
            _ => {}
        }
    }
    // o eco continua depois que o som acaba (o clipe tem fim em 10 s)
    p.effects.clear();
    put(p, FxKind::Caverna, 6.0, 2.0);
    let mid = p.slice(7.0, 10.0);
    assert!((mid.effects[0].start + 1.0).abs() < 1e-6, "o trecho começa no meio do bloco");
    assert!(sound_of(&mid, "som_trecho.m4a", None).len() > 48000 * 2);
    // a música fica de fora do efeito de voz, e entra no de todo o som
    p.effects.clear();
    for c in &mut p.main {
        c.mute = true;
    }
    let (media, id) = (p.media[0].id, p.new_id());
    p.audio.push(AudioClip { id, lane: 0, media, start: 0.0, src_in: 0.0, src_out: 9.0, volume: 1.0, fade_in: 0.0, fade_out: 0.0, duck: false });
    put(p, FxKind::VozGrave, 3.0, 2.0);
    assert!((pitch(&sound_of(p, "som_musica.m4a", None), 3.4, 4.6) - 440.0).abs() < 3.0);
    p.effects[0].alt = true;
    assert!(pitch(&sound_of(p, "som_musica.m4a", None), 3.4, 4.6) < 350.0);
    // a prévia também aceita começar em qualquer ponto
    for t in [0.0, 3.5, 4.99, 5.5] {
        let n = listen(p, t);
        assert!((n.len() as f64 / 192000.0 - (p.duration() - t)).abs() < 0.1, "{t}: {}", n.len());
    }
}

/// Pela gaveta Som: entra na faixa de baixo, separada da de vídeo.
#[test]
fn editor_sound_track() {
    let mut r = Rig::new();
    r.v.drawer = Some(Drawer::Efeitos);
    r.v.fx_sound = true;
    r.v.player.seek(1.0);
    r.step(vec![]);
    r.step(vec![]);
    let q = r.v.fx_rects[&FxKind::Robo].center();
    r.click(q);
    r.v.player.pause();
    let e = r.v.p.effects[0].clone();
    assert!(e.kind == FxKind::Robo && !e.alt && e.lane == 0 && (e.start - 1.0).abs() < 1e-6, "{e:?}");
    // um de vídeo no mesmo lugar não disputa a faixa
    r.v.add_fx(FxKind::Vinheta, 1.0);
    r.v.player.pause();
    assert_eq!(r.v.p.effects[1].lane, 0);
    r.v.magnet = false;
    r.step(vec![]);
    // arrastar o bloco na faixa de som
    let (a, b) = (r.main(2.0, 76.0 + 4.0 + 11.0), r.main(3.0, 76.0 + 4.0 + 11.0));
    r.drag(a, b);
    assert!((r.v.p.effects[0].start - 2.0).abs() < 0.05, "{:?}", r.v.p.effects[0]);
    assert!((r.v.p.effects[1].start - 1.0).abs() < 1e-6);
    r.key(K::Delete);
    assert!(r.v.p.effects.len() == 1 && r.v.p.effects[0].kind == FxKind::Vinheta);
}

/// Amostras para ouvir: `CONVER_SOM=<vídeo com voz>` gera um .mp3 de cada efeito em %TEMP%\conver_sons.
#[test]
#[ignore]
fn sound_samples() {
    let Some(src) = std::env::var_os("CONVER_SOM").map(PathBuf::from) else { return };
    let dir = std::env::temp_dir().join("conver_sons");
    std::fs::create_dir_all(&dir).unwrap();
    let mut p = Project::new(1280, 720, 30.0);
    let id = p.add_media(vmedia::probe(&src).unwrap());
    p.insert_clip(id, 0, Some((0.0, 8.0)), 5.0);
    let o = |n: &str| crate::vexport::Opts { out: dir.join(n), quality: crate::vexport::Quality::Alta, kind: crate::vexport::OutKind::Audio, range: None, gpu: false, height: None };
    let voice = |v: &[f32]| (rms(v, 2.1, 5.9), v.iter().fold(0f32, |m, x| m.max(x.abs())));
    let (_, f) = crate::vexport::export(&p, &o("0 normal.mp3"), &|_| {}, &|| false).unwrap();
    let base = voice(&pcm(&f)).0;
    for k in FxKind::all().filter(|k| k.is_sound()) {
        let mut e = Effect::new(k, 2.0);
        e.id = 9;
        p.effects = vec![e];
        let t = std::time::Instant::now();
        let (_, f) = crate::vexport::export(&p, &o(&format!("{}.mp3", k.label())), &|_| {}, &|| false).unwrap();
        let (l, peak) = voice(&pcm(&f));
        println!("{:<16} nível {:+.1} dB, pico {peak:.2}, {:.1} s", k.label(), 20.0 * (l / base).log10(), t.elapsed().as_secs_f64());
    }
}

/// Todo ajuste de todo efeito de vídeo muda a imagem, volta ao padrão e sobrevive ao arquivo do projeto.
#[test]
fn vfx_adjustments() {
    let a = scene(480, 270, false);
    let mut shots = Vec::new();
    let mut idle = Vec::new();
    for k in FxKind::all().filter(|k| !k.is_sound()) {
        let mut ids: Vec<&str> = k.all_params().map(|q| q.id).collect();
        ids.sort();
        let n = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), n, "{k:?}: ajuste repetido");
        for q in k.all_params() {
            let mut e = Effect::new(k, 0.0);
            (e.id, e.strength) = (3, 0.7);
            (e.ease_in, e.ease_out) = (0.3, 0.3);
            // alguns só valem junto com outro
            match (k, q.id) {
                (FxKind::EscurecerResto | FxKind::DesfocarArea, "corner") => e.alt = true,
                (FxKind::Desfoque, "angle") => e.set(k.params().iter().find(|x| x.id == "style").unwrap(), 1.0),
                (FxKind::Circulo, "turns") => e.set(k.params().iter().find(|x| x.id == "hand").unwrap(), 60.0),
                _ => {}
            }
            assert!(!e.hidden(q.id), "{k:?} {}", q.id);
            let times = [0.1, 0.17, e.dur / 2.0, e.dur / 2.0 + 0.13, e.dur - 0.12];
            let look = |e: &Effect| times.map(|t| vfx::apply(a.clone(), std::slice::from_ref(e), t).rgba);
            let base = look(&e);
            for v in [q.min, q.max] {
                if v == q.def {
                    continue;
                }
                // um atraso de batidas inteiras não muda nada mesmo
                let v = if q.id == "offset" { v * 0.87 } else { v };
                let mut m = e.clone();
                m.set(q, v);
                assert_eq!(m.v(q.id), v);
                let new = look(&m);
                if new == base {
                    idle.push(format!("{k:?}: {} em {v}", q.id));
                }
                if v > q.def {
                    shots.push((format!("{k:?} {}", q.id), new[2].clone()));
                }
                assert_eq!(serde_json::from_str::<Effect>(&serde_json::to_string(&m).unwrap()).unwrap(), m);
                m.set(q, q.def);
                assert_eq!(m, e, "de volta ao padrão");
            }
        }
        let mut e = Effect::new(k, 1.0);
        assert!(e.untouched());
        e.strength = 0.11;
        e.tint = Some([1, 2, 3]);
        e.reset();
        assert!(e.untouched());
    }
    let mut sheet = image::RgbaImage::new(8 * 482, (shots.len() as u32).div_ceil(8) * 272);
    for (i, (n, px)) in shots.into_iter().enumerate() {
        print!("{i}:{n}  ");
        image::imageops::replace(&mut sheet, &image::RgbaImage::from_raw(480, 270, px).unwrap(), (i as u32 % 8 * 482) as i64, (i as u32 / 8 * 272) as i64);
    }
    sheet.save(std::env::temp_dir().join("conver_ajustes.png")).unwrap();
    assert!(idle.is_empty(), "não mudam nada: {idle:?}");
}

/// Todo ajuste dos efeitos de som é aceito pelo ffmpeg nas duas pontas e muda o som.
#[test]
fn editor_sound_adjustments() {
    let dir = std::env::temp_dir().join("conver_teste_video");
    // três tons que entram e saem, para haver grave, agudo, silêncio e cauda
    let f = dir.join("tons.mp4");
    std::fs::create_dir_all(&dir).unwrap();
    let st = crate::tools::command(&crate::tools::find_tool("ffmpeg").unwrap())
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=gray:s=160x90:r=10:d=4", "-f", "lavfi", "-i"])
        .arg("aevalsrc='(0.25*sin(2*PI*130*t)+0.2*sin(2*PI*900*t)+0.12*sin(2*PI*5200*t))*lt(mod(t,0.5),0.3)':s=48000:d=4")
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "pcm_s16le", "-f", "mov", "-shortest"])
        .arg(&f)
        .status()
        .unwrap();
    assert!(st.success());
    let mut p = Project::new(160, 90, 10.0);
    let id = p.add_media(vmedia::probe(&f).unwrap());
    p.insert_clip(id, 0, None, 5.0);
    let hear = |p: &Project| listen(p, 0.0).chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect::<Vec<f32>>();
    for k in FxKind::all().filter(|k| k.is_sound()) {
        let mut e = Effect::new(k, 0.5);
        (e.id, e.dur) = (p.new_id(), 2.0);
        p.effects = vec![e.clone()];
        let base = hear(&p);
        assert!(base.len() > 48000 * 7, "{k:?}: {}", base.len());
        for q in k.all_params() {
            for v in [q.min, q.max] {
                if v == q.def {
                    continue;
                }
                p.effects = vec![e.clone()];
                p.effects[0].set(q, v);
                let new = hear(&p);
                assert!(new.len() > 48000 * 7, "{k:?}: {} = {v} quebra o som", q.id);
                let d = new.iter().zip(&base).map(|(a, b)| (a - b).abs()).sum::<f32>() / base.len() as f32;
                assert!(d > 1e-5, "{k:?}: {} = {v} não muda nada ({d})", q.id);
                assert!(new.iter().all(|x| x.abs() <= 1.0));
            }
        }
    }
}

/// Legendas escritas à mão e carregadas de um arquivo.
#[test]
fn editor_captions_by_hand_and_file() {
    let mut r = Rig::new();
    r.v.drawer = Some(Drawer::Transcricao);
    r.v.player.seek(2.0);
    r.v.add_caption();
    for _ in 0..4 {
        r.step(vec![]);
    }
    r.step(vec![egui::Event::Text("olá mundo".into())]);
    let caps = |r: &Rig| {
        let mut v: Vec<(f64, f64, String)> = r.v.p.items.iter().filter(|i| i.name == CAPTION).map(|i| (i.start, i.end(), caption_text(i).unwrap_or_default())).collect();
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        v
    };
    assert_eq!(caps(&r), vec![(2.0, 4.5, "olá mundo".to_string())], "o campo já recebe o que se digita");
    // outra com a agulha em cima da primeira: entra logo depois
    r.v.player.seek(3.0);
    r.v.add_caption();
    assert!((caps(&r)[1].0 - 4.5).abs() < 1e-6);
    r.v.hist.undo(&mut r.v.p);
    assert_eq!(caps(&r).len(), 1);
    // um arquivo com os tempos do vídeo original, depois de cortar 4–7 s
    let dir = std::env::temp_dir().join("conver_teste_video");
    let f = dir.join("quadro.srt");
    std::fs::write(&f, "1\r\n00:00:01,000 --> 00:00:02,500\r\nprimeira\r\nlinha\r\n\r\n2\r\n00:00:05,000 --> 00:00:06,000\r\ncortada\r\n\r\n3\r\n00:00:08,000 --> 00:00:09,000\r\núltima\r\n").unwrap();
    let mid = r.v.p.main[1].id;
    r.v.p.delete_clip(mid);
    r.v.open(vec![f.clone()]);
    let (cues, name) = r.v.loaded_subs.clone().expect("pergunta de onde são os tempos");
    assert_eq!(cues.len(), 3);
    let mapped = r.v.subs_from_source(&cues, &name);
    r.v.put_captions(mapped);
    assert_eq!(caps(&r), vec![(1.0, 2.5, "primeira linha".into()), (5.0, 6.0, "última".into())]);
    r.v.hist.undo(&mut r.v.p);
    assert_eq!(caps(&r)[0].2, "olá mundo", "Ctrl+Z traz as antigas");
    // .ass pelo ffmpeg, e acentos na codificação do Windows
    let ass = dir.join("quadro.ass");
    std::fs::write(&ass, "[Script Info]\nScriptType: v4.00+\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize\nStyle: Default,Arial,20\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,{\\b1}olá{\\b0} você\n").unwrap();
    assert_eq!(read_subs(&ass).unwrap(), vec![(1.0, 2.0, "olá você".to_string())]);
    std::fs::write(&f, b"1\n00:00:01,000 --> 00:00:02,000\nn\xe3o\n").unwrap();
    assert_eq!(read_subs(&f).unwrap()[0].2, "não");
    assert_eq!((clock(62.35), parse_clock("1:02,35")), ("1:02.35".to_string(), Some(62.35)));
}

/// A transcrição que não achou fala pode ser refeita.
#[test]
fn editor_transcribe_again() {
    let mut r = Rig::new();
    let f = r.v.p.media[0].path.clone();
    r.v.drawer = Some(Drawer::Transcricao);
    r.v.ai_out.lock().unwrap().push(AiResult::Words(f.clone(), Vec::new()));
    r.step(vec![]);
    r.step(vec![]);
    assert!(r.v.words[&f].is_empty());
    // dois resultados no mesmo quadro: nenhum se perde
    let w = |t: &str| vec![W { s: 1.0, e: 1.5, t: t.into() }];
    r.v.ai_out.lock().unwrap().extend([AiResult::Words(PathBuf::from("outro.mp4"), w("a")), AiResult::Words(f.clone(), w("oi"))]);
    r.step(vec![]);
    r.step(vec![]);
    assert!(r.v.words.len() == 2 && r.v.timeline_words().len() == 1);
}

/// O som da prévia inteiro. O ffmpeg que não termina em 20 s travou (um grafo mal fechado gira para sempre).
fn listen(p: &Project, t: f64) -> Vec<u8> {
    let mut out = crate::vexport::Pcm::open(p, t).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut n = Vec::new();
        let _ = std::io::Read::read_to_end(&mut out, &mut n);
        let _ = tx.send(n);
    });
    let r = rx.recv_timeout(std::time::Duration::from_secs(20));
    r.unwrap_or_else(|_| panic!("o ffmpeg travou: {:?}", p.effects))
}

/// Nenhum grafo de som trava, nem de vez em quando: muitas voltas em cada efeito (já houve travamento em 1 de cada 20).
#[test]
#[ignore]
fn sound_never_hangs() {
    let mut r = Rig::new();
    let p = &mut r.v.p;
    for round in 0..60 {
        for k in FxKind::all().filter(|k| k.is_sound()) {
            let (mut e, mut f) = (Effect::new(k, 3.0), Effect::new(FxKind::Eco, 4.5));
            (e.id, f.id, f.lane) = (91, 92, 1);
            p.effects = if round % 2 == 0 { vec![e] } else { vec![e, f] };
            assert!(listen(p, (round % 5) as f64).len() > 192000 * 4);
        }
    }
}

/// Voz baixa: `CONVER_SOM=<vídeo com voz>` transcrito normal e com o som 46 dB abaixo, com e sem nivelar.
#[test]
#[ignore]
fn transcribe_quiet_voice() {
    let Some(src) = std::env::var_os("CONVER_SOM").map(PathBuf::from) else { return };
    let low = std::env::temp_dir().join("conver_teste_video").join("baixo.wav");
    let st = crate::tools::command(&crate::tools::find_tool("ffmpeg").unwrap()).args(["-v", "error", "-y", "-i"]).arg(&src).args(["-vn", "-af", "volume=-46dB"]).arg(&low).status().unwrap();
    assert!(st.success());
    let go = |f: &Path, quiet: bool| {
        let w = crate::transcribe::word_timestamps_with(f, crate::transcribe::WModel::Rapido, "pt", quiet, &|_| {}, &|| false).unwrap();
        println!("{} palavras: {}", w.len(), w.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "));
        w.len()
    };
    let (normal, plain, quiet) = (go(&src, false), go(&low, false), go(&low, true));
    assert!(quiet * 10 >= normal * 7, "{normal} {plain} {quiet}");
}

/// Batidas: as marcas andam com a música, o ímã gruda nelas e os cortes vão até elas.
#[test]
fn editor_beats() {
    let mut r = Rig::new();
    let p = &mut r.v.p;
    // a "música": outra mídia (o mesmo som), começando em 1 s, com uma batida a cada 0,5 s
    let song = p.add_media(Media { path: PathBuf::from("musica.mp3"), kind: MediaKind::Audio, ..p.media[0].clone() });
    let id = p.new_id();
    p.audio.push(AudioClip { id, lane: 0, media: song, start: 1.0, src_in: 0.0, src_out: 9.0, volume: 1.0, fade_in: 0.0, fade_out: 0.0, duck: false });
    r.v.ai_out.lock().unwrap().push(AiResult::Beats(song, crate::beats::Found { bpm: 120.0, times: (0..18).map(|i| 0.2 + i as f32 * 0.5).collect(), first: 1, clear: 0.8 }));
    r.v.sel = Sel::Audio(id);
    r.step(vec![]);
    r.step(vec![]);
    let marks = |r: &Rig| r.v.p.beat_marks(None);
    let near = |a: f64, b: f64| (a - b).abs() < 1e-3;
    assert!(marks(&r).len() == 18 && near(marks(&r)[0].0, 1.2) && !marks(&r)[0].1 && marks(&r)[1].1, "{:?}", &marks(&r)[..3]);
    // só o tempo forte, e os meios
    r.v.p.beats[0].every = 4;
    assert!(marks(&r).iter().all(|m| m.1) && near(marks(&r)[0].0, 1.7) && near(marks(&r)[1].0, 3.7));
    r.v.p.beats[0].every = 0;
    assert_eq!(marks(&r).len(), 35);
    r.v.p.beats[0].every = 1;
    // a música anda, as marcas vão junto; aparada, só sobram as de dentro
    r.v.p.audio[0].start = 2.0;
    assert!(near(marks(&r)[0].0, 2.2));
    (r.v.p.audio[0].start, r.v.p.audio[0].src_in) = (1.0, 1.0);
    assert!(near(marks(&r)[0].0, 1.2) && marks(&r).len() == 16, "{:?}", marks(&r)[0]);
    r.v.p.audio[0].src_in = 0.0;
    // ímã: a agulha gruda de perto, e não de longe
    r.v.pps = 120.0;
    r.step(vec![]);
    let q = r.ruler(2.7) + vec2(4.0, 0.0);
    r.click(q);
    assert!(near(r.v.player.t, 2.7), "{}", r.v.player.t);
    r.v.pps = 20.0;
    assert!(r.v.beat_snaps().is_empty());
    // cortes em 4 e 7 s: as batidas mais perto são 4,2 (ou 3,7) e 7,2 (ou 6,7)
    let audio = r.v.p.audio.clone();
    let ts: Vec<f64> = marks(&r).iter().map(|m| m.0).collect();
    let n = r.v.p.fit_to_beats(&ts, |_| 10.0);
    let st = r.v.p.starts();
    assert!(n >= 2 && r.v.p.audio == audio, "a música não sai do lugar");
    for s in &st[1..] {
        let d = ts.iter().map(|t| (t - s).abs()).fold(f64::MAX, f64::min);
        assert!(d < 0.018, "corte em {s} longe das batidas");
    }
    assert_eq!(r.v.p.fit_to_beats(&ts, |_| 10.0), 0, "de novo não muda nada");
    // dividir nas batidas
    let before = r.v.p.duration();
    let k = r.v.p.split_on_beats(&ts);
    assert!(k >= 12 && (r.v.p.duration() - before).abs() < 1e-6, "{k}");
    // o efeito Batida acompanha
    let mut e = Effect::new(FxKind::Batida, 3.0);
    let (bpm, off) = r.v.beat_of(&e).unwrap();
    assert!((bpm - 120.0).abs() < 0.1 && (off - 0.2).abs() < 0.01, "{bpm} {off}");
    e.bpm = bpm;
    // vai e volta no arquivo; a mídia que sai leva as batidas
    assert_eq!(Project::from_json(&serde_json::to_string(&r.v.p).unwrap()).unwrap().beats, r.v.p.beats);
    r.v.remove_media(song);
    assert!(r.v.p.beats.is_empty());
}

/// Com transição, é o meio dela que cai na batida; e um clipe sem mais vídeo não passa do que tem.
#[test]
fn editor_beats_limits() {
    let mut r = Rig::new();
    let p = &mut r.v.p;
    p.set_transition(1, Some(Transition { kind: TransKind::Chicote, dur: 0.6 }));
    let marks: Vec<f64> = (0..20).map(|i| 0.5 + i as f64).collect();
    p.fit_to_beats(&marks, |_| 10.0);
    let mid = p.starts()[1] + p.trans_len(1) / 2.0;
    assert!(marks.iter().any(|m| (m - mid).abs() < 0.03), "{mid}");
    assert!(p.main.iter().all(|c| c.src_out <= 10.0 + 1e-6 && c.len() > 0.15));
}

/// 10 s em que o brilho do quadro diz o número dele (16 + 0,7 por quadro).
fn counter() -> PathBuf {
    let f = std::env::temp_dir().join("conver_teste_video").join("contador.mp4");
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    if !f.is_file() {
        let st = crate::tools::command(&crate::tools::find_tool("ffmpeg").unwrap())
            .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "nullsrc=s=320x180:r=30:d=10,geq=lum='16+N*0.7':cb=128:cr=128"])
            .args(["-f", "lavfi", "-i", "aevalsrc='0.2*sin(2*PI*(200+60*t)*t)':d=10", "-c:v", "libx264", "-preset", "ultrafast", "-crf", "8", "-g", "30", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"])
            .arg(&f)
            .status()
            .unwrap();
        assert!(st.success());
    }
    f
}

/// Muitos pedaços curtos: emendados (dividir nas batidas) ou pulando pelo arquivo (`jump`).
fn chopped(n: usize, len: f64, jump: bool) -> Rig {
    let mut r = Rig::new();
    r.v.new_project(None);
    r.v.open(vec![counter()]);
    let c = r.v.p.main[0].clone();
    r.v.p.main.clear();
    for i in 0..n {
        let id = r.v.p.new_id();
        let a = if jump { (i as f64 * 3.7) % 9.0 } else { i as f64 * len };
        r.v.p.main.push(Clip { id, src_in: a, src_out: if jump { a + len } else { (i + 1) as f64 * len }, ..c.clone() });
    }
    r
}

/// O brilho médio de cada quadro de um arquivo, virado em número de quadro do `counter`.
fn numbers(f: &Path) -> Vec<f64> {
    let o = crate::tools::command(&crate::tools::find_tool("ffmpeg").unwrap())
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(f)
        .args(["-an", "-vf", "crop=iw:60:0:0,extractplanes=y,scale=16:16:flags=area", "-f", "rawvideo", "-"])
        .output()
        .unwrap();
    o.stdout.chunks(256).map(|c| (c.iter().map(|v| *v as f64).sum::<f64>() / c.len() as f64 - 16.0) / 0.7).collect()
}

fn export_to(p: &Project, name: &str) -> PathBuf {
    let o = crate::vexport::Opts { out: std::env::temp_dir().join("conver_teste_video").join(name), quality: Default::default(), kind: Default::default(), range: None, gpu: false, height: None };
    let (msg, f) = crate::vexport::export(p, &o, &|_| {}, &|| false).unwrap();
    println!("{name}: {msg}");
    f
}

/// Confere cada quadro do arquivo com o que a linha do tempo manda mostrar ali.
fn check_frames(p: &Project, f: &Path) {
    let got = numbers(f);
    let want = (p.duration() * 30.0).round() as usize;
    assert!(got.len().abs_diff(want) <= 1, "{} quadros, deviam ser {want}", got.len());
    let mut wrong = 0;
    for (n, g) in got.iter().enumerate().filter(|(n, _)| (*n as f64 + 1.0) / 30.0 < p.main_end()) {
        // perto de um corte vale o clipe de um lado ou do outro
        let ok = [-0.6, 0.0, 0.6].iter().filter_map(|d| p.at(((n as f64 + 0.5 + d) / 30.0).max(0.0)).0).any(|h| {
            let src = p.main[h.index].src_at(h.local) * 30.0;
            (g + 0.5 - src).abs() < 2.6
        });
        wrong += !ok as usize;
    }
    assert!(wrong <= got.len() / 100, "{wrong} de {} quadros errados", got.len());
}

/// Centenas de pedaços passavam do tamanho da linha de comando do Windows: sem som na prévia e exportação com erro.
#[test]
fn editor_hundreds_of_clips() {
    let r = chopped(300, 9.9 / 300.0, false);
    assert_eq!(r.v.p.joined().main.len(), 1, "só dividido volta a ser um");
    assert!((r.v.p.joined().duration() - r.v.p.duration()).abs() < 1e-6);
    check_frames(&r.v.p, &export_to(&r.v.p, "emendados.mp4"));
    // um pedaço diferente no meio não se junta, e a transição não muda de tamanho
    let mut p = r.v.p.clone();
    p.main[100].volume = 0.5;
    p.main[200].transition = Some(Transition { kind: TransKind::default(), dur: 1.0 });
    let j = p.joined();
    assert_eq!(j.main.len(), 4);
    assert!((j.duration() - p.duration()).abs() < 1e-6 && (j.trans_len(3) - p.trans_len(200)).abs() < 1e-9);
    // pulando pelo arquivo: cada um é um pedaço, com tamanho que não é número inteiro de quadros
    let r = chopped(160, 0.2143, true);
    assert_eq!(r.v.p.joined().main.len(), 160);
    let pcm = listen(&r.v.p, 1.0);
    let secs = pcm.len() as f64 / 4.0 / 48000.0;
    assert!((secs - (r.v.p.duration() - 1.0)).abs() < 0.01, "{secs}");
    check_frames(&r.v.p, &export_to(&r.v.p, "pulando.mp4"));
}

/// O som feito em janelas é o mesmo do feito de uma vez, também com eco e com a música abaixando na fala.
#[test]
fn editor_sound_in_windows() {
    let mut r = chopped(70, 0.2143, true);
    let p = &mut r.v.p;
    let media = p.main[0].media;
    let id = p.new_id();
    p.audio.push(AudioClip { id, lane: 0, media, start: 0.5, src_in: 0.0, src_out: 9.0, volume: 0.6, fade_in: 1.0, fade_out: 1.0, duck: true });
    for echo in [false, true] {
        if echo {
            let mut e = Effect::new(FxKind::Eco, 3.0);
            e.dur = 4.0;
            p.effects.push(e);
        }
        let read = |mut s: crate::vexport::Pcm| {
            let mut v = Vec::new();
            std::io::Read::read_to_end(&mut s, &mut v).unwrap();
            v.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f64).collect::<Vec<_>>()
        };
        let (a, b) = (read(crate::vexport::Pcm::open(p, 0.0).unwrap()), read(crate::vexport::Pcm::single(p)));
        assert_eq!(a.len(), b.len());
        let rms = |v: &mut dyn Iterator<Item = f64>| (v.map(|x| x * x).sum::<f64>() / a.len() as f64).sqrt();
        let (diff, level) = (rms(&mut a.iter().zip(&b).map(|(x, y)| x - y)), rms(&mut b.iter().copied()));
        for (k, (x, y)) in a.chunks(9600).zip(b.chunks(9600)).enumerate() {
            let d = (x.iter().zip(y).map(|(x, y)| (x - y) * (x - y)).sum::<f64>() / 9600.0).sqrt();
            if d > 30.0 {
                print!("{:.1}s:{d:.0} ", k as f64 / 10.0);
            }
        }
        println!("eco {echo}: diferença {diff:.2}, som {level:.0}");
        assert!(level > 500.0 && diff < level * 0.02, "{diff} de {level}");
    }
}

/// Muitas legendas também não cabiam num ffmpeg só: agora vão por janelas, e cada uma aparece na hora dela.
#[test]
fn editor_captions_in_windows() {
    let mut r = chopped(3, 3.3, false);
    r.v.put_captions((0..30).map(|i| (i as f64 * 0.33, i as f64 * 0.33 + 0.2, format!("Legenda {i}"))).collect());
    // (o editor dá pelo menos 0,3 s a cada uma; mais curtas, dá para ver quando apagam)
    r.v.p.items.iter_mut().for_each(|i| i.dur = 0.2);
    // e uma camada que atravessa todas as janelas
    let id = r.v.new_caption(0.0, 9.9, "sempre");
    let it = r.v.p.items.iter_mut().find(|i| i.id == id).unwrap();
    (it.lane, it.cx, it.cy) = (5, 160.0, 90.0);
    let f = export_to(&r.v.p, "legendas.mp4");
    check_frames(&r.v.p, &f);
    // quanto a metade de baixo muda de um quadro para outro: a legenda acende e apaga
    let spread = |crop: &str| -> Vec<f64> {
        let o = crate::tools::command(&crate::tools::find_tool("ffmpeg").unwrap()).args(["-hide_banner", "-loglevel", "error", "-i"]).arg(&f).args(["-an", "-vf", crop, "-f", "rawvideo", "-pix_fmt", "gray", "-"]).output().unwrap();
        o.stdout.chunks(320 * 40).map(|c| (*c.iter().max().unwrap() - *c.iter().min().unwrap()) as f64).collect()
    };
    let low = r.v.p.items.iter().find(|i| i.id != id).unwrap().cy as i32;
    let (cap, all) = (spread(&format!("crop=320:40:0:{}", (low - 20).clamp(0, 140))), spread("crop=320:40:0:70"));
    assert!(all.iter().take(296).all(|v| *v > 25.0), "a camada comprida some em algum quadro");
    let mut bad = 0;
    for (n, v) in cap.iter().enumerate() {
        let d = (n as f64 / 30.0 / 0.33).fract() * 0.33;
        if n < 297 && ((0.002..0.198).contains(&d) && *v < 25.0 || (0.202..0.328).contains(&d) && *v > 25.0) {
            bad += 1;
        }
    }
    assert!(bad == 0, "{bad} quadros com a legenda fora da hora");
}

/// Tocando, a imagem acompanha a agulha mesmo com um corte a cada fração de segundo.
#[test]
fn editor_plays_short_clips() {
    for (n, len, jump) in [(60, 0.15, false), (16, 0.45, true)] {
        let mut r = chopped(n, len, jump);
        r.v.p.main.iter_mut().for_each(|c| c.mute = true);
        // a cópia leve e as miniaturas à parte: só o decodificador
        r.v.player.seek(0.0);
        r.v.player.play(&r.v.p);
        let (mut fresh, mut total, mut kinds, mut last) = (0, 0, 0, 0);
        while r.v.player.playing && r.v.player.t < 6.5 {
            r.step(vec![]);
            let t = r.v.player.t;
            if t > 0.8 {
                let h = r.v.p.at(t).0.unwrap();
                let key = r.v.p.main[r.v.p.run_start(h.index)].id;
                let src = r.v.p.main[h.index].src_at(h.local) * 30.0;
                if let Some(f) = r.v.frames_px.get(&key) {
                    let y = f.rgba[(f.rgba.len() / 8) * 4 + 1] as f64 / 255.0 * 219.0 + 16.0;
                    let g = (y - 16.0) / 0.7;
                    fresh += ((g - src).abs() < 5.0) as u32;
                    let now = Arc::as_ptr(f) as usize;
                    kinds += (now != last) as u32;
                    last = now;
                }
                total += 1;
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        println!("pulando {jump}: {fresh} de {total} na hora certa, {kinds} quadros novos");
        assert!(total > 100 && fresh * 100 >= total * 90, "{fresh} de {total}");
        r.v.player.pause();
    }
}

/// O mesmo com um vídeo de verdade (CONVER_VIDEO_BENCH=<arquivo>): quanto tempo a prévia passa atrasada.
#[test]
#[ignore]
fn editor_plays_short_clips_real() {
    let Ok(f) = std::env::var("CONVER_VIDEO_BENCH") else { return };
    for jump in [false, true] {
        let mut r = Rig::new();
        r.v.new_project(None);
        r.v.open(vec![PathBuf::from(&f)]);
        let c = Clip { mute: true, ..r.v.p.main[0].clone() };
        r.v.p.main.clear();
        for i in 0..400 {
            let id = r.v.p.new_id();
            let a = if jump { (i as f64 * 61.7) % (c.src_out - 1.0) } else { i as f64 * 0.465 };
            r.v.p.main.push(Clip { id, src_in: a, src_out: if jump { a + 0.465 } else { (i + 1) as f64 * 0.465 }, ..c.clone() });
        }
        r.v.player.play(&r.v.p);
        let (mut have, mut total, mut kinds, mut last, mut slow) = (0, 0, 0, 0, Vec::new());
        while r.v.player.t < 12.0 {
            let t0 = std::time::Instant::now();
            r.step(vec![]);
            slow.push(t0.elapsed().as_secs_f64() * 1000.0);
            let t = r.v.player.t;
            if t > 2.0 {
                let h = r.v.p.at(t).0.unwrap();
                let key = r.v.p.main[r.v.p.run_start(h.index)].id;
                if let Some(now) = r.v.frames_px.get(&key).map(|f| Arc::as_ptr(f) as usize) {
                    have += 1;
                    kinds += (now != last) as u32;
                    last = now;
                }
                total += 1;
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        r.v.player.pause();
        slow.sort_by(f64::total_cmp);
        println!("pulando {jump}: nítido em {}% do tempo, {:.0} quadros novos/s, tela {:.1} ms (pior {:.1})", have * 100 / total, kinds as f64 / 10.0, slow[slow.len() / 2], slow[slow.len() - 1]);
    }
}

/// Clipes 0–4, 4–7 e 7–10, dois textos (1–2 e 5–6), um áudio (2–5) e um efeito (3–5).
fn busy() -> (Rig, [u64; 3], [u64; 2], u64, u64) {
    let mut r = Rig::new();
    let t = [r.v.new_caption(1.0, 1.0, "um"), r.v.new_caption(5.0, 1.0, "dois")];
    r.v.p.items.iter_mut().for_each(|i| i.lane = 0);
    let media = r.v.p.main[0].media;
    let a = r.v.p.new_id();
    r.v.p.audio.push(AudioClip { id: a, lane: 0, media, start: 2.0, src_in: 0.0, src_out: 3.0, volume: 1.0, fade_in: 0.0, fade_out: 0.0, duck: false });
    let mut e = Effect::new(FxKind::Vinheta, 3.0);
    (e.id, e.dur) = (r.v.p.new_id(), 2.0);
    let fx = e.id;
    r.v.p.effects.push(e);
    r.v.sel = Sel::Nada;
    r.v.magnet = false;
    r.step(vec![]);
    r.step(vec![]);
    let c = [0, 1, 2].map(|i| r.v.p.main[i].id);
    (r, c, t, a, fx)
}

const CTRL: egui::Modifiers = egui::Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };

#[test]
fn editor_pick_many() {
    let (mut r, c, t, a, fx) = busy();
    let set = |r: &Rig| r.v.picked().into_iter().collect::<std::collections::HashSet<_>>();
    let is = |r: &Rig, v: &[Sel]| assert_eq!(set(r), v.iter().copied().collect());
    // um quadro no vazio: começa na faixa de texto livre e desce até o vídeo, de 4,5 a 8 s
    let at = r.v.player.t;
    let (q0, q1) = (r.main(4.5, -70.0), r.main(8.0, 30.0));
    r.drag(q0, q1);
    is(&r, &[Sel::Clip(c[1]), Sel::Clip(c[2]), Sel::Item(t[1]), Sel::Fx(fx)]);
    assert_eq!(r.v.player.t, at, "escolher não mexe na agulha");
    // clicar num deles fica só com ele, mesmo no principal
    let q = r.main(5.5, 50.0);
    r.click(q);
    is(&r, &[Sel::Clip(c[1])]);
    // Ctrl+clique soma e tira
    r.mods = CTRL;
    let q = r.main(8.0, 50.0);
    r.click(q);
    is(&r, &[Sel::Clip(c[1]), Sel::Clip(c[2])]);
    r.click(q);
    is(&r, &[Sel::Clip(c[1])]);
    // Ctrl+A escolhe tudo
    r.key(K::A);
    is(&r, &[Sel::Clip(c[0]), Sel::Clip(c[1]), Sel::Clip(c[2]), Sel::Item(t[0]), Sel::Item(t[1]), Sel::Audio(a), Sel::Fx(fx)]);
    // Esc larga; Shift+clique vai do primeiro ao último
    r.mods = Default::default();
    r.key(K::Escape);
    is(&r, &[]);
    let q = r.main(2.0, 50.0);
    r.click(q);
    r.mods = egui::Modifiers::SHIFT;
    let q = r.main(8.0, 50.0);
    r.click(q);
    is(&r, &[Sel::Clip(c[0]), Sel::Clip(c[1]), Sel::Clip(c[2])]);
    // escolher outra coisa por fora (a gaveta, a prévia) desfaz o grupo
    r.mods = Default::default();
    r.v.sel = Sel::Audio(a);
    is(&r, &[Sel::Audio(a)]);
}

#[test]
fn editor_move_and_delete_many() {
    let (mut r, c, t, a, fx) = busy();
    let start = |r: &Rig, s: Sel| r.v.span(s).unwrap().0;
    // dois textos e o efeito, arrastados juntos por um deles: 1 s para a frente
    r.v.choose(vec![Sel::Item(t[0]), Sel::Item(t[1]), Sel::Fx(fx)]);
    r.step(vec![]);
    let (q0, q1) = (r.fx(4.0), r.fx(5.0));
    r.drag(q0, q1);
    for (s, v) in [(Sel::Item(t[0]), 2.0), (Sel::Item(t[1]), 6.0), (Sel::Fx(fx), 4.0)] {
        assert!((start(&r, s) - v).abs() < 0.03, "{s:?}: {}", start(&r, s));
    }
    assert_eq!(r.v.picked().len(), 3, "continuam escolhidos");
    // para trás, nenhum passa do zero e a distância entre eles não muda
    let (q0, q1) = (r.fx(5.0), r.fx(0.2));
    r.drag(q0, q1);
    assert!(start(&r, Sel::Item(t[0])).abs() < 1e-6 && (start(&r, Sel::Fx(fx)) - 2.0).abs() < 1e-6);
    // com o ímã, gruda pelo começo do que está na mão
    r.v.magnet = true;
    let (q0, q1) = (r.fx(3.0), r.fx(5.0) + vec2(4.0, 0.0));
    r.drag(q0, q1);
    assert!((start(&r, Sel::Fx(fx)) - 4.0).abs() < 1e-6, "{}", start(&r, Sel::Fx(fx)));
    r.v.hist.undo(&mut r.v.p);
    r.v.hist.undo(&mut r.v.p);
    r.v.hist.undo(&mut r.v.p);
    assert!((start(&r, Sel::Fx(fx)) - 3.0).abs() < 1e-6, "um desfazer por arraste");
    // dois clipes para o começo, com o áudio escolhido junto acompanhando (4 s para trás, até o zero)
    r.v.magnet = false;
    r.v.sel = Sel::Nada;
    r.v.choose(vec![Sel::Clip(c[1]), Sel::Clip(c[2]), Sel::Item(t[1])]);
    r.step(vec![]);
    let (q0, q1) = (r.main(5.5, 50.0), r.main(0.5, 50.0));
    r.drag(q0, q1);
    assert_eq!(r.v.p.main.iter().map(|x| x.id).collect::<Vec<_>>(), [c[1], c[2], c[0]]);
    assert!((start(&r, Sel::Item(t[1])) - 1.0).abs() < 1e-6);
    r.v.hist.undo(&mut r.v.p);
    // soltar no mesmo lugar não muda nada
    let before = r.v.p.clone();
    let (q0, q1) = (r.main(5.5, 50.0), r.main(6.2, 50.0));
    r.drag(q0, q1);
    assert!(r.v.p == before);
    // duplicar: os clipes entram depois do último, e o texto na mesma distância deles
    r.key_with(K::D, CTRL);
    assert_eq!(r.v.p.main.len(), 5);
    assert!((r.v.p.main_end() - 16.0).abs() < 1e-6);
    let new = r.v.picked();
    assert!(new.len() == 3 && !new.contains(&Sel::Clip(c[1])));
    let txt = new.iter().copied().find(|s| matches!(s, Sel::Item(_))).unwrap();
    assert!((start(&r, txt) - 11.0).abs() < 1e-6, "{}", start(&r, txt));
    r.v.hist.undo(&mut r.v.p);
    // copiar e colar na agulha
    r.v.choose(vec![Sel::Item(t[0]), Sel::Item(t[1]), Sel::Audio(a)]);
    r.v.copy_sel();
    r.v.player.seek(8.0);
    r.v.paste_clip();
    let mut st: Vec<f64> = r.v.picked().iter().map(|s| start(&r, *s)).collect();
    st.sort_by(f64::total_cmp);
    assert_eq!(st, [8.0, 9.0, 12.0]);
    r.v.hist.undo(&mut r.v.p);
    // dividir todos onde a agulha passa, e apagar: um desfazer só
    r.v.player.seek(3.5);
    r.v.choose(vec![Sel::Clip(c[0]), Sel::Audio(a), Sel::Fx(fx), Sel::Item(t[1])]);
    r.key(K::S);
    assert!(r.v.p.main.len() == 4 && r.v.p.audio.len() == 2 && r.v.p.effects.len() == 2 && r.v.p.items.len() == 2 && r.v.picked().len() == 7);
    r.v.hist.undo(&mut r.v.p);
    r.v.choose(vec![Sel::Clip(c[0]), Sel::Clip(c[2]), Sel::Audio(a)]);
    r.key(K::Delete);
    assert!(r.v.p.main.len() == 1 && r.v.p.main[0].id == c[1] && r.v.p.audio.is_empty() && r.v.picked().is_empty());
    assert!((r.v.p.main_end() - 3.0).abs() < 1e-6);
    r.v.hist.undo(&mut r.v.p);
    assert!(r.v.p.main.len() == 3 && r.v.p.audio.len() == 1 && r.v.p.items.len() == 2);
}

/// O painel muda todos do mesmo tipo, e só o que foi mexido; nada muda só de olhar.
#[test]
fn editor_settings_for_many() {
    let (mut r, c, t, a, _) = busy();
    r.v.p.main[1].color.contrast = 0.3;
    r.v.p.main[2].fade_in = 0.5;
    let before = r.v.p.clone();
    for list in [vec![Sel::Clip(c[0]), Sel::Clip(c[1]), Sel::Clip(c[2])], vec![Sel::Item(t[0]), Sel::Item(t[1])], vec![Sel::Clip(c[0]), Sel::Audio(a)]] {
        for tab in [ClipTab::Video, ClipTab::Audio, ClipTab::Velocidade, ClipTab::Cor] {
            r.v.clip_tab = tab;
            r.v.sel = Sel::Nada;
            r.v.choose(list.clone());
            r.step(vec![]);
            r.step(vec![]);
            assert!(r.v.p == before, "{list:?} aba {} mudou sozinho", tab as u8);
        }
    }
    // "Sem som" nos três: procura a caixa pelo painel
    r.v.sel = Sel::Nada;
    r.v.choose(vec![Sel::Clip(c[0]), Sel::Clip(c[1]), Sel::Clip(c[2])]);
    r.v.clip_tab = ClipTab::Audio;
    r.step(vec![]);
    let mut y = 60.0;
    while y < 420.0 && !r.v.p.main[0].mute {
        r.v.clip_tab = ClipTab::Audio;
        let keep = r.v.p.clone();
        r.click(pos2(W - 268.0, y));
        if !r.v.p.main[0].mute {
            r.v.p = keep;
            r.v.sel = Sel::Nada;
            r.v.choose(vec![Sel::Clip(c[0]), Sel::Clip(c[1]), Sel::Clip(c[2])]);
        }
        y += 6.0;
    }
    assert!(r.v.p.main.iter().all(|x| x.mute), "vale para todos");
    assert!(r.v.p.main[1].color.contrast == 0.3 && r.v.p.main[2].fade_in == 0.5 && r.v.p.main[0].fade_in == 0.0, "o resto de cada um fica");
}

/// As letras do chinês, japonês e coreano ficam na mesma altura das latinas (cada fonte tem a própria linha de base).
#[test]
fn cjk_fonts_are_centered() {
    for (lang, word) in [("ja", "書き出し"), ("zh", "导出视频"), ("ko", "내보내기")] {
        crate::i18n::set(lang);
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let mid = |s: &str, fam: egui::FontFamily| {
            let g = ctx.fonts(|f| f.layout_no_wrap(s.into(), FontId::new(40.0, fam), Color32::WHITE));
            g.mesh_bounds.center().y - g.rect.center().y
        };
        for fam in [egui::FontFamily::Proportional, bold()] {
            let (a, b) = (mid(word, fam.clone()), mid("HEH", fam));
            assert!((a - b).abs() < 3.0, "{lang}: {word} a {a}, as latinas a {b}");
        }
    }
    crate::i18n::set("pt");
}

/// Em árabe, um texto quebrado em linhas começa pela linha de cima.
#[test]
fn rtl_lines_in_order() {
    crate::i18n::set("ar");
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    let text = tr("Clique para pôr na agulha, ou arraste para a linha do tempo.");
    let first: String = text.split(' ').next_back().unwrap().into();
    let mut rows = Vec::new();
    for _ in 0..2 {
        let out = ctx.run(egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 400.0))), ..Default::default() }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| ui.add(egui::Label::new(&text).wrap()));
        });
        rows = out.shapes.iter().filter_map(|s| if let egui::Shape::Text(t) = &s.shape { Some(t.galley.rows.iter().map(|r| (r.rect.min.y, r.glyphs.iter().map(|g| g.chr).collect::<String>())).collect::<Vec<_>>()) } else { None }).next().unwrap();
    }
    crate::i18n::set("pt");
    assert!(rows.len() > 1 && rows.windows(2).all(|w| w[0].0 < w[1].0), "{rows:?}");
    assert!(rows[0].1.trim_end().ends_with(&first), "{rows:?}");
}
