//! Editor de vídeo por automação: um projeto inteiro descrito em JSON (ferramenta `video_compose` do MCP e da linha
//! de comando). Os nomes dos campos são em inglês, para agentes; o resultado é o mesmo `Project` da tela, que pode ser
//! salvo como .cvid e aberto no editor para continuar à mão.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::vedit::*;

fn num(v: &Value, k: &str) -> Option<f64> {
    match v.get(k)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().replace(',', ".").parse().ok(),
        _ => None,
    }
}

fn text(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

fn flag(v: &Value, k: &str) -> Option<bool> {
    v.get(k).and_then(Value::as_bool)
}

fn color(s: &str) -> Result<[u8; 4], String> {
    let h = s.trim().trim_start_matches('#');
    let p = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("ff"), 16).map_err(|_| format!("cor inválida: {s}"));
    match h.len() {
        6 => Ok([p(0)?, p(2)?, p(4)?, 255]),
        8 => Ok([p(0)?, p(2)?, p(4)?, p(6)?]),
        _ => Err(format!("cor inválida: {s} (use #rrggbb)")),
    }
}

fn look(s: &str) -> Look {
    match s.to_lowercase().as_str() {
        "bw" | "black_white" | "grayscale" | "preto e branco" => Look::PretoBranco,
        "sepia" => Look::Sepia,
        "warm" | "quente" => Look::Quente,
        "cold" | "cool" | "frio" => Look::Frio,
        "vivid" | "vivo" => Look::Vivo,
        "faded" | "desbotado" => Look::Desbotado,
        _ => Look::Nenhum,
    }
}

fn trans(s: &str) -> TransKind {
    match s.to_lowercase().as_str() {
        "black" | "fadeblack" | "fade_black" => TransKind::Preto,
        "white" | "flash" | "fadewhite" => TransKind::Flash,
        "slide_left" | "slideleft" => TransKind::DeslizarEsquerda,
        "slide_right" | "slideright" => TransKind::DeslizarDireita,
        "push" => TransKind::Empurrar,
        "zoom" | "zoomin" => TransKind::Zoom,
        "fade" => TransKind::Dissolver,
        s => TransKind::ALL.into_iter().find(|k| k.id() == s).unwrap_or_default(),
    }
}

fn anim(s: Option<String>) -> Anim {
    match s.unwrap_or_default().to_lowercase().as_str() {
        "fade" => Anim::Aparecer,
        "up" | "rise" | "slide_up" => Anim::Subir,
        "slide" | "slide_left" => Anim::Deslizar,
        "grow" | "pop" | "zoom" => Anim::Crescer,
        _ => Anim::Nenhuma,
    }
}

fn media(p: &mut Project, file: &str) -> Result<u64, String> {
    let path = PathBuf::from(file.trim());
    if let Some(m) = p.media.iter().find(|m| m.path == path) {
        return Ok(m.id);
    }
    let m = crate::vmedia::probe(&path)?;
    Ok(p.add_media(m))
}

/// Modelo pelo nome (pasta de modelos do editor) ou caminho de um .cvid.
pub fn find_template(name: &str) -> Option<PathBuf> {
    let f = PathBuf::from(name);
    if f.is_file() {
        return Some(f);
    }
    templates().into_iter().find(|(n, _)| n.eq_ignore_ascii_case(name.trim())).map(|(_, p)| p)
}

/// Monta o projeto a partir da descrição.
pub fn build(a: &Value) -> Result<Project, String> {
    let mut p = if let Some(pj) = a.get("project_json") {
        Project::from_json(&pj.to_string())?
    } else if let Some(t) = text(a, "template").filter(|s| !s.trim().is_empty()) {
        let f = find_template(&t).ok_or_else(|| format!("modelo não encontrado: {t} (veja video_project_info)."))?;
        Project::load(&f)?
    } else {
        Project::new(1920, 1080, 30.0)
    };
    if let Some(w) = num(a, "width") {
        p.width = (w as u32).clamp(16, 7680) & !1;
    }
    if let Some(h) = num(a, "height") {
        p.height = (h as u32).clamp(16, 7680) & !1;
    }
    if let Some(f) = num(a, "fps") {
        p.fps = (f as f32).clamp(1.0, 120.0);
    }
    if let Some(bg) = text(a, "background") {
        let c = color(&bg)?;
        p.background = [c[0], c[1], c[2]];
    }
    let (pw, ph) = (p.width as f32, p.height as f32);
    for c in a.get("clips").and_then(Value::as_array).into_iter().flatten() {
        let file = text(c, "file").ok_or("cada clipe precisa de \"file\".")?;
        let id = media(&mut p, &file)?;
        let m = p.media(id).unwrap().clone();
        let start = num(c, "start").unwrap_or(0.0).max(0.0);
        let end = num(c, "end").unwrap_or(if m.kind == MediaKind::Image { start + num(c, "duration").unwrap_or(5.0) } else { m.dur });
        // além do fim do arquivo não há o que mostrar
        let end = if m.kind != MediaKind::Image && m.dur > 0.0 { end.min(m.dur) } else { end };
        if m.kind != MediaKind::Image && m.dur > 0.0 && start >= m.dur {
            return Err(format!("{file}: \"start\" passa do fim do arquivo ({:.1} s).", m.dur));
        }
        let cid = p.insert_clip(id, usize::MAX, Some((start, end.max(start + 0.05))), 5.0).ok_or_else(|| format!("{file}: só vídeos e imagens vão na faixa principal (áudio vai em \"audio\")."))?;
        let clip = p.main.iter_mut().find(|x| x.id == cid).unwrap();
        clip.speed = num(c, "speed").unwrap_or(1.0).clamp(0.1, 16.0);
        clip.volume = num(c, "volume").map(|v| (v / 100.0) as f32).unwrap_or(1.0);
        clip.mute = flag(c, "mute").unwrap_or(false);
        clip.fade_in = num(c, "fade_in").unwrap_or(0.0);
        clip.fade_out = num(c, "fade_out").unwrap_or(0.0);
        clip.fill = text(c, "fit").is_none_or(|f| f != "contain");
        if let Some(col) = c.get("color") {
            clip.color = Color { brightness: num(col, "brightness").unwrap_or(0.0) as f32, contrast: num(col, "contrast").unwrap_or(0.0) as f32, saturation: num(col, "saturation").unwrap_or(0.0) as f32, look: look(&text(col, "look").unwrap_or_default()) };
        }
        if let Some(t) = c.get("transition") {
            clip.transition = Some(Transition { kind: trans(&text(t, "type").unwrap_or_default()), dur: num(t, "duration").unwrap_or(0.5) });
        }
        for k in c.get("zoom").and_then(Value::as_array).into_iter().flatten() {
            let ease = match text(k, "ease").unwrap_or_default().as_str() {
                "linear" => Ease::Linear,
                "hold" | "jump" => Ease::Salto,
                _ => Ease::Suave,
            };
            clip.keys.push(Key { t: num(k, "t").unwrap_or(0.0), zoom: num(k, "zoom").unwrap_or(1.0).clamp(1.0, 8.0) as f32, x: num(k, "x").unwrap_or(0.5).clamp(0.0, 1.0) as f32, y: num(k, "y").unwrap_or(0.5).clamp(0.0, 1.0) as f32, ease });
        }
        clip.keys.sort_by(|a, b| a.t.total_cmp(&b.t));
    }
    if let Some(f) = p.main.first_mut() {
        f.transition = None;
    }
    let presets = text_presets();
    for t in a.get("texts").and_then(Value::as_array).into_iter().flatten() {
        let body = text(t, "text").ok_or("cada texto precisa de \"text\".")?;
        let size = num(t, "size").unwrap_or((ph * 0.075) as f64) as f32;
        let mut l = new_text_layer(&body, size);
        if let Some(st) = text(t, "style").and_then(|s| presets.iter().find(|(n, _)| n.eq_ignore_ascii_case(&s)).map(|(_, st)| st.clone())) {
            let mut st = st;
            st.size = 100.0;
            st.apply(&mut l);
        }
        if let crate::photo::Content::Text { font, fill, accent, bold, .. } = &mut l.content {
            if let Some(f) = text(t, "font") {
                *font = f;
            }
            if let Some(c) = text(t, "color") {
                *fill = crate::photo::Fill::Solid(color(&c)?);
            }
            if let Some(c) = text(t, "accent") {
                *accent = Some(color(&c)?);
            }
            if let Some(b) = flag(t, "bold") {
                *bold = b;
            }
        }
        let id = p.new_id();
        let start = num(t, "start").unwrap_or(0.0);
        let dur = num(t, "duration").unwrap_or(3.0);
        let lane = num(t, "lane").map(|v| v as u32).unwrap_or_else(|| p.free_lane(start, dur, false));
        p.items.push(Item {
            id,
            lane,
            start,
            dur,
            visual: Visual::Text(Box::new(l)),
            cx: num(t, "x").unwrap_or((pw / 2.0) as f64) as f32,
            cy: num(t, "y").unwrap_or((ph * 0.82) as f64) as f32,
            w: num(t, "width").unwrap_or((pw * 0.8) as f64) as f32,
            h: size * 1.3,
            opacity: num(t, "opacity").map(|v| (v / 100.0) as f32).unwrap_or(1.0),
            anim_in: anim(text(t, "anim_in")),
            anim_out: anim(text(t, "anim_out")),
            name: text(t, "name").unwrap_or_default(),
        });
    }
    for o in a.get("overlays").and_then(Value::as_array).into_iter().flatten() {
        let file = text(o, "file").ok_or("cada camada precisa de \"file\".")?;
        let mid = media(&mut p, &file)?;
        let m = p.media(mid).unwrap().clone();
        let start = num(o, "start").unwrap_or(0.0);
        let dur = num(o, "duration").unwrap_or(if m.kind == MediaKind::Image { 5.0 } else { m.dur });
        let w = num(o, "width").map(|v| v as f32).unwrap_or(m.w as f32 * (pw * 0.4 / m.w.max(1) as f32));
        let h = num(o, "height").map(|v| v as f32).unwrap_or(w * m.h.max(1) as f32 / m.w.max(1) as f32);
        let visual = if m.kind == MediaKind::Image { Visual::Image { media: mid } } else { Visual::Video { media: mid, src_in: num(o, "from").unwrap_or(0.0), volume: num(o, "volume").map(|v| (v / 100.0) as f32).unwrap_or(0.0) } };
        let id = p.new_id();
        let lane = num(o, "lane").map(|v| v as u32).unwrap_or_else(|| p.free_lane(start, dur, false));
        p.items.push(Item { id, lane, start, dur, visual, cx: num(o, "x").unwrap_or((pw / 2.0) as f64) as f32, cy: num(o, "y").unwrap_or((ph / 2.0) as f64) as f32, w, h, opacity: num(o, "opacity").map(|v| (v / 100.0) as f32).unwrap_or(1.0), anim_in: anim(text(o, "anim_in")), anim_out: anim(text(o, "anim_out")), name: m.name() });
    }
    for e in a.get("effects").and_then(Value::as_array).into_iter().flatten() {
        let name = text(e, "type").ok_or("cada efeito precisa de \"type\".")?;
        let kind = crate::vfx::FxKind::all().find(|k| k.id() == name.to_lowercase()).ok_or_else(|| format!("efeito desconhecido: {name}"))?;
        let mut f = crate::vfx::Effect::new(kind, num(e, "start").unwrap_or(0.0).max(0.0));
        f.dur = num(e, "duration").unwrap_or(f.dur).max(0.05);
        f.strength = num(e, "strength").map_or(f.strength, |v| (v / 100.0) as f32).clamp(0.0, 1.0);
        f.ease_in = num(e, "ease_in").unwrap_or(f.ease_in).max(0.0);
        f.ease_out = num(e, "ease_out").unwrap_or(f.ease_out).max(0.0);
        for (k, v) in [("x", &mut f.x), ("y", &mut f.y), ("w", &mut f.w), ("h", &mut f.h), ("bpm", &mut f.bpm)] {
            if let Some(n) = num(e, k) {
                *v = n as f32;
            }
        }
        f.alt = flag(e, "alt").unwrap_or(false);
        for (id, v) in e.get("adjust").and_then(Value::as_object).into_iter().flatten() {
            let q = kind.all_params().find(|q| q.id == id).ok_or_else(|| format!("{name} não tem o ajuste {id} (tem: {}).", kind.all_params().map(|q| q.id).collect::<Vec<_>>().join(", ")))?;
            f.set(q, v.as_f64().ok_or_else(|| format!("{id}: use um número."))? as f32);
        }
        if let Some(c) = text(e, "color") {
            let c = color(&c)?;
            f.color = [c[0], c[1], c[2]];
            f.tint = kind.default_tint().map(|_| f.color);
        }
        f.id = p.new_id();
        f.lane = p.free_fx_lane(f.start, f.dur, kind.is_sound());
        p.effects.push(f);
    }
    for s in a.get("audio").and_then(Value::as_array).into_iter().flatten() {
        let file = text(s, "file").ok_or("cada áudio precisa de \"file\".")?;
        let mid = media(&mut p, &file)?;
        let m = p.media(mid).unwrap().clone();
        let start = num(s, "start").unwrap_or(0.0);
        let from = num(s, "from").unwrap_or(0.0);
        let to = num(s, "to").unwrap_or(m.dur).min(m.dur);
        let id = p.new_id();
        let lane = p.free_lane(start, to - from, true);
        p.audio.push(AudioClip { id, lane, media: mid, start, src_in: from, src_out: to, volume: num(s, "volume").map(|v| (v / 100.0) as f32).unwrap_or(1.0), fade_in: num(s, "fade_in").unwrap_or(0.0), fade_out: num(s, "fade_out").unwrap_or(0.0), duck: flag(s, "duck").unwrap_or(true) });
    }
    for mk in a.get("markers").and_then(Value::as_array).into_iter().flatten() {
        let id = p.new_id();
        p.markers.push(Marker { id, t: num(mk, "time").unwrap_or(0.0), end: num(mk, "end"), name: text(mk, "name").unwrap_or_default() });
    }
    Ok(p)
}

/// Monta, salva o projeto (se pedido) e exporta (se pedido).
pub fn compose(a: &Value, on_progress: &dyn Fn(f32), cancelled: &dyn Fn() -> bool) -> Result<Value, String> {
    let t0 = std::time::Instant::now();
    let p = build(a)?;
    if p.main.is_empty() && p.items.is_empty() {
        return Err("nada para montar: dê \"clips\" (ou \"texts\"/\"overlays\").".into());
    }
    let mut res = json!({ "duration": (p.duration() * 100.0).round() / 100.0, "clips": p.main.len(), "texts_and_overlays": p.items.len(), "audio": p.audio.len() });
    if let Some(f) = text(a, "project").filter(|s| !s.trim().is_empty()) {
        let mut f = PathBuf::from(f);
        if f.extension().is_none_or(|e| e != EXT) {
            f.set_extension(EXT);
        }
        p.save(&f)?;
        res["project"] = json!(f.display().to_string());
    }
    if let Some(out) = text(a, "out").filter(|s| !s.trim().is_empty()) {
        // nunca por cima de um arquivo que já existe
        let out = crate::tools::unique_path(PathBuf::from(out));
        let kind = match crate::tools::ext_lower(&out).as_str() {
            "mp3" | "m4a" | "wav" => crate::vexport::OutKind::Audio,
            "gif" => crate::vexport::OutKind::Gif,
            _ => crate::vexport::OutKind::Video,
        };
        let quality = match text(a, "quality").unwrap_or_default().as_str() {
            "medium" | "media" => crate::vexport::Quality::Media,
            "light" | "small" | "leve" => crate::vexport::Quality::Leve,
            _ => crate::vexport::Quality::Alta,
        };
        let range = a.get("range").and_then(Value::as_array).and_then(|r| Some((r.first()?.as_f64()?, r.get(1)?.as_f64()?)));
        let o = crate::vexport::Opts { out, quality, kind, range, gpu: flag(a, "gpu").unwrap_or(true), height: num(a, "out_height").map(|v| v as u32) };
        let (msg, f) = crate::vexport::export(&p, &o, on_progress, cancelled)?;
        res["output"] = json!(f.display().to_string());
        res["summary"] = json!(msg);
    }
    res["seconds"] = json!((t0.elapsed().as_secs_f64() * 10.0).round() / 10.0);
    Ok(res)
}

/// Os modelos salvos e, com `file`, o resumo de um projeto.
/// Os efeitos e os ajustes próprios de cada um (o `adjust` de `effects`).
fn effects_catalog() -> Value {
    crate::vfx::FxKind::all()
        .map(|k| {
            let adjust: Vec<Value> = k.all_params().map(|q| if q.options.is_empty() { json!({ "id": q.id, "min": q.min, "max": q.max, "default": q.def, "unit": q.unit.trim() }) } else { json!({ "id": q.id, "options": q.options, "default": q.def }) }).collect();
            json!({ "type": k.id(), "sound": k.is_sound(), "adjust": adjust })
        })
        .collect()
}

pub fn info(file: Option<&str>) -> Result<Value, String> {
    let templates: Vec<Value> = templates().into_iter().map(|(n, p)| json!({ "name": n, "file": p.display().to_string() })).collect();
    let Some(f) = file.filter(|s| !s.trim().is_empty()) else { return Ok(json!({ "templates": templates, "effects": effects_catalog() })) };
    let path = find_template(f).ok_or_else(|| format!("projeto ou modelo não encontrado: {f}"))?;
    let p = Project::load(&path)?;
    Ok(summary(&p, &path, templates))
}

fn summary(p: &Project, path: &Path, templates: Vec<Value>) -> Value {
    let starts = p.starts();
    let clips: Vec<Value> = p
        .main
        .iter()
        .zip(&starts)
        .map(|(c, s)| json!({ "file": p.media(c.media).map(|m| m.path.display().to_string()), "at": (s * 100.0).round() / 100.0, "start": c.src_in, "end": c.src_out, "speed": c.speed, "zoom_keys": c.keys.len(), "transition": c.transition.map(|t| t.kind.id()) }))
        .collect();
    let items: Vec<Value> = p
        .items
        .iter()
        .map(|i| {
            let kind = match &i.visual {
                Visual::Text(l) => match &l.content {
                    crate::photo::Content::Text { text, .. } => json!({ "type": "text", "text": text }),
                    _ => json!({ "type": "text" }),
                },
                Visual::Image { media } => json!({ "type": "image", "file": p.media(*media).map(|m| m.path.display().to_string()) }),
                Visual::Video { media, .. } => json!({ "type": "video", "file": p.media(*media).map(|m| m.path.display().to_string()) }),
            };
            json!({ "item": kind, "start": i.start, "duration": i.dur, "x": i.cx.round(), "y": i.cy.round(), "width": i.w.round(), "lane": i.lane })
        })
        .collect();
    json!({ "file": path.display().to_string(), "width": p.width, "height": p.height, "fps": p.fps, "duration": (p.duration() * 100.0).round() / 100.0, "clips": clips, "items": items, "effects": p.effects.iter().map(|e| json!({ "type": e.kind.id(), "start": e.start, "duration": e.dur })).collect::<Vec<_>>(), "audio": p.audio.len(), "markers": p.markers.iter().map(|m| json!({ "time": m.t, "end": m.end, "name": m.name })).collect::<Vec<_>>(), "templates": templates })
}
