//! Editor de vídeo (`vedit`, `vmedia`, `vexport`, `vplay`).

use std::path::{Path, PathBuf};

use crate::vedit::*;

fn ff() -> PathBuf {
    crate::tools::find_tool("ffmpeg").expect("ffmpeg")
}

/// Vídeo de teste: quadro colorido com o tempo escrito e um tom (H.264 + AAC).
fn sample(dir: &Path, name: &str, secs: u32, w: u32, h: u32, color: &str, hz: u32) -> PathBuf {
    let p = dir.join(name);
    if p.is_file() {
        return p;
    }
    let st = crate::tools::command(&ff())
        .args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("testsrc2=s={w}x{h}:r=30:d={secs},drawbox=x=0:y=0:w=80:h=80:color={color}:t=fill"))
        .args(["-f", "lavfi", "-i"])
        .arg(format!("sine=frequency={hz}:d={secs}"))
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "30", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest"])
        .arg(&p)
        .status()
        .unwrap();
    assert!(st.success());
    p
}

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join("conver_teste_video");
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn media(p: &mut Project, path: &Path) -> u64 {
    let m = crate::vmedia::probe(path).unwrap();
    p.add_media(m)
}

#[test]
fn video_timeline_magnetic() {
    let d = dir();
    let a = sample(&d, "a.mp4", 10, 640, 360, "red", 440);
    let mut p = Project::new(640, 360, 30.0);
    let m = media(&mut p, &a);
    let mm = p.media(m).unwrap();
    assert!((mm.dur - 10.0).abs() < 0.2 && mm.w == 640 && mm.audio && (mm.fps - 30.0).abs() < 0.1, "{mm:?}");
    let c1 = p.insert_clip(m, 0, None, 5.0).unwrap();
    assert!((p.duration() - 10.0).abs() < 0.2);
    // camada e marcador depois do corte andam junto
    let mut l = new_text_layer("Oi", 60.0);
    l.id = 0;
    let id = p.new_id();
    p.items.push(Item { id, lane: 0, start: 7.0, dur: 1.0, visual: Visual::Text(Box::new(l)), cx: 320.0, cy: 300.0, w: 500.0, h: 80.0, opacity: 1.0, anim_in: Anim::Subir, anim_out: Anim::Aparecer, name: String::new() });
    let mid = p.new_id();
    p.markers.push(Marker { id: mid, t: 8.0, end: None, name: "fim".into() });
    let right = p.split(4.0).unwrap();
    assert_eq!(p.main.len(), 2);
    assert!((p.main[0].src_out - 4.0).abs() < 1e-6 && (p.main[1].src_in - 4.0).abs() < 1e-6);
    p.remove_range(2.0, 3.0);
    assert_eq!(p.main.len(), 3, "dividiu nas pontas e tirou o meio");
    assert!((p.duration() - 9.0).abs() < 0.2, "encostou: {}", p.duration());
    assert!((p.items[0].start - 6.0).abs() < 1e-6, "a camada andou junto");
    assert!((p.markers[0].t - 7.0).abs() < 1e-6, "o marcador andou junto");
    // transição sobrepõe
    p.main[1].transition = Some(Transition { kind: TransKind::Dissolver, dur: 0.5 });
    assert!((p.duration() - 8.5).abs() < 0.2);
    let (cur, out) = p.at(1.7);
    assert_eq!(cur.unwrap().index, 1);
    assert!(out.is_some(), "na transição aparecem os dois");
    // quadros-chave
    p.main[2].keys = vec![Key { t: 0.0, zoom: 1.0, x: 0.5, y: 0.5, ease: Ease::Suave }, Key { t: 2.0, zoom: 2.0, x: 0.3, y: 0.4, ease: Ease::Linear }];
    let v = view_at(&p.main[2].keys, 1.0);
    assert!((v.zoom - 1.5).abs() < 1e-4 && (v.x - 0.4).abs() < 1e-4);
    // desfazer
    let mut h = History::default();
    h.push(&p);
    p.delete_clip(c1);
    assert_eq!(p.main.len(), 2);
    assert!(h.undo(&mut p));
    assert_eq!(p.main.len(), 3);
    assert!(h.redo(&mut p));
    assert_eq!(p.main.len(), 2);
    let _ = right;
    // arquivo
    let f = d.join("projeto.cvid");
    p.save(&f).unwrap();
    assert_eq!(Project::load(&f).unwrap(), p);
}

fn probe_out(f: &Path) -> crate::vedit::Media {
    crate::vmedia::probe(f).unwrap()
}

#[test]
fn video_export_full() {
    let d = dir();
    let a = sample(&d, "a.mp4", 10, 640, 360, "red", 440);
    let b = sample(&d, "b.mp4", 6, 1280, 720, "blue", 660);
    let music = d.join("musica.m4a");
    if !music.is_file() {
        crate::tools::command(&ff()).args(["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=220:d=20", "-c:a", "aac"]).arg(&music).status().unwrap();
    }
    let mut p = Project::new(1280, 720, 30.0);
    let ma = media(&mut p, &a);
    let mb = media(&mut p, &b);
    let mm = media(&mut p, &music);
    p.insert_clip(ma, 0, Some((1.0, 4.0)), 5.0);
    p.insert_clip(mb, 1, Some((0.0, 3.0)), 5.0);
    p.main[1].transition = Some(Transition { kind: TransKind::Empurrar, dur: 0.6 });
    p.main[0].keys = vec![Key { t: 0.0, zoom: 1.0, x: 0.5, y: 0.5, ease: Ease::Suave }, Key { t: 2.0, zoom: 1.8, x: 0.3, y: 0.3, ease: Ease::Suave }];
    p.main[0].color.look = Look::Quente;
    p.main[1].speed = 1.5;
    let mut l = new_text_layer("TESTE DE TEXTO", 70.0);
    l.id = 0;
    let id = p.new_id();
    p.items.push(Item { id, lane: 0, start: 0.5, dur: 2.0, visual: Visual::Text(Box::new(l)), cx: 640.0, cy: 600.0, w: 900.0, h: 100.0, opacity: 1.0, anim_in: Anim::Crescer, anim_out: Anim::Subir, name: String::new() });
    let id = p.new_id();
    p.audio.push(AudioClip { id, lane: 0, media: mm, start: 0.0, src_in: 0.0, src_out: 6.0, volume: 0.6, fade_in: 0.5, fade_out: 1.0, duck: true });
    let total = p.duration();
    let out = d.join("saida.mp4");
    let t = std::time::Instant::now();
    let o = crate::vexport::Opts { out: out.clone(), quality: crate::vexport::Quality::Media, kind: crate::vexport::OutKind::Video, range: None, gpu: false, height: None };
    let (msg, f) = crate::vexport::export(&p, &o, &|_| {}, &|| false).unwrap();
    println!("exportou em {:.1} s: {msg}", t.elapsed().as_secs_f64());
    let r = probe_out(&f);
    assert_eq!((r.w, r.h), (1280, 720));
    assert!(r.audio);
    assert!((r.dur - total).abs() < 0.15, "duração {} × {total}", r.dur);
    // o texto aparece no quadro de 1,5 s (branco na faixa de baixo)
    let fr = crate::video::frame_at(&f, 1.5, None).unwrap();
    let white = (560..720).flat_map(|y| (300..980).map(move |x| (x, y))).filter(|&(x, y)| fr.get_pixel(x, y).0[..3].iter().all(|v| *v > 235)).count();
    assert!(white > 2000, "texto na exportação ({white} px brancos)");

    // GPU (se houver) e trecho marcado
    if crate::vexport::gpu_encoder().is_some() {
        let out2 = d.join("saida_gpu.mp4");
        let o = crate::vexport::Opts { out: out2, quality: crate::vexport::Quality::Alta, kind: crate::vexport::OutKind::Video, range: Some((1.0, 3.0)), gpu: true, height: Some(360) };
        let t = std::time::Instant::now();
        let (msg, f) = crate::vexport::export(&p, &o, &|_| {}, &|| false).unwrap();
        println!("placa de vídeo ({:?}) em {:.1} s: {msg}", crate::vexport::gpu_encoder(), t.elapsed().as_secs_f64());
        let s = p.slice(1.0, 3.0);
        println!("trecho: {} clipes, {:.2} s, itens {:?}, audio {:?}", s.main.len(), s.duration(), s.items.iter().map(|i| (i.start, i.dur)).collect::<Vec<_>>(), s.audio.iter().map(|a| (a.start, a.len())).collect::<Vec<_>>());
        assert!((probe_out(&f).dur - 2.0).abs() < 0.15, "{}", probe_out(&f).dur);
    }
    // só áudio
    let o = crate::vexport::Opts { out: d.join("saida.mp3"), quality: crate::vexport::Quality::Media, kind: crate::vexport::OutKind::Audio, range: None, gpu: false, height: None };
    let (_, f) = crate::vexport::export(&p, &o, &|_| {}, &|| false).unwrap();
    assert!((probe_out(&f).dur - total).abs() < 0.2);
}

#[test]
fn video_export_copy_path() {
    let d = dir();
    let a = sample(&d, "longo.mp4", 30, 640, 360, "green", 330);
    let mut p = Project::new(640, 360, 30.0);
    let m = media(&mut p, &a);
    p.insert_clip(m, 0, None, 5.0);
    p.remove_range(5.0, 12.0);
    p.remove_range(10.0, 15.0);
    let total = p.duration();
    let o = crate::vexport::Opts { out: d.join("copia.mp4"), quality: crate::vexport::Quality::Media, kind: crate::vexport::OutKind::Video, range: None, gpu: false, height: None };
    let (msg, f) = crate::vexport::export(&p, &o, &|_| {}, &|| false).unwrap();
    println!("{msg}");
    assert!(msg.contains("sem recodificar"), "{msg}");
    assert!((probe_out(&f).dur - total).abs() < 0.2);
}

#[test]
fn video_preview_parts() {
    let d = dir();
    let a = sample(&d, "a.mp4", 10, 640, 360, "red", 440);
    let mut p = Project::new(640, 360, 30.0);
    let m = media(&mut p, &a);
    p.insert_clip(m, 0, None, 5.0);
    // som da prévia: PCM a partir de 2 s
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut crate::vexport::Pcm::open(&p, 2.0).unwrap(), &mut buf).unwrap();
    let secs = buf.len() as f64 / 4.0 / 48000.0;
    assert!((secs - 8.0).abs() < 0.2, "{secs}");
    // onda e miniaturas
    let mm = p.media(m).unwrap().clone();
    crate::vmedia::request(&mm);
    let t = std::time::Instant::now();
    while (crate::vmedia::wave(&a).is_none() || crate::vmedia::strip(&a).is_none()) && t.elapsed().as_secs() < 30 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let w = crate::vmedia::wave(&a).expect("onda");
    assert!((w.peaks.len() as f64 / 100.0 - 10.0).abs() < 0.3 && w.peak(1.0, 2.0) > 50);
    let s = crate::vmedia::strip(&a).expect("miniaturas");
    assert!(s.frames.len() >= 8 && s.h == 54);
    // decodificador da prévia: 1 s tocando dá ~30 quadros
    let want = crate::vplay::Want { path: a.clone(), src0: 0.0, speed: 1.0, fps: 30.0, w: 320, h: 180, color: Color::default(), hw: false };
    let mut pl = crate::vplay::Player::default();
    // o relógio conta do primeiro quadro: abrir o ffmpeg depende de quanto o PC está ocupado
    let t = std::time::Instant::now();
    while pl.playing_frame(7, &want, 1.0).is_none() && t.elapsed().as_secs() < 10 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let t = std::time::Instant::now();
    let mut got = 0;
    let mut last = None;
    while t.elapsed().as_secs_f64() < 3.0 {
        let local = 1.0 + (t.elapsed().as_secs_f64() - 0.0).min(1.0);
        if let Some(f) = pl.playing_frame(7, &want, local) {
            if last.as_ref().is_none_or(|l: &std::sync::Arc<crate::vplay::Frame>| !std::sync::Arc::ptr_eq(l, &f)) {
                got += 1;
                last = Some(f);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(got >= 25, "quadros: {got}");
    assert_eq!(last.unwrap().rgba.len(), 320 * 180 * 4);
}

#[test]
fn video_compose_op() {
    let d = dir();
    let a = sample(&d, "a.mp4", 10, 640, 360, "red", 440);
    let b = sample(&d, "b.mp4", 6, 1280, 720, "blue", 660);
    let out = d.join("composto.mp4");
    let proj = d.join("composto.cvid");
    let args = serde_json::json!({
        "width": 1080, "height": 1920, "fps": 30,
        "clips": [
            { "file": a.display().to_string(), "start": 1, "end": 4, "zoom": [{ "t": 0, "zoom": 1.2 }, { "t": 2, "zoom": 1.6, "x": 0.3 }] },
            { "file": b.display().to_string(), "start": 0, "end": 2, "transition": { "type": "black", "duration": 0.4 }, "color": { "look": "bw" } }
        ],
        "texts": [{ "text": "Olá *mundo*", "start": 0.2, "duration": 2, "style": "Destaque amarelo", "anim_in": "grow" }],
        "audio": [{ "file": a.display().to_string(), "from": 5, "to": 9, "volume": 40 }],
        "markers": [{ "time": 1, "name": "gancho" }],
        "out": out.display().to_string(), "project": proj.display().to_string(), "quality": "medium"
    });
    let map = args.as_object().unwrap().clone();
    let tool = crate::ops::TOOLS.iter().find(|t| t.name == "video_compose").unwrap();
    let ctx = crate::ops::Ctx { progress: &|_| {}, cancelled: &|| false, log: &|_| {} };
    let r = (tool.run)(&crate::ops::Args(&map), &ctx).unwrap();
    println!("{r}");
    let m = crate::vmedia::probe(&out).unwrap();
    assert_eq!((m.w, m.h), (1080, 1920));
    assert!((m.dur - 4.6).abs() < 0.15, "{}", m.dur);
    let p = Project::load(&proj).unwrap();
    assert_eq!(p.main.len(), 2);
    assert_eq!(p.markers.len(), 1);
    let info = crate::vcompose::info(Some(&proj.display().to_string())).unwrap();
    assert_eq!(info["clips"].as_array().unwrap().len(), 2);
}

/// Velocidade da prévia com um vídeo de verdade (CONVER_VIDEO_BENCH=<arquivo>).
#[test]
#[ignore]
fn video_preview_speed() {
    let Ok(f) = std::env::var("CONVER_VIDEO_BENCH") else { return };
    let f = PathBuf::from(f);
    let m = crate::vmedia::probe(&f).unwrap();
    for (w, h) in [(832u32, 468u32), (1280, 720)] {
        let want = crate::vplay::Want { path: f.clone(), src0: 600.0, speed: 1.0, fps: m.fps, w, h, color: Color::default(), hw: false };
        let mut pl = crate::vplay::Player::default();
        let t = std::time::Instant::now();
        let mut n = 0;
        let mut last: Option<std::sync::Arc<crate::vplay::Frame>> = None;
        let mut first = None;
        // pede adiantado: mede quantos quadros por segundo o decodificador entrega
        while t.elapsed().as_secs_f64() < 4.0 {
            let local = n as f64 / m.fps as f64;
            if let Some(fr) = pl.playing_frame(1, &want, local) {
                if last.as_ref().is_none_or(|l| !std::sync::Arc::ptr_eq(l, &fr)) {
                    first.get_or_insert(t.elapsed().as_secs_f64());
                    n += 1;
                    last = Some(fr);
                    continue;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let el = t.elapsed().as_secs_f64() - first.unwrap_or(0.0);
        println!("{w}x{h}: primeiro quadro em {:.0} ms, {:.0} quadros/s (o vídeo tem {} qps)", first.unwrap_or(0.0) * 1000.0, n as f64 / el, m.fps);
        // quadro parado
        let ctx = eframe::egui::Context::default();
        let t = std::time::Instant::now();
        loop {
            if pl.still(&ctx, 9, &want, 1234.5).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        println!("  quadro parado: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    }
}

/// Cópia leve de um vídeo de verdade e o quadro parado depois dela (CONVER_VIDEO_BENCH=<arquivo>).
#[test]
#[ignore]
fn video_proxy_speed() {
    let Ok(f) = std::env::var("CONVER_VIDEO_BENCH") else { return };
    let f = PathBuf::from(f);
    let m = crate::vmedia::probe(&f).unwrap();
    let t = std::time::Instant::now();
    crate::vmedia::request(&m);
    while crate::vmedia::playable(&f) == f && t.elapsed().as_secs() < 1200 {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let px = crate::vmedia::playable(&f);
    println!("cópia leve em {:.0} s ({} de vídeo): {}", t.elapsed().as_secs_f64(), crate::video::fmt_time(m.dur), px.display());
    let ctx = eframe::egui::Context::default();
    let pl = crate::vplay::Player::default();
    for (i, at) in [1234.5, 77.0, 2400.2, 1900.0].into_iter().enumerate() {
        let want = crate::vplay::Want { path: px.clone(), src0: 0.0, speed: 1.0, fps: m.fps, w: 832, h: 468, color: Color::default(), hw: false };
        let t = std::time::Instant::now();
        while pl.still_at(&ctx, 20 + i as u64, &want, at).is_none_or(|(_, a)| (a - at).abs() > 0.1) {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        println!("  quadro parado em {at} s: {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    }
}

#[test]
fn video_export_crop_rotate_blur() {
    let d = dir();
    let a = sample(&d, "a.mp4", 10, 640, 360, "red", 440);
    let mut p = Project::new(1080, 1920, 30.0);
    let m = media(&mut p, &a);
    p.insert_clip(m, 0, Some((1.0, 3.0)), 5.0);
    p.insert_clip(m, 1, Some((4.0, 6.0)), 5.0);
    {
        let c = &mut p.main[0];
        c.fill = false;
        c.blur_bg = true;
        c.crop = [0.1, 0.0, 0.1, 0.05];
    }
    {
        let c = &mut p.main[1];
        c.rotate = 90;
        c.flip_h = true;
    }
    assert_eq!(p.main[1].frame_size(640, 360), (360.0, 640.0));
    let out = d.join("recorte.mp4");
    let o = crate::vexport::Opts { out: out.clone(), quality: crate::vexport::Quality::Media, kind: crate::vexport::OutKind::Video, range: None, gpu: false, height: Some(1280) };
    let (msg, f) = crate::vexport::export(&p, &o, &|_| {}, &|| false).unwrap();
    println!("{msg}");
    let r = crate::vmedia::probe(&f).unwrap();
    assert_eq!((r.w, r.h), (720, 1280), "resolução pedida");
    assert!((r.dur - 4.0).abs() < 0.15);
    // fundo desfocado: o topo (fora do quadro) não é preto
    let fr = crate::video::frame_at(&f, 0.5, None).unwrap();
    let top = fr.get_pixel(360, 60).0;
    assert!(top[0] as u32 + top[1] as u32 + top[2] as u32 > 40, "fundo desfocado em vez de barra preta: {top:?}");
}

/// Todos os ícones desenham algo; a folha de contato vai para a pasta temporária (para revisar o desenho).
#[test]
fn icons_render_all() {
    let px = 48u32;
    let cols = 12u32;
    let n = crate::ico::ICONS.len() as u32;
    let rows = n.div_ceil(cols);
    let mut sheet = image::RgbaImage::from_pixel(cols * (px + 16), rows * (px + 16), image::Rgba([32, 32, 32, 255]));
    for (i, (name, _)) in crate::ico::ICONS.iter().enumerate() {
        let pm = crate::ico::raster(name, px).unwrap_or_else(|| panic!("{name} não desenhou"));
        let ink = pm.data().chunks_exact(4).filter(|p| p[3] > 100).count();
        assert!(ink > 20, "{name}: quase vazio ({ink})");
        let (x0, y0) = ((i as u32 % cols) * (px + 16) + 8, (i as u32 / cols) * (px + 16) + 8);
        for y in 0..px {
            for x in 0..px {
                let a = pm.data()[((y * px + x) * 4 + 3) as usize];
                if a > 0 {
                    let v = 32 + (a as u32 * (235 - 32) / 255) as u8;
                    sheet.put_pixel(x0 + x, y0 + y, image::Rgba([v, v, v, 255]));
                }
            }
        }
    }
    let f = std::env::temp_dir().join("conver_icones.png");
    sheet.save(&f).unwrap();
    println!("{} ícones: {}", n, f.display());
    let names: Vec<&str> = crate::ico::ICONS.iter().map(|(n, _)| *n).collect();
    println!("{}", names.join(" "));
}
