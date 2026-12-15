//! Android: o microfone pelo cpal (AAudio/Oboe), entregue ao ffmpeg por um FIFO. Assim a gravação e o teste do
//! microfone (`recorder.rs`) seguem iguais aos do Windows e do Linux: o ffmpeg lê a entrada e mede o nível.

use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

// i18n: fora
const PERMISSION: &str = "android.permission.RECORD_AUDIO";
// i18n: dentro

unsafe extern "C" {
    fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
}

/// O microfone aberto. Ao sair de escopo, o som para e o ffmpeg recebe o fim do arquivo. O `cpal::Stream` não pode
/// mudar de thread: ele vive numa thread própria, que termina quando `stop` é solto.
pub struct Mic {
    stop: Option<mpsc::Sender<()>>,
    fifo: PathBuf,
}

impl Drop for Mic {
    fn drop(&mut self) {
        drop(self.stop.take());
        let _ = std::fs::remove_file(&self.fifo);
    }
}

/// Nomes dos microfones (o Android costuma ter um só, o padrão).
pub fn devices() -> Vec<String> {
    let host = cpal::default_host();
    let mut list: Vec<String> = host.input_devices().map(|d| d.filter_map(|d| d.name().ok()).collect()).unwrap_or_default();
    list.dedup();
    list
}

/// Abre o microfone e devolve-o com a entrada do ffmpeg que lê dele.
pub fn open(device: &str) -> Result<(Mic, Vec<String>), String> {
    if !crate::android::has_permission(PERMISSION) {
        crate::android::ask_permission(PERMISSION);
        return Err("permita o uso do microfone e tente de novo.".into());
    }
    let host = cpal::default_host();
    let dev = host
        .input_devices()
        .ok()
        .and_then(|mut d| d.find(|d| d.name().is_ok_and(|n| n == device)))
        .or_else(|| host.default_input_device())
        .ok_or("nenhum microfone encontrado.")?;
    let cfg = dev.default_input_config().map_err(|e| e.to_string())?;
    let (rate, channels) = (cfg.sample_rate().0, cfg.channels());
    let fifo = std::env::temp_dir().join(format!("conver_mic_{}", crate::tools::temp_tag()));
    let c = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: caminho terminado em zero, válido durante a chamada
    if unsafe { mkfifo(c.as_ptr(), 0o600) } != 0 {
        return Err(format!("não foi possível preparar o microfone ({})", std::io::Error::last_os_error()));
    }
    // a gravação manda blocos para uma thread, que escreve no FIFO (abrir o FIFO espera o ffmpeg abrir do outro lado)
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(64);
    let path = fifo.clone();
    std::thread::spawn(move || {
        let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(&path) else { return };
        while let Ok(block) = rx.recv() {
            if f.write_all(&block).is_err() {
                break;
            }
        }
    });
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    let (stop, stop_rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        // i18n: fora
        let err = |e: cpal::StreamError| crate::android::log(&format!("microfone: {e}"));
        // i18n: dentro
        let conf: cpal::StreamConfig = cfg.clone().into();
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => dev.build_input_stream(
                &conf,
                move |data: &[f32], _: &_| {
                    let _ = tx.try_send(data.iter().flat_map(|s| s.to_le_bytes()).collect());
                },
                err,
                None,
            ),
            cpal::SampleFormat::I16 => dev.build_input_stream(
                &conf,
                move |data: &[i16], _: &_| {
                    let _ = tx.try_send(data.iter().flat_map(|s| (*s as f32 / 32768.0).to_le_bytes()).collect());
                },
                err,
                None,
            ),
            f => {
                let _ = ready_tx.send(Err(format!("formato de som do microfone não suportado ({f:?}).")));
                return;
            }
        };
        let stream = match stream.map_err(|e| format!("não foi possível abrir o microfone ({e})")).and_then(|s| s.play().map(|_| s).map_err(|e| e.to_string())) {
            Ok(s) => s,
            Err(e) => {
                let _ = ready_tx.send(Err(e));
                return;
            }
        };
        let _ = ready_tx.send(Ok(()));
        // espera o `Mic` ser solto
        let _ = stop_rx.recv();
        drop(stream);
    });
    if let Err(e) = ready_rx.recv().unwrap_or_else(|_| Err("o microfone não abriu.".into())) {
        let _ = std::fs::remove_file(&fifo);
        return Err(e);
    }
    let input = ["-f", "f32le", "-ar", &rate.to_string(), "-ac", &channels.to_string(), "-i"].iter().map(|s| s.to_string()).chain([fifo.to_string_lossy().into_owned()]).collect();
    Ok((Mic { stop: Some(stop), fifo }, input))
}
