//! Vozes do Piper sem o piper.exe: o mesmo modelo (.onnx + .onnx.json) no ONNX Runtime do Conver, com os fonemas do
//! espeak-ng que o Kokoro já usa. É o caminho do Android (lá não há o programa do Piper); no PC o piper.exe continua.
//! Faz o que o Piper faz: uma frase por vez, ids "^ _ f _ f _ … $", volume de cada frase normalizado.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ort::session::Session;
use ort::value::Tensor;

struct Config {
    rate: u32,
    espeak: String,
    noise_scale: f32,
    noise_w: f32,
    length_scale: f32,
    speakers: u64,
    ids: HashMap<char, Vec<i64>>,
}

fn config(json: &Path) -> Result<Config, String> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(json).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let f = |a: &str, b: &str, d: f64| v[a][b].as_f64().unwrap_or(d) as f32;
    let mut ids = HashMap::new();
    if let Some(m) = v["phoneme_id_map"].as_object() {
        for (k, list) in m {
            let mut cs = k.chars();
            if let (Some(c), None) = (cs.next(), cs.next()) {
                ids.insert(c, list.as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or_default());
            }
        }
    }
    if ids.is_empty() {
        return Err("configuração da voz inválida.".into());
    }
    Ok(Config {
        rate: v["audio"]["sample_rate"].as_u64().unwrap_or(22_050) as u32,
        espeak: v["espeak"]["voice"].as_str().unwrap_or("en-us").to_string(),
        noise_scale: f("inference", "noise_scale", 0.667),
        noise_w: f("inference", "noise_w", 0.8),
        length_scale: f("inference", "length_scale", 1.0),
        speakers: v["num_speakers"].as_u64().unwrap_or(1),
        ids,
    })
}

/// Fonemas de uma frase → ids do modelo.
fn to_ids(c: &Config, phonemes: &str) -> Vec<i64> {
    let get = |ch: char| c.ids.get(&ch).cloned().unwrap_or_default();
    let pad = get('_');
    let mut out = get('^');
    out.extend(&pad);
    for ch in phonemes.chars() {
        if let Some(id) = c.ids.get(&ch) {
            out.extend(id);
            out.extend(&pad);
        }
    }
    out.extend(get('$'));
    out
}

static SESSION: Mutex<Option<(PathBuf, Session)>> = Mutex::new(None);

/// Fala cada linha de `lines` com o modelo e devolve (taxa, amostras de −1 a 1 de cada linha).
/// `speed` 0,5–2 (1 = o ritmo da voz); `silence` = pausa entre as frases de uma linha, em segundos.
pub fn speak_lines(model: &Path, json: &Path, lines: &[&str], speed: f32, silence: f32, on_line: &dyn Fn(usize), cancelled: &dyn Fn() -> bool) -> Result<(u32, Vec<Vec<f32>>), String> {
    let cfg = config(json)?;
    // o modelo primeiro: o ONNX Runtime certo precisa estar carregado antes de qualquer tensor
    let mut guard = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_none_or(|(p, _)| p != model) {
        *guard = None;
        *guard = Some((model.to_path_buf(), crate::ai::session(model)?));
    }
    let (_, session) = guard.as_mut().unwrap();
    let length = cfg.length_scale / speed.clamp(0.5, 2.0);
    let gap = vec![0.0f32; (silence.max(0.0) * cfg.rate as f32) as usize];
    let mut all = Vec::with_capacity(lines.len());
    for (n, line) in lines.iter().enumerate() {
        let mut audio: Vec<f32> = Vec::new();
        for sentence in crate::kokoro::piper_phonemes(&cfg.espeak, line)? {
            if cancelled() {
                return Err("Cancelado.".into());
            }
            let ids = to_ids(&cfg, &sentence);
            let len = ids.len();
            let input = Tensor::from_array(([1usize, len], ids)).map_err(|e| e.to_string())?;
            let lens = Tensor::from_array(([1usize], vec![len as i64])).map_err(|e| e.to_string())?;
            let scales = Tensor::from_array(([3usize], vec![cfg.noise_scale, length, cfg.noise_w])).map_err(|e| e.to_string())?;
            let out = if cfg.speakers > 1 {
                let sid = Tensor::from_array(([1usize], vec![0i64])).map_err(|e| e.to_string())?;
                session.run(ort::inputs!["input" => input, "input_lengths" => lens, "scales" => scales, "sid" => sid])
            } else {
                session.run(ort::inputs!["input" => input, "input_lengths" => lens, "scales" => scales])
            }
            .map_err(|e| e.to_string())?;
            let (_, wav) = out[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
            // como o Piper: cada frase com o volume no máximo
            let peak = wav.iter().fold(0.0f32, |m, x| m.max(x.abs())).max(0.01);
            if !audio.is_empty() {
                audio.extend_from_slice(&gap);
            }
            audio.extend(wav.iter().map(|x| x / peak));
        }
        all.push(audio);
        on_line(n);
    }
    Ok((cfg.rate, all))
}
