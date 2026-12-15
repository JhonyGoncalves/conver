//! Android: o Python oficial para Android (python.org) e o yt-dlp, baixados no primeiro uso do Download para
//! `ferramentas/`. O Python vem só como biblioteca; quem o roda é o `libpylaunch.so` que vai no APK
//! (`android/pylaunch.c`), porque o Android só executa programas da pasta de bibliotecas do app.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::ai::{self, ModelSpec};
use crate::tools;

// i18n: fora
#[cfg(target_arch = "aarch64")]
const PYTHON: ModelSpec = ModelSpec {
    file: "python-3.15.3-aarch64-linux-android.tar.gz",
    url: "https://www.python.org/ftp/python/3.15.3/python-3.15.3-aarch64-linux-android.tar.gz",
    sha256: "d15c5fd798d5e159754a75ac7a20af3915a6204f2afa49fbc82b49eb367dbdeb",
    size: 24_295_892,
    label: "Python 3.15.3 (24 MB)",
};

#[cfg(not(target_arch = "aarch64"))]
const PYTHON: ModelSpec = ModelSpec {
    file: "python-3.15.3-x86_64-linux-android.tar.gz",
    url: "https://www.python.org/ftp/python/3.15.3/python-3.15.3-x86_64-linux-android.tar.gz",
    sha256: "afa3a725a5ac5855b266d2da4e81b83971dcd85a064c42c5409943c2827d3350",
    size: 24_491_596,
    label: "Python 3.15.3 (24 MB)",
};

const LIBPYTHON: &str = "libpython3.15.so";
// i18n: dentro

fn dir() -> PathBuf {
    tools::app_dir().join("ferramentas")
}

fn home() -> PathBuf {
    dir().join("python")
}

/// O yt-dlp (o arquivo único em Python, "zipimport", da página de versões dele).
pub fn ytdlp_file() -> PathBuf {
    dir().join("yt-dlp")
}

fn python_installed() -> bool {
    home().join("lib").join(LIBPYTHON).is_file()
}

pub fn installed() -> bool {
    python_installed() && ytdlp_file().is_file()
}

/// Baixa o que faltar (Python e yt-dlp), de 0 a 1 no progresso.
pub fn ensure(on_progress: &dyn Fn(f32), cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    let base = dir();
    std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
    let share = if python_installed() { 0.0 } else { 0.85 };
    if !python_installed() {
        let tgz = base.join(PYTHON.file);
        ai::download_verified(PYTHON.url, &tgz, PYTHON.sha256, PYTHON.size, PYTHON.label, &|p| on_progress(p * share), cancelled)?;
        let tmp = base.join("python.novo");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        // só a biblioteca e a biblioteca-padrão (o pacote traz também cabeçalhos e um app de teste)
        // i18n: fora
        let st = tools::command(&tools::tar()).arg("-xzf").arg(&tgz).arg("-C").arg(&tmp).arg("./prefix/lib").status();
        // i18n: dentro
        let _ = std::fs::remove_file(&tgz);
        let _ = std::fs::remove_dir_all(home());
        if !st.is_ok_and(|s| s.success()) || std::fs::rename(tmp.join("prefix"), home()).is_err() || !python_installed() {
            let _ = std::fs::remove_dir_all(&tmp);
            return Err("não foi possível extrair o Python.".into());
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
    if !ytdlp_file().is_file() {
        let new = crate::integration::download_ytdlp(&base, &|p| on_progress(share + p * (1.0 - share)))?;
        std::fs::rename(&new, ytdlp_file()).map_err(|e| e.to_string())?;
    }
    on_progress(1.0);
    Ok(())
}

/// Comando que roda `script` no Python baixado.
pub fn command(script: &Path) -> Option<Command> {
    let launcher = tools::find_tool("pylaunch")?;
    let home = home();
    let mut c = tools::command(&launcher);
    c.env("PYTHONHOME", &home)
        .env("CONVER_LIBPYTHON", LIBPYTHON)
        .env("LD_LIBRARY_PATH", home.join("lib"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .arg(script);
    if let Some(ca) = certificates() {
        c.env("SSL_CERT_FILE", ca);
    }
    Some(c)
}

/// As autoridades de certificação do Android num arquivo só. A pasta do sistema tem um arquivo por autoridade,
/// mas com o nome pelo hash antigo do OpenSSL (o 3 não as acha por ela); do Android 14 em diante elas ficam no APEX.
fn certificates() -> Option<PathBuf> {
    let out = dir().join("autoridades.pem");
    if tools::file_size(&out) > 0 {
        return Some(out);
    }
    let src = ["/apex/com.android.conscrypt/cacerts", "/system/etc/security/cacerts"].into_iter().map(Path::new).find(|d| d.is_dir())?;
    let mut pem = String::new();
    for e in std::fs::read_dir(src).ok()?.flatten() {
        if let Ok(text) = std::fs::read_to_string(e.path()) {
            pem.push_str(&text);
            pem.push('\n');
        }
    }
    std::fs::create_dir_all(dir()).ok()?;
    std::fs::write(&out, pem).ok()?;
    Some(out)
}
