//! Batidas de uma música: o ataque dos sons em cada instante (quanto o espectro cresceu), o andamento pela repetição desses
//! ataques e o caminho de batidas que melhor segue os dois (programação dinâmica, como no método de Ellis).

use std::io::Read;
use std::path::Path;

use crate::tools;

const RATE: f64 = 22050.0;
const HOP: usize = 256;
const WIN: usize = 1024;
/// Quadros de análise por segundo.
const FPS: f64 = RATE / HOP as f64;
const BANDS: usize = 36;

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub bpm: f32,
    /// Tempo de cada batida no arquivo (segundos).
    pub times: Vec<f32>,
    /// Qual das quatro primeiras batidas é o tempo forte (o "um" do compasso).
    pub first: usize,
    /// Quanto o ritmo se repete (0 a 1): fala e ruído ficam perto de zero.
    pub clear: f32,
}

/// Abaixo disto não há um ritmo que valha marcar.
pub const CLEAR: f32 = 0.16;

/// Acha as batidas do som de um arquivo.
pub fn find(src: &Path, on_progress: &dyn Fn(f32), cancelled: &dyn Fn() -> bool) -> Result<Found, String> {
    let ff = tools::find_tool("ffmpeg").ok_or("ffmpeg não encontrado.")?;
    let total = crate::video::duration(src).unwrap_or(0.0).max(1.0);
    let mut child = tools::command(&ff)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(src)
        .args(["-vn", "-ac", "1", "-ar", "22050", "-f", "f32le", "-"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut out = child.stdout.take().unwrap();
    let mut pcm: Vec<f32> = Vec::with_capacity((total * RATE) as usize + 4096);
    let mut buf = vec![0u8; 1 << 18];
    let mut have = 0;
    loop {
        if cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cancelado.".into());
        }
        let n = out.read(&mut buf[have..]).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        have += n;
        let whole = have / 4 * 4;
        pcm.extend(buf[..whole].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])));
        buf.copy_within(whole..have, 0);
        have -= whole;
        on_progress((pcm.len() as f64 / RATE / total).min(1.0) as f32 * 0.6);
    }
    let _ = child.wait();
    if pcm.len() < RATE as usize {
        return Err("o som é curto demais para ter um ritmo.".into());
    }
    let r = analyze(&pcm);
    on_progress(1.0);
    r.ok_or_else(|| "não achei um ritmo neste som.".into())
}

/// Força dos ataques em cada quadro: no som todo e só no grave (bumbo e baixo).
fn onsets(pcm: &[f32]) -> (Vec<f32>, Vec<f32>) {
    use rayon::prelude::*;
    let fft = realfft::RealFftPlanner::<f32>::new().plan_fft_forward(WIN);
    let window: Vec<f32> = (0..WIN).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WIN as f32).cos()).collect();
    // faixas de 30 Hz a 10 kHz, cada vez mais largas
    let edge = |b: usize| ((30.0 * (10000.0f64 / 30.0).powf(b as f64 / BANDS as f64)) / RATE * WIN as f64).round() as usize;
    let bands: Vec<(usize, usize)> = (0..BANDS).map(|b| (edge(b).max(1), edge(b + 1).max(edge(b).max(1) + 1))).collect();
    let frames = pcm.len() / HOP;
    let spec: Vec<[f32; BANDS]> = (0..frames)
        .into_par_iter()
        .map_init(
            || (fft.make_input_vec(), fft.make_output_vec()),
            |(inp, out), n| {
                // a janela fica em volta do instante do quadro
                let start = (n * HOP) as isize - WIN as isize / 2;
                for (i, v) in inp.iter_mut().enumerate() {
                    let k = start + i as isize;
                    *v = if k >= 0 { pcm.get(k as usize).copied().unwrap_or(0.0) } else { 0.0 } * window[i];
                }
                let _ = fft.process(inp, out);
                let mut r = [0.0; BANDS];
                for (b, (lo, hi)) in bands.iter().enumerate() {
                    let e: f32 = out[*lo..(*hi).min(out.len())].iter().map(|c| c.norm()).sum::<f32>() / (*hi - *lo) as f32;
                    r[b] = (1.0 + 20.0 * e).ln();
                }
                r
            },
        )
        .collect();
    let mut full = vec![0.0f32; frames];
    let mut low = vec![0.0f32; frames];
    for n in 2..frames {
        for b in 0..BANDS {
            // comparado com dois quadros antes: a janela pega o ataque inteiro
            let d = (spec[n][b] - spec[n - 2][b]).max(0.0);
            full[n] += d;
            if bands[b].1 as f64 * RATE / (WIN as f64) < 190.0 {
                low[n] += d;
            }
        }
    }
    (level(&full), level(&low))
}

/// Tira o fundo (a média do meio segundo em volta) e deixa tudo na mesma escala.
fn level(v: &[f32]) -> Vec<f32> {
    let r = (FPS * 0.35) as usize;
    let mut sum = vec![0.0f64];
    for x in v {
        sum.push(sum.last().unwrap() + *x as f64);
    }
    let mut o: Vec<f32> = (0..v.len())
        .map(|i| {
            let (a, b) = (i.saturating_sub(r), (i + r + 1).min(v.len()));
            (v[i] - ((sum[b] - sum[a]) / (b - a) as f64) as f32).max(0.0)
        })
        .collect();
    let dev = (o.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / o.len().max(1) as f64).sqrt().max(1e-9) as f32;
    o.iter_mut().for_each(|x| *x = (*x / dev).min(6.0));
    o
}

/// O período da batida em quadros, e quanto ele se repete (0 a 1).
fn period(on: &[f32]) -> Option<(f64, f32)> {
    let (lo, hi) = ((FPS * 60.0 / 210.0) as usize, (FPS * 60.0 / 45.0) as usize);
    if on.len() < hi * 3 {
        return None;
    }
    let mean = on.iter().sum::<f32>() / on.len() as f32;
    let x: Vec<f32> = on.iter().map(|v| v - mean).collect();
    let zero: f64 = x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>().max(1e-9);
    let max = (hi * 4 + 2).min(x.len() - 1);
    use rayon::prelude::*;
    let ac: Vec<f64> = (0..=max).into_par_iter().map(|l| x[l..].iter().zip(&x).map(|(a, b)| (*a * *b) as f64).sum::<f64>() / zero * x.len() as f64 / (x.len() - l) as f64).collect();
    // um pouco de folga em volta: o andamento humano balança
    let at = |l: f64| {
        let i = l.round() as usize;
        (i.saturating_sub(1)..=i + 1).map(|k| ac.get(k).copied().unwrap_or(0.0)).fold(f64::MIN, f64::max)
    };
    let mut best = (f64::MIN, 0usize);
    for l in lo..=hi {
        let oct = (l as f64 / FPS / 0.5).log2();
        // perto de 120 por minuto é o mais provável; e a batida certa também se repete no dobro e no quádruplo
        let prior = (-0.5 * (oct / 0.85).powi(2)).exp();
        let score = (ac[l] + 0.6 * at(l as f64 * 2.0) + 0.4 * at(l as f64 * 4.0) + 0.25 * at(l as f64 * 3.0)) * prior;
        if score > best.0 {
            best = (score, l);
        }
    }
    let l = best.1;
    // entre um quadro e outro, pelo quádruplo do período (4 vezes mais preciso)
    let m = (l * 4).min(max.saturating_sub(2));
    let k = (m.saturating_sub(5)..=(m + 5).min(max - 1)).max_by(|a, b| ac[*a].total_cmp(&ac[*b])).unwrap_or(m).max(1);
    let (a, b, c) = (ac[k - 1], ac[k], ac[k + 1]);
    let off = if (a - 2.0 * b + c).abs() > 1e-12 { (0.5 * (a - c) / (a - 2.0 * b + c)).clamp(-0.5, 0.5) } else { 0.0 };
    let fine = (k as f64 + off) / 4.0;
    let p = if (fine - l as f64).abs() < 1.6 { fine } else { l as f64 };
    let clear = ((at(l as f64) + at(l as f64 * 2.0) + at(l as f64 * 4.0)) / 3.0).clamp(0.0, 1.0);
    Some((p, clear as f32))
}

pub fn analyze(pcm: &[f32]) -> Option<Found> {
    let (on, low) = onsets(pcm);
    let (p, clear) = period(&on)?;
    // o ataque com as pontas suaves, para uma batida um pouco fora do lugar ainda contar
    let s = (p / 32.0).max(1.0);
    let r = (s * 3.0).ceil() as isize;
    let kern: Vec<f32> = (-r..=r).map(|i| (-0.5 * (i as f64 / s).powi(2)).exp() as f32).collect();
    let n = on.len();
    let soft: Vec<f32> = (0..n).map(|i| kern.iter().enumerate().map(|(k, w)| on.get((i as isize + k as isize - r) as usize).copied().unwrap_or(0.0) * w).sum()).collect();
    // em cada instante, o melhor caminho de batidas que termina ali
    let (near, far) = ((p / 2.0).round() as usize, (p * 2.0).round() as usize);
    let cost: Vec<f32> = (near..=far).map(|d| -90.0 * ((d as f64 / p).ln().powi(2)) as f32).collect();
    let mut score = soft.clone();
    let mut back = vec![usize::MAX; n];
    for i in near..n {
        let mut best = (0.0f32, usize::MAX);
        for d in near..=far.min(i) {
            let v = score[i - d] + cost[d - near];
            if v > best.0 {
                best = (v, i - d);
            }
        }
        score[i] += best.0;
        back[i] = best.1;
    }
    let tail = n.saturating_sub((p * 1.5) as usize);
    let mut i = (tail..n).max_by(|a, b| score[*a].total_cmp(&score[*b]))?;
    let mut path = Vec::new();
    while i != usize::MAX {
        path.push(i);
        i = back[i];
    }
    path.reverse();
    // silêncio no começo e no fim: ali não há batida
    let peak = |i: usize| on[i.saturating_sub(3)..(i + 4).min(n)].iter().fold(0.0f32, |m, v| m.max(*v));
    let typical = path.iter().map(|i| peak(*i)).sum::<f32>() / path.len().max(1) as f32;
    let a = path.iter().position(|i| peak(*i) > typical * 0.25)?;
    let b = path.iter().rposition(|i| peak(*i) > typical * 0.25)?;
    let path = &path[a..=b];
    if path.len() < 4 {
        return None;
    }
    // o instante certo do ataque, entre os quadros
    let raw: Vec<f64> = path
        .iter()
        .map(|i| {
            let k = (i.saturating_sub(2)..(i + 3).min(n)).max_by(|a, b| on[*a].total_cmp(&on[*b])).unwrap_or(*i);
            if on[k] < typical * 0.2 || k == 0 || k + 1 >= n {
                return *i as f64;
            }
            let (x, y, z) = (on[k - 1], on[k], on[k + 1]);
            let d = x - 2.0 * y + z;
            k as f64 + if d.abs() > 1e-6 { (0.5 * (x - z) / d).clamp(-0.5, 0.5) as f64 } else { 0.0 }
        })
        .collect();
    // cada batida puxada um pouco para a linha das vizinhas: um ataque adiantado sozinho não vira um corte torto
    let times: Vec<f32> = (0..raw.len())
        .map(|i| {
            let (a, b) = (i.saturating_sub(3), (i + 4).min(raw.len()));
            let m = (b - a) as f64;
            let (mx, my) = ((a + b - 1) as f64 / 2.0, raw[a..b].iter().sum::<f64>() / m);
            let (mut num, mut den) = (0.0, 0.0);
            for k in a..b {
                num += (k as f64 - mx) * (raw[k] - my);
                den += (k as f64 - mx).powi(2);
            }
            let line = my + num / den.max(1e-9) * (i as f64 - mx);
            let t = if (raw[i] - line).abs() < 1.2 { raw[i] * 0.5 + line * 0.5 } else { line };
            // o espectro acusa o ataque um instante antes de ele chegar ao meio da janela
            ((t / FPS) + 0.006).max(0.0) as f32
        })
        .collect();
    // o tempo forte: onde o grave (e o resto) ataca mais, de quatro em quatro
    let mut sum = [0.0f32; 4];
    for (k, i) in path.iter().enumerate() {
        let lo = low[i.saturating_sub(2)..(i + 3).min(n)].iter().fold(0.0f32, |m, v| m.max(*v));
        sum[k % 4] += lo * 1.5 + peak(*i);
    }
    let first = (0..4).max_by(|a, b| sum[*a].total_cmp(&sum[*b])).unwrap_or(0);
    let span = (times[times.len() - 1] - times[0]) as f64;
    Some(Found { bpm: (60.0 * (times.len() - 1) as f64 / span) as f32, times, first, clear })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bateria sintética: bumbo no 1 e no 3, caixa no 2 e no 4, chimbal nas colcheias, com um acorde por baixo.
    fn drums(bpm: f64, start: f64, secs: f64, shake: f64) -> (Vec<f32>, Vec<f64>) {
        let n = (secs * RATE) as usize;
        let mut v = vec![0.0f32; n];
        let mut seed = 99u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as f64 / u32::MAX as f64 * 2.0 - 1.0
        };
        let hit = |v: &mut Vec<f32>, t: f64, kind: u8, gain: f64, rnd: &mut dyn FnMut() -> f64| {
            let i0 = (t * RATE) as usize;
            for k in 0..(0.25 * RATE) as usize {
                let Some(o) = v.get_mut(i0 + k) else { break };
                let x = k as f64 / RATE;
                let s = match kind {
                    0 => (std::f64::consts::TAU * (55.0 * x + 2.2 * (1.0 - (-x * 30.0).exp()))).sin() * (-x * 14.0).exp(),
                    1 => rnd() * (-x * 22.0).exp() * 0.6 + (std::f64::consts::TAU * 190.0 * x).sin() * (-x * 25.0).exp() * 0.5,
                    _ => rnd() * (-x * 90.0).exp() * 0.25,
                };
                *o += (s * gain) as f32;
            }
        };
        let beat = 60.0 / bpm;
        let mut beats = Vec::new();
        let mut k = 0;
        loop {
            let t = start + k as f64 * beat + rnd() * shake;
            if t > secs - 0.3 {
                break;
            }
            beats.push(t);
            hit(&mut v, t, if k % 2 == 0 { 0 } else { 1 }, if k % 4 == 0 { 1.0 } else { 0.75 }, &mut rnd);
            hit(&mut v, t, 2, 1.0, &mut rnd);
            hit(&mut v, t + beat / 2.0, 2, 0.8, &mut rnd);
            k += 1;
        }
        for (i, o) in v.iter_mut().enumerate() {
            let x = i as f64 / RATE;
            *o += (0.05 * ((std::f64::consts::TAU * 220.0 * x).sin() + (std::f64::consts::TAU * 277.0 * x).sin())) as f32;
        }
        (v, beats)
    }

    #[test]
    fn beats_synthetic() {
        for (bpm, start, shake) in [(90.0, 0.8, 0.0), (103.7, 0.3, 0.006), (120.0, 1.37, 0.0), (128.0, 0.0, 0.004), (140.0, 2.0, 0.0), (150.0, 0.5, 0.005)] {
            let (pcm, truth) = drums(bpm, start, 24.0, shake);
            let f = analyze(&pcm).unwrap();
            // cada batida achada contra a verdadeira mais perto
            let err: Vec<f64> = f.times.iter().map(|t| truth.iter().map(|b| *t as f64 - b).min_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap()).collect();
            let mean = err.iter().sum::<f64>() / err.len() as f64;
            let worst = err.iter().fold(0.0f64, |m, v| m.max(v.abs()));
            let down = truth.iter().position(|b| (b - f.times[f.first] as f64).abs() < 0.05).map(|i| i % 4);
            println!("{bpm} bpm: achou {:.1}, {} de {} batidas, erro médio {:+.1} ms, pior {:.1} ms, forte {down:?}, nitidez {:.2}", f.bpm, f.times.len(), truth.len(), mean * 1000.0, worst * 1000.0, f.clear);
            assert!((f.bpm as f64 - bpm).abs() < 0.6, "{bpm}: {}", f.bpm);
            assert!(worst < 0.03 && f.times.len() + 3 >= truth.len() && f.clear > CLEAR);
            // o bumbo do 1 e o do 3 são quase iguais; o que não pode é cair na caixa
            assert!(matches!(down, Some(0 | 2)), "o tempo forte: {down:?}");
        }
        // ruído não tem ritmo
        let mut seed = 5u32;
        let noise: Vec<f32> = (0..RATE as usize * 20)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                seed as f32 / u32::MAX as f32 - 0.5
            })
            .collect();
        let c = analyze(&noise).map_or(0.0, |f| f.clear);
        println!("ruído: nitidez {c:.2}");
        assert!(c < CLEAR);
    }

    /// `CONVER_MUSICAS=<arquivo;arquivo…>`: o que o detector acha em músicas de verdade, com um clique em cada batida
    /// para ouvir em %TEMP%\conver_batidas.
    #[test]
    #[ignore]
    fn beats_real() {
        let Some(list) = std::env::var_os("CONVER_MUSICAS") else { return };
        let dir = std::env::temp_dir().join("conver_batidas");
        std::fs::create_dir_all(&dir).unwrap();
        for f in list.to_string_lossy().split(';').map(std::path::PathBuf::from) {
            let t = std::time::Instant::now();
            match find(&f, &|_| {}, &|| false) {
                Ok(b) => {
                    let gaps: Vec<f32> = b.times.windows(2).map(|w| w[1] - w[0]).collect();
                    let m = gaps.iter().sum::<f32>() / gaps.len() as f32;
                    let dev = (gaps.iter().map(|g| (g - m).powi(2)).sum::<f32>() / gaps.len() as f32).sqrt();
                    println!("{}: {:.1} bpm, {} batidas a partir de {:.2} s, variação {:.0} ms, nitidez {:.2}, {:.1} s", tools::file_name(&f), b.bpm, b.times.len(), b.times[0], dev * 1000.0, b.clear, t.elapsed().as_secs_f64());
                    let expr = dir.join("cliques.f32");
                    let n = (b.times.last().unwrap() + 1.0) * 22050.0;
                    let mut c = vec![0.0f32; n as usize];
                    for (i, t) in b.times.iter().enumerate() {
                        let strong = (i + 4 - b.first) % 4 == 0;
                        for k in 0..700 {
                            if let Some(o) = c.get_mut((t * 22050.0) as usize + k) {
                                *o = 0.6 * (std::f32::consts::TAU * if strong { 1800.0 } else { 1100.0 } * k as f32 / 22050.0).sin() * (-(k as f32) / 120.0).exp();
                            }
                        }
                    }
                    std::fs::write(&expr, c.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
                    let out = dir.join(format!("{}.mp3", f.file_stem().unwrap().to_string_lossy()));
                    let _ = tools::command(&tools::find_tool("ffmpeg").unwrap()).args(["-v", "error", "-y", "-i"]).arg(&f).args(["-f", "f32le", "-ar", "22050", "-ac", "1", "-i"]).arg(&expr).args(["-filter_complex", "[0:a]volume=0.5[a];[a][1:a]amix=inputs=2:normalize=0:duration=shortest[o]", "-map", "[o]", "-t", "60"]).arg(out).status();
                }
                Err(e) => println!("{}: {e}", tools::file_name(&f)),
            }
        }
    }
}
