//! conver-cli.exe: porta de entrada de linha de comando do Conver (scripts, .bat e agentes de IA via MCP).
//!
//! O Conver.exe é um programa de janela; o Windows não espera por ele num terminal e não mostra o que ele
//! escreve. Este executável de console só repassa os argumentos para o Conver.exe (modo `--cli`), com a
//! entrada e a saída do terminal, espera terminar e devolve o mesmo código de saída.

#![windows_subsystem = "console"]

use std::path::PathBuf;
use std::process::{Command, Stdio};

fn conver_exe() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let dir = me.parent()?;
    ["Conver.exe", "conver.exe", "conver"].iter().map(|n| dir.join(n)).find(|p| p.is_file())
}

/// Os programas abertos pelo Conver (ffmpeg, whisper, yt-dlp…) terminam junto com ele, mesmo se ele for fechado à força:
/// o processo entra num "job" que encerra todos os filhos quando o último identificador dele se fecha.
fn kill_children_on_exit() {
    #[cfg(windows)]
    // SAFETY: só cria um job, ajusta os limites dele e põe o próprio processo dentro; o identificador fica aberto
    // de propósito até o processo terminar.
    unsafe {
        use windows::Win32::System::JobObjects::*;
        let Ok(job) = CreateJobObjectW(None, windows::core::PCWSTR::null()) else { return };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
        if SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const std::ffi::c_void, size).is_ok() {
            let _ = AssignProcessToJobObject(job, windows::Win32::System::Threading::GetCurrentProcess());
        }
    }
}

fn main() {
    kill_children_on_exit();
    let Some(exe) = conver_exe() else {
        eprintln!("Conver.exe não encontrado ao lado do conver-cli.exe.");
        std::process::exit(2);
    };
    let status = Command::new(exe)
        .arg("--cli")
        .args(std::env::args_os().skip(1))
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();
    match status {
        Ok(s) => std::process::exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("não foi possível iniciar o Conver.exe: {e}");
            std::process::exit(2);
        }
    }
}
