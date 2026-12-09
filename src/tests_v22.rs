//! Editor de imagens por camadas (`photo.rs`).

use crate::photo::*;
use image::{Rgba, RgbaImage};

fn px(pm: &tiny_skia::Pixmap, x: u32, y: u32) -> [u8; 4] {
    let c = pm.pixel(x, y).unwrap().demultiply();
    [c.red(), c.green(), c.blue(), c.alpha()]
}

fn shape(doc: &mut Doc, kind: ShapeKind, fill: [u8; 4], x: f32, y: f32, w: f32, h: f32) -> u64 {
    let id = doc.new_id();
    doc.layers.push(Layer::new(id, "forma", Content::Shape { kind, fill: Some(Fill::Solid(fill)), stroke: None, radius: 0.0 }, x, y, w, h));
    id
}

#[test]
fn photo_layers_and_transforms() {
    let mut assets = Assets::new();
    let img = RgbaImage::from_fn(200, 100, |x, _| Rgba([(x % 256) as u8, 50, 90, 255]));
    let doc = Doc::from_image(&img, "foto", &mut assets);
    let out = flatten(&doc, &assets);
    assert_eq!(out.dimensions(), (200, 100));
    let diff = out.pixels().zip(img.pixels()).map(|(a, b)| (a.0[0] as i32 - b.0[0] as i32).abs()).max().unwrap();
    assert!(diff <= 1, "abrir e exportar sem mexer não muda a imagem ({diff})");

    let mut l = Layer::new(1, "x", Content::Shape { kind: ShapeKind::Rect, fill: None, stroke: None, radius: 0.0 }, 100.0, 50.0, 40.0, 20.0);
    assert!(l.contains([119.0, 59.0]) && !l.contains([125.0, 50.0]));
    l.angle = 90.0;
    assert!(l.contains([100.0, 68.0]) && !l.contains([115.0, 50.0]), "girada 90°, a caixa fica em pé");
    let b = l.bounds();
    assert!((b[2] - b[0] - 20.0).abs() < 0.01 && (b[3] - b[1] - 40.0).abs() < 0.01, "{b:?}");
    let loc = l.to_local([100.0, 30.0]).unwrap();
    assert!((loc[0]).abs() < 0.01 && (loc[1] - 10.0).abs() < 0.01, "{loc:?}");

    // alinhar e distribuir
    let mut d = Doc::new(300, 200, Some([255; 4]));
    let a = shape(&mut d, ShapeKind::Rect, [255, 0, 0, 255], 50.0, 50.0, 20.0, 20.0);
    let b = shape(&mut d, ShapeKind::Rect, [0, 255, 0, 255], 120.0, 80.0, 40.0, 20.0);
    let c = shape(&mut d, ShapeKind::Rect, [0, 0, 255, 255], 260.0, 150.0, 20.0, 20.0);
    align(&mut d, &[a], Align::Right);
    assert!((d.layer(a).unwrap().bounds()[2] - 300.0).abs() < 0.01, "sozinha: alinha na tela");
    align(&mut d, &[a, b, c], Align::Top);
    let tops: Vec<f32> = [a, b, c].iter().map(|i| d.layer(*i).unwrap().bounds()[1]).collect();
    assert!(tops.iter().all(|t| (t - 40.0).abs() < 0.01), "várias: alinha entre elas {tops:?}");
    // a: 280..300 | b: 100..140 | c: 250..270 → distribui entre a mais à esquerda e a mais à direita
    distribute(&mut d, &[a, b, c], true);
    let mut xs: Vec<[f32; 4]> = [a, b, c].iter().map(|i| d.layer(*i).unwrap().bounds()).collect();
    xs.sort_by(|p, q| p[0].total_cmp(&q[0]));
    let g1 = xs[1][0] - xs[0][2];
    let g2 = xs[2][0] - xs[1][2];
    assert!((g1 - g2).abs() < 0.01, "espaços iguais {g1} {g2}");
}

#[test]
fn photo_text_shapes_blend_effects() {
    let mut assets = Assets::new();
    let mut d = Doc::new(400, 300, Some([255, 255, 255, 255]));
    // texto quebra na largura da caixa: caixa estreita = mais alta
    let content = |text: &str| Content::Text { text: text.into(), font: "Arial".into(), size: 40.0, bold: true, fill: Fill::Solid([0, 0, 0, 255]), align: TextAlign::Center, spacing: 1.0, accent: None, spans: Vec::new() };
    let id = d.new_id();
    d.layers.push(Layer::new(id, "texto", content("Olá mundo de novo"), 200.0, 80.0, 360.0, 0.0));
    let wide = d.layer(id).unwrap().height();
    d.layer_mut(id).unwrap().w = 120.0;
    let narrow = d.layer(id).unwrap().height();
    assert!(narrow > wide * 2.0, "{wide} {narrow}");
    assert!(text_natural_width("Olá", "Arial", 40.0, true) > 50.0);
    d.layer_mut(id).unwrap().w = 360.0;
    let out = flatten(&d, &assets);
    let dark = (20..380).flat_map(|x| (55..105).map(move |y| (x, y))).filter(|&(x, y)| out.get_pixel(x, y).0[0] < 80).count();
    assert!(dark > 400, "o texto aparece ({dark})");

    // formas, opacidade e multiplicar
    let r = shape(&mut d, ShapeKind::Rect, [255, 0, 0, 255], 100.0, 220.0, 80.0, 60.0);
    let e = shape(&mut d, ShapeKind::Ellipse, [0, 0, 255, 255], 300.0, 220.0, 80.0, 60.0);
    let out = flatten(&d, &assets);
    assert_eq!(out.get_pixel(100, 220).0, [255, 0, 0, 255]);
    assert_eq!(out.get_pixel(262, 192).0, [255, 255, 255, 255], "canto fora da elipse");
    d.layer_mut(r).unwrap().opacity = 0.5;
    d.layer_mut(e).unwrap().blend = Blend::Multiply;
    let out = flatten(&d, &assets);
    let p = out.get_pixel(100, 220).0;
    assert!((p[1] as i32 - 128).abs() <= 3, "meia opacidade sobre branco: {p:?}");
    // multiplicar azul sobre branco = azul; sobre o vermelho seria preto
    d.layer_mut(e).unwrap().cx = 130.0;
    let out = flatten(&d, &assets);
    let q = out.get_pixel(120, 220).0;
    assert!(q[0] < 140 && q[2] < 140, "multiplicar escurece onde cruza: {q:?}");

    // contorno e sombra
    let mut d2 = Doc::new(200, 200, None);
    let s = shape(&mut d2, ShapeKind::Rect, [0, 200, 0, 255], 100.0, 100.0, 60.0, 60.0);
    d2.layer_mut(s).unwrap().outline = Some(Outline { color: [255, 255, 0, 255], width: 6.0 });
    let out = flatten(&d2, &assets);
    assert_eq!(out.get_pixel(67, 100).0, [255, 255, 0, 255], "contorno por fora da forma");
    assert_eq!(out.get_pixel(60, 100).0[3], 0, "e só até a largura dele");
    d2.layer_mut(s).unwrap().outline = None;
    d2.layer_mut(s).unwrap().shadow = Some(Shadow { color: [0, 0, 0, 255], dx: 20.0, dy: 20.0, blur: 0.0 });
    let out = flatten(&d2, &assets);
    assert!(out.get_pixel(145, 145).0[3] > 200 && out.get_pixel(145, 145).0[1] < 20, "sombra deslocada");
    let _ = &mut assets;
}

#[test]
fn photo_painting_tools() {
    let mut assets = Assets::new();
    let mut d = Doc::new(100, 100, Some([255; 4]));
    let id = d.new_paint_layer("pintura", &mut assets, None);
    let Content::Image { asset } = d.layer(id).unwrap().content else { panic!() };
    let base = assets[&asset].clone();
    let painted = brush(&base, &[[10.0, 50.0], [90.0, 50.0]], [255, 0, 0, 255], 10.0, 1.0, false);
    assert_eq!(px(&painted, 50, 50), [255, 0, 0, 255]);
    assert_eq!(px(&painted, 50, 20)[3], 0);
    let erased = brush(&painted, &[[50.0, 30.0], [50.0, 70.0]], [0, 0, 0, 255], 10.0, 1.0, true);
    assert_eq!(px(&erased, 50, 50)[3], 0, "a borracha apaga só a camada");
    assert_eq!(px(&erased, 20, 50), [255, 0, 0, 255]);
    // balde enche a área transparente de cima, sem passar pela linha
    let filled = flood_fill(&painted, [50.0, 10.0], [0, 0, 255, 255], 0.1);
    assert_eq!(px(&filled, 50, 10), [0, 0, 255, 255]);
    assert_eq!(px(&filled, 50, 50), [255, 0, 0, 255]);
    let g = gradient_fill(&base, [0.0, 0.0], [100.0, 0.0], [0, 0, 0, 255], [255, 255, 255, 255]);
    assert!(px(&g, 5, 5)[0] < 30 && px(&g, 95, 5)[0] > 225);
    // mapeia a tela para a imagem mesmo com a camada girada
    let mut l = d.layer(id).unwrap().clone();
    l.angle = 180.0;
    let p = to_pixel(&l, &base, [10.0, 10.0]).unwrap();
    assert!((p[0] - 90.0).abs() < 0.01 && (p[1] - 90.0).abs() < 0.01, "{p:?}");
}

#[test]
fn photo_canvas_project_export() {
    let mut assets = Assets::new();
    let mut d = Doc::new(200, 100, None);
    let r = shape(&mut d, ShapeKind::Rect, [255, 0, 0, 255], 150.0, 50.0, 20.0, 20.0);
    let img = RgbaImage::from_pixel(30, 30, Rgba([0, 128, 0, 255]));
    let im = d.insert_image(&img, "logo", &mut assets);
    d.layer_mut(im).unwrap().cx = 40.0;
    d.crop([100.0, 0.0, 200.0, 100.0]);
    assert_eq!((d.width, d.height), (100, 100));
    assert!((d.layer(r).unwrap().cx - 50.0).abs() < 0.01, "o recorte não move nada na imagem");
    d.resize_canvas(200, 100);
    assert!((d.layer(r).unwrap().cx - 100.0).abs() < 0.01, "aumentar a tela mantém no centro");
    let before = flatten(&d, &assets);

    let dir = std::env::temp_dir().join("conver_editor_teste");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let proj = dir.join("arte.conver");
    save_project(&d, &assets, &proj).unwrap();
    let mut other = Assets::new();
    let back = load_project(&proj, &mut other).unwrap();
    assert_eq!(back.layers.len(), 2);
    assert_eq!(flatten(&back, &other), before, "o projeto volta igual");
    assert!(load_project(&dir.join("nada.conver"), &mut other).is_err());

    let jpg = dir.join("arte.jpg");
    export(&d, &assets, &jpg, 92).unwrap();
    let j = image::open(&jpg).unwrap().to_rgba8();
    assert!(j.get_pixel(2, 2).0[0] > 245, "JPG: fundo transparente vira branco");
    let png = dir.join("arte.png");
    export(&d, &assets, &png, 92).unwrap();
    assert_eq!(image::open(&png).unwrap().to_rgba8().get_pixel(2, 2).0[3], 0, "PNG mantém transparente");
    assert!(output_path(&dir.join("foto.jpg"), "_editada", "png").ends_with("foto_editada.png"));
}

#[test]
fn photo_preview_speed() {
    let mut assets = Assets::new();
    let img = RgbaImage::from_fn(3000, 2000, |x, y| Rgba([(x % 256) as u8, (y % 256) as u8, 100, 255]));
    let mut d = Doc::from_image(&img, "foto", &mut assets);
    d.layers[0].adjust.contrast = 0.3;
    d.layers[0].adjust.saturation = 0.2;
    for i in 0..4 {
        let id = shape(&mut d, ShapeKind::Rect, [255, 0, 0, 200], 500.0 + i as f32 * 400.0, 600.0, 300.0, 200.0);
        d.layer_mut(id).unwrap().shadow = Some(Shadow { color: [0, 0, 0, 160], dx: 10.0, dy: 10.0, blur: 12.0 });
    }
    let id = d.new_id();
    d.layers.push(Layer::new(id, "t", Content::Text { text: "Título grande".into(), font: "Impact".into(), size: 160.0, bold: false, fill: Fill::Solid([255; 4]), align: TextAlign::Center, spacing: 1.0, accent: None, spans: Vec::new() }, 1500.0, 1400.0, 2000.0, 0.0));
    d.layers.last_mut().unwrap().outline = Some(Outline { color: [0, 0, 0, 255], width: 10.0 });
    let s = 1600.0 / 3000.0;
    let mut cache = RenderCache::default();
    let t = std::time::Instant::now();
    let _ = render(&d, &assets, s, &mut cache);
    let first = t.elapsed().as_millis();
    // mexer numa camada só refaz ela
    d.layers[2].cx += 50.0;
    let t = std::time::Instant::now();
    let _ = render(&d, &assets, s, &mut cache);
    let moved = t.elapsed().as_millis();
    d.layers[0].adjust.exposure = 0.3;
    let t = std::time::Instant::now();
    let _ = render(&d, &assets, s, &mut cache);
    let adjusted = t.elapsed().as_millis();
    println!("prévia 1600×1067 com 6 camadas: {first} ms; mover uma: {moved} ms; mudar um ajuste da foto: {adjusted} ms");
    assert!(adjusted < 400, "ajuste lento demais: {adjusted} ms");
    assert!(moved < 400, "lento demais: {moved} ms");
}

#[test]
fn photo_installed_fonts() {
    let all = families();
    println!("{} famílias de fontes", all.len());
    assert!(all.len() > 40, "as fontes do Windows: {}", all.len());
    let arial = all.iter().find(|f| f.name == "Arial").expect("Arial");
    assert!(arial.has_bold(), "Arial Bold vira o negrito da Arial");
    assert!(!all.iter().any(|f| f.name.ends_with(" Bold") || f.name.ends_with(" Italic")), "estilos ficam dentro da família");
    // o texto muda com a fonte
    let mut assets = Assets::new();
    let draw = |font: &str| {
        let mut d = Doc::new(300, 100, Some([255; 4]));
        let id = d.new_id();
        d.layers.push(Layer::new(id, "t", Content::Text { text: "Conver".into(), font: font.into(), size: 60.0, bold: false, fill: Fill::Solid([0, 0, 0, 255]), align: TextAlign::Center, spacing: 1.0, accent: None, spans: Vec::new() }, 150.0, 50.0, 300.0, 0.0));
        flatten(&d, &assets)
    };
    assert_ne!(draw("Arial"), draw("Impact"));
    assert_eq!(draw("Fonte Que Não Existe"), draw(DEFAULT_FONT), "fonte que sumiu: usa a padrão");
    let _ = &mut assets;
}

#[test]
fn photo_selection_masks_effects() {
    let mut assets = Assets::new();
    // seleções e operações
    let mut s = Selection::rect(100, 100, [10.0, 10.0, 50.0, 50.0]);
    assert_eq!(s.bounds(), Some([10, 10, 50, 50]));
    s.combine(&Selection::ellipse(100, 100, [60.0, 60.0, 90.0, 90.0]), SelOp::Add);
    assert!(s.mask[75 * 100 + 75] == 255 && s.mask[30 * 100 + 30] == 255);
    s.combine(&Selection::rect(100, 100, [0.0, 0.0, 30.0, 30.0]), SelOp::Subtract);
    assert_eq!(s.mask[20 * 100 + 20], 0);
    assert_eq!(s.mask[40 * 100 + 40], 255);
    let lasso = Selection::lasso(100, 100, &[[10.0, 10.0], [90.0, 10.0], [50.0, 90.0]]);
    assert!(lasso.mask[30 * 100 + 50] == 255 && lasso.mask[80 * 100 + 15] == 0);
    let mut inv = lasso.clone();
    inv.invert();
    assert_eq!(inv.mask[80 * 100 + 15], 255);
    // contorno: um retângulo vira as 4 bordas, em pixels da imagem, em qualquer escala
    let r = Selection::rect(100, 100, [20.0, 30.0, 60.0, 70.0]);
    let mut lines = r.outline(1.0);
    lines.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(lines, vec![[20.0, 30.0, 20.0, 70.0], [20.0, 30.0, 60.0, 30.0], [20.0, 70.0, 60.0, 70.0], [60.0, 30.0, 60.0, 70.0]]);
    assert_eq!(r.outline(0.5).len(), 4);
    assert!(s.outline(0.5).len() >= 4, "a borda da seleção aparece");

    // varinha: só a área vermelha, sem atravessar
    let mut img = RgbaImage::from_pixel(60, 30, Rgba([255, 255, 255, 255]));
    for y in 0..30 {
        for x in 0..20 {
            img.put_pixel(x, y, Rgba([250, 10, 10, 255]));
            img.put_pixel(x + 40, y, Rgba([250, 10, 10, 255]));
        }
    }
    let pm = pixmap_from_rgba(&img);
    let w = magic_wand(&pm, [5.0, 5.0], 0.1, true);
    assert!(w.mask[5 * 60 + 10] == 255 && w.mask[5 * 60 + 30] == 0 && w.mask[5 * 60 + 50] == 0);
    let all = magic_wand(&pm, [5.0, 5.0], 0.1, false);
    assert_eq!(all.mask[5 * 60 + 50], 255, "sem contíguo pega as duas áreas");

    // seleção numa camada; copiar e apagar
    let mut d = Doc::from_image(&img, "foto", &mut assets);
    let l = d.layers[0].clone();
    let Content::Image { asset } = l.content else { panic!() };
    let a = assets[&asset].clone();
    let sel = Selection::rect(60, 30, [0.0, 0.0, 30.0, 30.0]);
    let weights = selection_in_layer(&sel, &l, a.width(), a.height());
    assert!(weights[5 * 60 + 10] == 255 && weights[5 * 60 + 45] == 0);
    let cut = keep_selected(&a, &weights, false);
    assert_eq!(cut.pixel(10, 5).unwrap().alpha(), 0);
    assert_eq!(cut.pixel(45, 5).unwrap().alpha(), 255);
    let painted = brush(&a, &[[0.0, 15.0], [60.0, 15.0]], [0, 0, 255, 255], 6.0, 1.0, false);
    let only_sel = blend_masked(&a, &painted, &weights);
    assert!(only_sel.pixel(10, 15).unwrap().blue() > 200, "pinta dentro da seleção");
    assert!(only_sel.pixel(45, 15).unwrap().blue() < 30, "e não fora dela");

    // máscara de camada esconde onde é transparente
    let m = new_mask(&l, &assets, Some(&sel));
    let mid = add_asset(&mut assets, m);
    d.layers[0].mask = Some(mid);
    let out = flatten(&d, &assets);
    assert_eq!(out.get_pixel(10, 5).0[3], 255);
    assert_eq!(out.get_pixel(45, 5).0[3], 0, "a máscara esconde fora da seleção");

    // máscara de recorte: a de cima só aparece em cima da base
    let mut c = Doc::new(100, 100, None);
    let base = c.new_id();
    c.layers.push(Layer::new(base, "base", Content::Shape { kind: ShapeKind::Rect, fill: Some(Fill::Solid([0, 0, 0, 255])), stroke: None, radius: 0.0 }, 25.0, 50.0, 50.0, 100.0));
    let top = c.new_id();
    let mut t = Layer::new(top, "cima", Content::Shape { kind: ShapeKind::Rect, fill: Some(Fill::Solid([255, 0, 0, 255])), stroke: None, radius: 0.0 }, 50.0, 50.0, 100.0, 100.0);
    t.clip = true;
    c.layers.push(t);
    let out = flatten(&c, &assets);
    assert_eq!(out.get_pixel(20, 50).0, [255, 0, 0, 255], "aparece onde a base tem pixels");
    assert_eq!(out.get_pixel(80, 50).0[3], 0, "e só ali");

    // brilho, desfoque, grupos
    let mut g = Doc::new(100, 100, None);
    let id = g.new_id();
    let mut r = Layer::new(id, "r", Content::Shape { kind: ShapeKind::Rect, fill: Some(Fill::Solid([0, 255, 0, 255])), stroke: None, radius: 0.0 }, 50.0, 50.0, 40.0, 40.0);
    r.glow = Some(Glow { color: [255, 255, 0, 255], size: 10.0 });
    g.layers.push(r);
    let out = flatten(&g, &assets);
    assert!(out.get_pixel(26, 50).0[3] > 60, "brilho em volta");
    g.layers[0].glow = None;
    g.layers[0].blur = 6.0;
    let out = flatten(&g, &assets);
    let edge = out.get_pixel(30, 50).0[3];
    assert!(edge > 40 && edge < 220, "borda desfocada: {edge}");
    let id2 = g.new_id();
    g.layers.push(Layer::new(id2, "s", Content::Shape { kind: ShapeKind::Ellipse, fill: Some(Fill::Solid([0; 4])), stroke: None, radius: 0.0 }, 10.0, 10.0, 10.0, 10.0));
    let id3 = g.new_id();
    g.layers.insert(0, Layer::new(id3, "fundo", Content::Shape { kind: ShapeKind::Rect, fill: Some(Fill::Solid([9; 4])), stroke: None, radius: 0.0 }, 50.0, 50.0, 100.0, 100.0));
    let gid = g.group_layers(&[id3, id2], "Grupo").unwrap();
    let order: Vec<u64> = g.layers.iter().map(|l| l.id).collect();
    assert_eq!(order, vec![id, id3, id2], "o grupo fica no lugar da camada mais alta");
    g.groups[0].visible = false;
    assert!(!g.shown(g.layer(id2).unwrap()) && g.shown(g.layer(id).unwrap()));
    g.ungroup(gid);
    assert!(g.groups.is_empty() && g.layers.iter().all(|l| l.group.is_none()));

    // retoque: clarear só onde o pincel passa
    let gray = pixmap_from_rgba(&RgbaImage::from_pixel(40, 40, Rgba([100, 100, 100, 255])));
    let eff = retouch_effect(&gray, Retouch::Dodge, 2.0);
    let wts = stroke_weights(40, 40, &[[0.0, 20.0], [40.0, 20.0]], 6.0, 1.0);
    let res = blend_masked(&gray, &eff, &wts);
    assert!(res.pixel(20, 20).unwrap().red() > 120 && res.pixel(20, 5).unwrap().red() == 100);

    // exportar em outro tamanho
    let big = RgbaImage::from_pixel(200, 100, Rgba([255, 0, 0, 255]));
    let sq = fit_to(&big, 100, 100, false, None);
    assert_eq!(sq.get_pixel(50, 10).0[3], 0, "caber: sobra borda");
    let sq = fit_to(&big, 100, 100, true, None);
    assert_eq!(sq.get_pixel(50, 10).0, [255, 0, 0, 255], "preencher: corta");

    // o projeto guarda as máscaras
    let dir = std::env::temp_dir().join("conver_editor_mascara");
    let _ = std::fs::create_dir_all(&dir);
    save_project(&d, &assets, &dir.join("m.conver")).unwrap();
    let mut other = Assets::new();
    let back = load_project(&dir.join("m.conver"), &mut other).unwrap();
    assert_eq!(flatten(&back, &other), flatten(&d, &assets));
}

#[test]
fn photo_refine_and_magnetic_lasso() {
    // suavizar, expandir e contrair
    let mut s = Selection::rect(100, 100, [30.0, 30.0, 70.0, 70.0]);
    s.grow(5.0);
    assert_eq!(s.mask[50 * 100 + 26], 255, "expandiu 5 px");
    assert_eq!(s.mask[50 * 100 + 22], 0);
    s.grow(-10.0);
    assert_eq!(s.mask[50 * 100 + 33], 0, "contraiu 10 px");
    assert_eq!(s.mask[50 * 100 + 37], 255);
    let mut f = Selection::rect(100, 100, [30.0, 30.0, 70.0, 70.0]);
    f.feather(4.0);
    let v = f.mask[50 * 100 + 30];
    assert!(v > 40 && v < 220, "borda suave: {v}");
    assert_eq!(f.mask[50 * 100 + 50], 255);

    // laço magnético: entre dois cantos de um quadrado escuro, o caminho segue a borda dele
    let img = RgbaImage::from_fn(200, 200, |x, y| if (50..150).contains(&x) && (50..150).contains(&y) { Rgba([20, 20, 20, 255]) } else { Rgba([235, 235, 235, 255]) });
    let map = EdgeMap::new(&pixmap_from_rgba(&img), 1.0);
    let snapped = map.snap([56.0, 100.0], 10.0);
    assert!((snapped[0] - 50.0).abs() <= 2.5, "gruda na borda: {snapped:?}");
    let path = map.path([50.0, 52.0], [148.0, 148.0]);
    let off_edge = path.iter().filter(|p| {
        let near_x = (p[0] - 50.0).abs() < 3.0 || (p[0] - 150.0).abs() < 3.0;
        let near_y = (p[1] - 50.0).abs() < 3.0 || (p[1] - 150.0).abs() < 3.0;
        !(near_x || near_y)
    }).count();
    assert!(off_edge * 10 < path.len(), "o caminho anda pela borda, não pela diagonal ({off_edge} de {})", path.len());
}

#[test]
fn photo_live_brush_fast_and_same() {
    use std::sync::Arc;
    let mut assets = Assets::new();
    let img = RgbaImage::from_fn(4000, 3000, |x, y| Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255]));
    let mut d = Doc::from_image(&img, "foto", &mut assets);
    let id = d.layers[0].id;
    let Content::Image { asset } = d.layers[0].content else { panic!() };
    let s = 2048.0 / 4000.0;
    let mut cache = RenderCache::default();
    let _ = render(&d, &assets, s, &mut cache);
    // como a tela faz: cópia de trabalho com as reduções da original
    let base = assets[&asset].clone();
    let temp = add_asset(&mut assets, (*base).clone());
    cache.alias(asset, temp, &base);
    d.layer_mut(id).unwrap().content = Content::Image { asset: temp };
    let points: Vec<[f32; 2]> = (0..80).map(|i| [300.0 + i as f32 * 40.0, 1500.0 + (i as f32 * 0.3).sin() * 600.0]).collect();
    let mut live = LiveStroke::new(base.clone(), LiveMode::Paint([255, 0, 0]), 60.0, 0.7, None, None);
    let t = std::time::Instant::now();
    let mut worst = 0u128;
    for p in &points {
        let t1 = std::time::Instant::now();
        let arc = assets.get_mut(&temp).unwrap();
        cache.release(temp, arc);
        let work = Arc::make_mut(arc);
        let r = live.add(work, *p).expect("mexeu");
        cache.patch(id, temp, work, r);
        let _ = render(&d, &assets, s, &mut cache);
        worst = worst.max(t1.elapsed().as_millis());
    }
    let each = t.elapsed().as_millis() / points.len() as u128;
    println!("pincel numa foto 4000×3000: {each} ms por trecho (pior {worst} ms)");
    assert!(each < 45, "pincel lento: {each} ms por trecho");
    // o mesmo que o traço inteiro de uma vez
    let whole = brush(&base, &points, [255, 0, 0, 255], 60.0, 0.7, false);
    let live_px = &assets[&temp];
    // só a suavização da borda pode mudar um pouco onde um trecho encontra o outro
    let painted = whole.data().iter().zip(base.data()).filter(|(a, b)| a != b).count();
    let off = whole.data().iter().zip(live_px.data()).filter(|(a, b)| (**a as i32 - **b as i32).abs() > 8).count();
    println!("pincelada: {off} de {painted} valores pintados destoam");
    assert!(off * 200 < painted, "pincelada ao vivo diferente do traço inteiro: {off} de {painted}");
    // e a prévia remendada igual a uma feita do zero
    let patched = render(&d, &assets, s, &mut cache);
    let fresh = render(&d, &assets, s, &mut RenderCache::default());
    let mut big = 0;
    for (a, b) in patched.data().iter().zip(fresh.data()) {
        if (*a as i32 - *b as i32).abs() > 24 {
            big += 1;
        }
    }
    assert!(big * 1000 < patched.data().len(), "prévia remendada destoa: {big} valores");
    // borracha e retoque também
    let mut work = (*base).clone();
    let mut er = LiveStroke::new(base.clone(), LiveMode::Erase, 40.0, 1.0, None, None);
    er.add(&mut work, [100.0, 100.0]);
    er.add(&mut work, [200.0, 100.0]);
    assert_eq!(work.pixel(150, 100).unwrap().alpha(), 0, "a borracha apaga");
    assert_eq!(work.pixel(150, 200).unwrap().alpha(), 255);
}

#[test]
fn photo_merge_lock_alpha_soft_brush() {
    use std::sync::Arc;
    let mut assets = Assets::new();
    // juntar: forma em cima de uma imagem; a de cima passa da tela e não pode ser cortada
    let img = RgbaImage::from_pixel(100, 80, Rgba([0, 0, 255, 255]));
    let mut d = Doc::from_image(&img, "fundo", &mut assets);
    let bottom = d.layers[0].id;
    d.layers[0].opacity = 0.5;
    let top = shape(&mut d, ShapeKind::Rect, [255, 0, 0, 255], 100.0, 40.0, 40.0, 20.0);
    let before = render(&d, &assets, 1.0, &mut RenderCache::default());
    let merged = merge_layers(&mut d, &mut assets, &[bottom, top]).expect("juntou");
    assert_eq!(d.layers.len(), 1);
    let l = d.layer(merged).unwrap();
    assert!(l.is_image() && l.opacity == 1.0 && l.name == "fundo");
    let b = l.bounds();
    assert!(b[2] >= 120.0, "a parte de fora da tela continua na camada: {b:?}");
    let after = render(&d, &assets, 1.0, &mut RenderCache::default());
    for (x, y) in [(10, 10), (90, 40), (85, 35), (50, 70)] {
        let (a, c) = (px(&before, x, y), px(&after, x, y));
        assert!(a.iter().zip(c).all(|(p, q)| (*p as i32 - q as i32).abs() <= 2), "{x},{y}: {a:?} × {c:?}");
    }
    // uma camada só não junta
    assert!(merge_layers(&mut d, &mut assets, &[merged]).is_none());

    // transparência travada: o pincel não pinta fora do que já existe
    let mut half = tiny_skia::Pixmap::new(40, 40).unwrap();
    half.fill_rect(tiny_skia::Rect::from_xywh(0.0, 0.0, 20.0, 40.0).unwrap(), &{
        let mut p = tiny_skia::Paint::default();
        p.set_color_rgba8(0, 255, 0, 255);
        p
    }, tiny_skia::Transform::identity(), None);
    let base = Arc::new(half);
    let mut work = (*base).clone();
    let mut live = LiveStroke::new(base.clone(), LiveMode::Paint([255, 0, 0]), 12.0, 1.0, None, None);
    live.keep_alpha = true;
    live.add(&mut work, [2.0, 20.0]);
    live.add(&mut work, [38.0, 20.0]);
    assert_eq!(px(&work, 10, 20), [255, 0, 0, 255], "pintou onde havia pixel");
    assert_eq!(px(&work, 30, 20)[3], 0, "fora continua transparente");
    let mut filled = flood_fill(&base, [5.0, 5.0], [0, 0, 255, 255], 1.0);
    keep_alpha(&base, &mut filled);
    assert_eq!(px(&filled, 30, 5)[3], 0);
    assert_eq!(px(&filled, 5, 5), [0, 0, 255, 255]);

    // dureza: suave cai aos poucos até a borda, firme fica cheio quase até ela
    let empty = Arc::new(tiny_skia::Pixmap::new(80, 40).unwrap());
    let stroke = |hard: f32| {
        let mut w = (*empty).clone();
        let mut l = LiveStroke::new(empty.clone(), LiveMode::Paint([0, 0, 0]), 30.0, 1.0, None, None);
        l.hardness = hard;
        l.add(&mut w, [40.0, 20.0]);
        w
    };
    let (soft, hard) = (stroke(0.0), stroke(1.0));
    assert_eq!(px(&hard, 40, 20)[3], 255);
    assert!(px(&hard, 52, 20)[3] == 255 && px(&hard, 56, 20)[3] == 0);
    assert!(px(&soft, 40, 20)[3] > 240);
    let (a1, a2) = (px(&soft, 46, 20)[3], px(&soft, 52, 20)[3]);
    assert!(a1 > a2 && a2 > 0 && a1 < 255, "suave: {a1} > {a2}");

    // contorno da camada vira seleção
    let mut d = Doc::new(60, 60, None);
    let s = shape(&mut d, ShapeKind::Ellipse, [255, 255, 255, 255], 30.0, 30.0, 20.0, 20.0);
    let sel = layer_selection(d.layer(s).unwrap(), &assets, 60, 60);
    assert_eq!(sel.mask[30 * 60 + 30], 255);
    assert_eq!(sel.mask[5 * 60 + 5], 0);
}

#[test]
fn photo_text_accent_styles_size_limit() {
    let assets = Assets::new();
    // destaque: a palavra entre asteriscos sai na outra cor, sem os asteriscos
    let (plain, hl) = markup("QUEM *MENTIU* AQUI", Some([255, 214, 10, 255]));
    assert_eq!(plain, "QUEM MENTIU AQUI");
    let hl = hl.unwrap();
    assert!(!hl[0] && hl[5] && hl[10] && !hl[11] && !hl[12]);
    assert_eq!(markup("a*b*", None).0, "a*b*", "sem cor de destaque o texto fica como está");
    let mut d = Doc::new(600, 120, Some([0, 0, 0, 255]));
    let id = d.new_id();
    let content = Content::Text { text: "AAAA *BBBB*".into(), font: "Arial".into(), size: 60.0, bold: true, fill: Fill::Solid([255, 255, 255, 255]), align: TextAlign::Left, spacing: 1.0, accent: Some([255, 0, 0, 255]), spans: Vec::new() };
    d.layers.push(Layer::new(id, "t", content, 300.0, 60.0, 600.0, 0.0));
    let pm = render(&d, &assets, 1.0, &mut RenderCache::default());
    let count = |x0: u32, x1: u32, f: &dyn Fn([u8; 4]) -> bool| (x0..x1).flat_map(|x| (0..120).map(move |y| (x, y))).filter(|(x, y)| f(px(&pm, *x, *y))).count();
    let red = |c: [u8; 4]| c[0] > 200 && c[1] < 60;
    let white = |c: [u8; 4]| c[0] > 200 && c[1] > 200;
    assert!(count(0, 150, &white) > 200 && count(0, 150, &red) == 0, "a 1ª palavra é branca");
    assert!(count(170, 600, &red) > 200 && count(170, 600, &white) < 20, "a 2ª é vermelha");

    // estilo: guarda o visual e aplica em outro tamanho, com os efeitos na proporção
    let mut src = d.layers[0].clone();
    src.outline = Some(Outline { color: [0, 0, 0, 255], width: 6.0 });
    let st = TextStyle::from_layer("Thumb", &src).unwrap();
    let mut dst = Layer::new(9, "u", Content::Text { text: "oi".into(), font: "Impact".into(), size: 120.0, bold: false, fill: Fill::Solid([0, 0, 255, 255]), align: TextAlign::Center, spacing: 1.2, accent: None, spans: Vec::new() }, 0.0, 0.0, 100.0, 0.0);
    st.apply(&mut dst);
    let Content::Text { font, bold, fill, size, accent, .. } = &dst.content else { panic!() };
    assert_eq!((font.as_str(), *bold, *size), ("Arial", true, 120.0));
    assert_eq!(*fill, Fill::Solid([255, 255, 255, 255]));
    assert_eq!(*accent, Some([255, 0, 0, 255]));
    assert_eq!(dst.outline.as_ref().unwrap().width, 12.0, "contorno cresce com a letra");

    // limite de tamanho: uma foto com ruído passa de 200 KB e volta cabendo
    let mut seed = 12345u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed & 255) as u8
    };
    let noisy = RgbaImage::from_fn(1280, 720, |_, _| Rgba([rnd(), rnd(), rnd(), 255]));
    let max = 200 * 1024;
    let (b, note) = encode_limited(noisy.clone(), crate::imaging::Fmt::Jpg, Some(max)).unwrap();
    assert!(b.len() as u64 <= max, "{} bytes", b.len());
    assert!(note.is_some());
    let (b, note) = encode_limited(noisy, crate::imaging::Fmt::Png, Some(max)).unwrap();
    assert!(b.len() as u64 <= max && note.unwrap().contains('×'));
    println!("limite: ok");
}

#[test]
fn photo_text_inline_layout() {
    use crate::photo_page::{letters, set_letters, word_at};
    // posição das letras: a 2ª linha começa embaixo, o cursor anda para a direita e o clique acha a letra
    let lay = text_layout("ab cd\nef", "Arial", 40.0, false, 1000.0, TextAlign::Left, 1.0);
    assert_eq!(lay.tops.len(), 2);
    assert_eq!(lay.caret(0), (0, 0.0));
    assert!(lay.caret(1).1 > 0.0 && lay.caret(2).1 > lay.caret(1).1);
    assert_eq!(lay.caret(5).0, 0, "a quebra fica no fim da 1ª linha");
    assert_eq!(lay.caret(6), (1, 0.0), "depois da quebra, começo da 2ª");
    assert_eq!(lay.caret(8).0, 1);
    let (_, x) = lay.caret(1);
    assert_eq!(lay.hit([x + 1.0, 5.0]), 1);
    assert_eq!(lay.hit([0.0, lay.line_h * 1.5]), 6);
    // texto que não cabe quebra e o cursor segue as linhas
    let lay = text_layout("aaaa bbbb", "Arial", 40.0, false, 100.0, TextAlign::Center, 1.0);
    assert_eq!(lay.tops.len(), 2);
    assert_eq!(lay.caret(5).0, 1);
    // "33333" quebrado em "3333" / "3": à direita da 1ª linha o cursor fica depois do 4º, no fim dela
    let lay = text_layout("33333", "Arial", 100.0, true, 230.0, TextAlign::Center, 1.0);
    assert_eq!(lay.tops.len(), 2);
    let y = lay.line_h / 2.0;
    assert_eq!(lay.hit_eol([1000.0, y]), (4, true));
    assert_eq!(lay.caret_at(4, true).0, 0);
    assert_eq!(lay.caret_at(4, false), lay.caret(4));
    assert_eq!(lay.caret(4).0, 1);
    assert_eq!(lay.hit_eol([-1000.0, y]), (0, false));
    assert_eq!(lay.hit_eol([1000.0, y + lay.line_h]), (5, false));
    // cores por trecho: duas cores diferentes no mesmo texto, cada uma no seu lugar
    let (yellow, blue) = ([255, 214, 10, 255], [0, 122, 255, 255]);
    let mut c = Content::Text { text: "QUEM MENTIU AQUI".into(), font: "Arial".into(), size: 40.0, bold: true, fill: Fill::Solid([255; 4]), align: TextAlign::Left, spacing: 1.0, accent: None, spans: Vec::new() };
    let mut cs = letters(&c);
    for ch in &mut cs[5..11] {
        ch.1 = Some(yellow);
    }
    for ch in &mut cs[12..16] {
        ch.1 = Some(blue);
    }
    set_letters(&mut c, &cs);
    let Content::Text { spans, .. } = &c else { panic!() };
    assert_eq!(spans, &vec![Span { from: 5, to: 11, color: yellow }, Span { from: 12, to: 16, color: blue }]);
    assert_eq!(letters(&c), cs);
    // destaque antigo com asteriscos vira cores por trecho
    let mut old = Content::Text { text: "QUEM *MENTIU* AQUI".into(), font: "Arial".into(), size: 40.0, bold: true, fill: Fill::Solid([255; 4]), align: TextAlign::Left, spacing: 1.0, accent: Some(yellow), spans: Vec::new() };
    normalize_colors(&mut old);
    let Content::Text { text, accent, spans, .. } = &old else { panic!() };
    assert_eq!((text.as_str(), *accent), ("QUEM MENTIU AQUI", None));
    assert_eq!(spans, &vec![Span { from: 5, to: 11, color: yellow }]);
    // digitar no painel: as cores andam junto
    let mut sp = vec![Span { from: 5, to: 11, color: yellow }];
    shift_spans("QUEM MENTIU AQUI", "OLHA QUEM MENTIU AQUI", &mut sp);
    assert_eq!((sp[0].from, sp[0].to), (10, 16));
    shift_spans("OLHA QUEM MENTIU AQUI", "OLHA QUEM MEN AQUI", &mut sp);
    assert_eq!((sp[0].from, sp[0].to), (10, 13));
    assert_eq!(word_at(&cs, 7), (5, 11));
    assert_eq!(word_at(&cs, 4), (0, 4));
}

#[test]
#[ignore] // usa o BiRefNet (224 MB)
fn photo_cut_detailed_speed() {
    let img = image::open(concat!(env!("CARGO_MANIFEST_DIR"), r"\docs\remover-fundo.png")).unwrap();
    let img = image::DynamicImage::ImageRgb8(image::imageops::resize(&img.to_rgb8(), 1280, 720, image::imageops::FilterType::Triangle));
    let t = std::time::Instant::now();
    let fast = crate::bgremove::mask_with(&img, false).unwrap();
    let tf = t.elapsed().as_secs_f32();
    // duas seguidas: a 2ª não pode ficar mais lenta (sessão nova a cada foto)
    let t = std::time::Instant::now();
    let _ = crate::bgremove::mask_with(&img, true).unwrap();
    println!("detalhado, 1ª: {:.1} s", t.elapsed().as_secs_f32());
    let t = std::time::Instant::now();
    let det = crate::bgremove::mask_with(&img, true).unwrap();
    let td = t.elapsed().as_secs_f32();
    det.save(std::env::temp_dir().join("birefnet_mask.png")).unwrap();
    fast.save(std::env::temp_dir().join("silueta_mask.png")).unwrap();
    println!("recorte normal {tf:.2} s, detalhado {td:.2} s (1280×720)");
    assert_eq!(det.dimensions(), (1280, 720));
}

#[test]
fn photo_compose_op_and_templates() {
    let dir = std::env::temp_dir().join("conver_compor");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // um "recorte": círculo vermelho com muita sobra transparente
    let cut = dir.join("recorte.png");
    RgbaImage::from_fn(400, 300, |x, y| {
        let (dx, dy) = (x as f32 - 200.0, y as f32 - 150.0);
        if dx * dx + dy * dy < 60.0 * 60.0 { Rgba([230, 30, 30, 255]) } else { Rgba([0, 0, 0, 0]) }
    })
    .save(&cut)
    .unwrap();
    let run = |args: serde_json::Value| {
        let t = crate::ops::find(if args.get("file").is_some() || args.as_object().unwrap().is_empty() { "editor_project_info" } else { "image_compose" }).unwrap();
        let ctx = crate::ops::Ctx { progress: &|_| {}, cancelled: &|| false, log: &|_| {} };
        (t.run)(&crate::ops::Args(args.as_object().unwrap()), &ctx)
    };
    let out = dir.join("thumb.jpg");
    let project = dir.join("thumb.conver");
    let r = run(serde_json::json!({
        "width": 1280, "height": 720, "background": "#202020",
        "layers": [
            { "type": "image", "name": "Pessoa", "file": cut.to_str().unwrap(), "trim": true, "fade_bottom": 0.2, "height": 400, "x": 300, "bottom": 720,
              "glow": { "color": "#8fd4ff", "opacity": 11, "size": 22 }, "shadow": { "opacity": 18, "dx": 5, "dy": 9, "blur": 24 } },
            { "type": "text", "name": "Frase", "text": "A GLOBO NÃO CITA\nO CAMPOS NETO", "font": "Arial", "bold": true, "box": [20, 520, 1240, 190], "fit": true,
              "highlights": [{ "text": "CAMPOS NETO", "color": "#ffd400" }], "shadow": { "opacity": 70, "dx": 3, "dy": 4, "blur": 8 } }
        ],
        "out": out.to_str().unwrap(), "project": project.to_str().unwrap(), "max_mb": 2
    }))
    .unwrap();
    println!("montar: {r}");
    let img = image::open(&out).unwrap();
    assert_eq!((img.width(), img.height()), (1280, 720));
    // a pessoa aparada: 120 px de largura na foto original viram 400×400 na tela (proporção do círculo)
    let info = run(serde_json::json!({ "file": project.to_str().unwrap() })).unwrap();
    let layers = info["layers_top_first"].as_array().unwrap();
    assert_eq!(layers.len(), 2);
    let pessoa = layers.iter().find(|l| l["name"] == "Pessoa").unwrap();
    assert_eq!((pessoa["width"].as_f64(), pessoa["height"].as_f64()), (Some(400.0), Some(400.0)));
    assert_eq!(pessoa["y"].as_f64(), Some(520.0), "apoiada na borda de baixo");
    let frase = layers.iter().find(|l| l["name"] == "Frase").unwrap();
    assert!(frase["size"].as_f64().unwrap() > 90.0, "fit aumentou a letra para encher a largura: {}", frase["size"]);
    // o projeto como modelo: troca a pessoa e o texto pelo nome
    let out2 = dir.join("thumb2.png");
    let cut2 = dir.join("recorte2.png");
    RgbaImage::from_pixel(100, 200, Rgba([20, 200, 20, 255])).save(&cut2).unwrap();
    let r2 = run(serde_json::json!({
        "template": project.to_str().unwrap(),
        "replace": { "Pessoa": cut2.to_str().unwrap(), "Frase": { "text": "OUTRA FRASE\nAQUI", "highlights": [{ "text": "AQUI", "color": "#ff0000" }] } },
        "out": out2.to_str().unwrap()
    }))
    .unwrap();
    assert_eq!(r2["layers"], serde_json::json!(["Pessoa", "Frase"]));
    let img2 = image::open(&out2).unwrap().to_rgba8();
    // a pessoa nova (verde, 200×400 depois da troca) está no lugar da antiga
    let px = img2.get_pixel(300, 500);
    assert!(px[1] > 150 && px[0] < 80, "verde no lugar da pessoa: {px:?}");
    // erros claros
    assert!(run(serde_json::json!({ "template": project.to_str().unwrap(), "replace": { "Ninguém": "x" }, "out": out2.to_str().unwrap() })).unwrap_err().contains("Ninguém"));
    assert!(run(serde_json::json!({ "layers": [{ "type": "text", "text": "abc", "highlights": [{ "text": "xyz" }] }], "out": out2.to_str().unwrap() })).unwrap_err().contains("xyz"));
}
