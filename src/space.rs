//! Liberar espaço: caches que crescem sem parar (temporários, shaders da GPU, relatórios de falha, downloads de
//! compiladores), compilações nas pastas de projetos (Rust, Node, CMake, Unity, Unreal, Godot, .NET, Gradle), a
//! lixeira, instantâneos dos emuladores Android e os discos do WSL (que só crescem: compactar devolve o espaço).

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SGroup {
    Caches,
    Builds,
    Emulators,
    Wsl,
}

pub const SGROUPS: [(SGroup, &str); 4] = [
    (SGroup::Caches, "Caches do Windows, da GPU e de ferramentas"),
    (SGroup::Builds, "Compilações nos projetos"),
    (SGroup::Emulators, "Emuladores Android"),
    (SGroup::Wsl, "Discos do WSL"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum How {
    /// Apaga o que está dentro da pasta (a pasta fica).
    Contents,
    /// Apaga a pasta toda.
    Whole,
    Recycle,
    /// Disco do WSL: só compacta.
    Compact,
}

#[derive(Clone, Debug)]
pub struct Spot {
    pub group: SGroup,
    pub label: String,
    pub path: PathBuf,
    pub size: u64,
    pub how: How,
    pub marked: bool,
    /// Dias desde a última mudança (compilações).
    pub age: Option<u32>,
}

fn env_dir(var: &str, rest: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(|v| PathBuf::from(v).join(rest))
}

/// Caches conhecidos: nome, pasta e se vem marcado.
fn known() -> Vec<(&'static str, Option<PathBuf>, bool)> {
    let home = crate::tools::home();
    let h = |r: &str| home.as_ref().map(|p| p.join(r));
    vec![
        ("Arquivos temporários", env_dir("LOCALAPPDATA", "Temp").filter(|d| d.is_dir()).or_else(|| Some(std::env::temp_dir())), true),
        ("Shaders do DirectX", env_dir("LOCALAPPDATA", "D3DSCache"), true),
        ("Shaders da AMD (DirectX)", env_dir("LOCALAPPDATA", r"AMD\DxCache"), true),
        ("Shaders da AMD (DirectX 12)", env_dir("LOCALAPPDATA", r"AMD\DxcCache"), true),
        ("Shaders da AMD (Vulkan)", env_dir("LOCALAPPDATA", r"AMD\VkCache"), true),
        ("Shaders da AMD (OpenGL)", env_dir("LOCALAPPDATA", r"AMD\GLCache"), true),
        ("Shaders da NVIDIA (DirectX)", env_dir("LOCALAPPDATA", r"NVIDIA\DXCache"), true),
        ("Shaders da NVIDIA (OpenGL)", env_dir("LOCALAPPDATA", r"NVIDIA\GLCache"), true),
        ("Shaders da Intel", env_dir("LOCALAPPDATA", r"Intel\ShaderCache"), true),
        ("Despejos de falhas", env_dir("LOCALAPPDATA", "CrashDumps"), true),
        ("Relatórios de erro", env_dir("LOCALAPPDATA", r"Microsoft\Windows\WER"), true),
        ("Downloads do cargo (Rust)", h(r".cargo\registry\cache"), false),
        ("Repositórios do cargo (Rust)", h(r".cargo\git\checkouts"), false),
        ("Cache do npm", env_dir("LOCALAPPDATA", "npm-cache"), false),
        ("Cache do pip", env_dir("LOCALAPPDATA", r"pip\Cache"), false),
        ("Cache do Gradle", h(r".gradle\caches"), false),
    ]
}

/// Tamanho de uma pasta (sem seguir atalhos nem junções).
pub fn dir_size(p: &Path) -> u64 {
    let Ok(md) = std::fs::symlink_metadata(p) else { return 0 };
    if md.file_type().is_symlink() {
        return 0;
    }
    if md.is_file() {
        return md.len();
    }
    let mut total = 0;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(e.path());
            } else if let Ok(m) = e.metadata() {
                total += m.len();
            }
        }
    }
    total
}

fn age_days(p: &Path) -> Option<u32> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    Some((std::time::SystemTime::now().duration_since(m).ok()?.as_secs() / 86_400) as u32)
}

/// O que se apaga de uma pasta de cache. Nos temporários, só o que não mudou nas últimas 24 horas (o resto pode ser
/// de um programa trabalhando agora).
fn entries(dir: &Path) -> Vec<PathBuf> {
    let temp = dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("temp"));
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !temp || std::fs::symlink_metadata(e.path()).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs() > 86_400))
        .map(|e| e.path())
        .collect()
}

/// Procura tudo. `progress` recebe o que está olhando agora.
pub fn scan(folders: &[PathBuf], progress: &dyn Fn(String)) -> Vec<Spot> {
    let mut out = Vec::new();
    for (label, dir, marked) in known() {
        let Some(dir) = dir.filter(|d| d.is_dir()) else { continue };
        progress(crate::i18n::tr(label));
        let size = entries(&dir).iter().map(|p| dir_size(p)).sum();
        if size >= 1 << 20 {
            out.push(Spot { group: SGroup::Caches, label: label.into(), path: dir, size, how: How::Contents, marked, age: None });
        }
    }
    let bin = recycle_size();
    if bin > 0 {
        out.push(Spot { group: SGroup::Caches, label: "Lixeira".into(), path: PathBuf::new(), size: bin, how: How::Recycle, marked: false, age: None });
    }
    for f in folders {
        progress(f.display().to_string());
        find_builds(f, 0, &mut out, progress);
    }
    // instantâneos dos emuladores (o aparelho em si fica)
    if let Some(avd) = crate::tools::home().map(|h| h.join(r".android\avd")) {
        for e in std::fs::read_dir(avd).into_iter().flatten().flatten() {
            let snaps = e.path().join("snapshots");
            if e.path().extension().is_some_and(|x| x == "avd") && snaps.is_dir() {
                let size = dir_size(&snaps);
                if size > 0 {
                    let name = e.path().file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    out.push(Spot { group: SGroup::Emulators, label: crate::i18n::tr(format!("Instantâneos do {name}")), path: snaps, size, how: How::Contents, marked: false, age: None });
                }
            }
        }
    }
    for (name, vhdx) in wsl_disks() {
        let size = std::fs::metadata(&vhdx).map(|m| m.len()).unwrap_or(0);
        out.push(Spot { group: SGroup::Wsl, label: name, path: vhdx, size, how: How::Compact, marked: false, age: None });
    }
    out
}

/// Pastas de compilação dentro de uma pasta de projetos.
fn find_builds(dir: &Path, depth: u32, out: &mut Vec<Spot>, progress: &dyn Fn(String)) {
    if depth > 7 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(kind) = build_kind(&p, &name) {
            if depth < 3 {
                progress(p.display().to_string());
            }
            let size = dir_size(&p);
            if size > 0 {
                let project = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                out.push(Spot { group: SGroup::Builds, label: format!("{project} · {kind}"), age: age_days(&p), path: p, size, how: How::Whole, marked: false });
            }
            continue;
        }
        if name.starts_with('.') || name.eq_ignore_ascii_case("node_modules") {
            continue;
        }
        find_builds(&p, depth + 1, out, progress);
    }
}

// i18n: fora
/// Que compilação é esta pasta (pelo que há ao lado dela).
fn build_kind(p: &Path, name: &str) -> Option<&'static str> {
    let parent = p.parent()?;
    let has = |f: &str| parent.join(f).exists();
    let any_ext = |ext: &str| std::fs::read_dir(parent).into_iter().flatten().flatten().any(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)));
    let n = name.to_lowercase();
    match n.as_str() {
        "target" if p.join("CACHEDIR.TAG").exists() || p.join(".rustc_info.json").exists() => Some("Rust"),
        "node_modules" if has("package.json") => Some("node_modules"),
        "library" | "temp" | "obj" if has("Assets") && has("ProjectSettings") => Some("Unity"),
        "deriveddatacache" | "intermediate" if any_ext("uproject") => Some("Unreal"),
        ".godot" if has("project.godot") => Some("Godot"),
        "obj" if any_ext("csproj") || any_ext("fsproj") => Some(".NET"),
        ".gradle" | "build" if has("build.gradle") || has("build.gradle.kts") => Some("Gradle"),
        "zig-cache" | ".zig-cache" | "zig-out" if has("build.zig") => Some("Zig"),
        _ if (n == "build" || n == "out" || n.starts_with("cmake-build-")) && p.join("CMakeCache.txt").exists() => Some("CMake"),
        _ => None,
    }
}
// i18n: dentro

/// Discos do WSL: nome da distribuição e o ext4.vhdx.
pub fn wsl_disks() -> Vec<(String, PathBuf)> {
    #[allow(unused_mut)]
    let mut v = Vec::new();
    #[cfg(windows)]
    {
        let hk = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
        if let Ok(lxss) = hk.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Lxss") {
            for id in lxss.enum_keys().flatten() {
                let Ok(k) = lxss.open_subkey(&id) else { continue };
                let name: String = k.get_value("DistributionName").unwrap_or_default();
                let base: String = k.get_value("BasePath").unwrap_or_default();
                let disk = PathBuf::from(base.trim_start_matches("\\\\?\\")).join("ext4.vhdx");
                if disk.is_file() {
                    v.push((name, disk));
                }
            }
        }
    }
    v
}

pub fn recycle_size() -> u64 {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
        let mut i = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
        // SAFETY: só preenche a estrutura passada (todas as unidades).
        if unsafe { SHQueryRecycleBinW(windows::core::PCWSTR::null(), &mut i) }.is_ok() {
            return i.i64Size.max(0) as u64;
        }
    }
    0
}

/// Apaga o que está marcado. Devolve quanto liberou e os erros.
pub fn clean(spots: &[Spot], progress: &dyn Fn(String)) -> (u64, Vec<String>) {
    let mut freed = 0;
    let mut errors = Vec::new();
    for s in spots.iter().filter(|s| s.marked) {
        progress(crate::i18n::tr(&s.label));
        match s.how {
            How::Contents => {
                // o que está em uso (temporários de programas abertos) fica: o resto sai
                let list = entries(&s.path);
                let before: u64 = list.iter().map(|p| dir_size(p)).sum();
                for p in &list {
                    let _ = if std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
                }
                freed += before.saturating_sub(list.iter().map(|p| dir_size(p)).sum());
            }
            How::Whole => match std::fs::remove_dir_all(&s.path) {
                Ok(()) => freed += s.size,
                Err(e) => {
                    let left = dir_size(&s.path);
                    freed += s.size.saturating_sub(left);
                    errors.push(format!("{}: {e}", s.path.display()));
                }
            },
            How::Recycle => {
                #[cfg(windows)]
                {
                    use windows::Win32::UI::Shell::{SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW};
                    // SAFETY: esvazia a lixeira de todas as unidades, sem janela.
                    if unsafe { SHEmptyRecycleBinW(None, windows::core::PCWSTR::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND) }.is_ok() {
                        freed += s.size;
                    }
                }
            }
            How::Compact => {}
        }
    }
    (freed, errors)
}

/// Compacta o disco de uma distribuição do WSL: apara o espaço livre por dentro, desliga o WSL e compacta como
/// administrador. Devolve o tamanho novo.
pub fn compact_wsl(name: &str, disk: &Path) -> Result<u64, String> {
    let wsl = Path::new("wsl");
    let _ = crate::tools::command(wsl).args(["-d", name, "-u", "root", "-e", "fstrim", "-a"]).status();
    let _ = crate::tools::command(wsl).arg("--shutdown").status();
    std::thread::sleep(std::time::Duration::from_secs(3));
    let log = crate::winsys::elevated(vec![crate::winsys::Act::Compact(disk.display().to_string())])?;
    if let Some((false, e)) = log.into_iter().find(|(ok, _)| !ok) {
        return Err(e);
    }
    Ok(std::fs::metadata(disk).map(|m| m.len()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_builds() {
        let root = std::env::temp_dir().join(format!("conver_espaco_{}", crate::tools::temp_tag()));
        let rust = root.join("jogo");
        std::fs::create_dir_all(rust.join("target/debug")).unwrap();
        std::fs::write(rust.join("target/CACHEDIR.TAG"), b"x").unwrap();
        std::fs::write(rust.join("target/debug/a.bin"), vec![0u8; 5000]).unwrap();
        let node = root.join("site");
        std::fs::create_dir_all(node.join("node_modules/x")).unwrap();
        std::fs::write(node.join("package.json"), b"{}").unwrap();
        std::fs::write(node.join("node_modules/x/i.js"), vec![0u8; 300]).unwrap();
        // pasta "target" que não é do Rust: fica
        std::fs::create_dir_all(root.join("outro/target")).unwrap();
        std::fs::write(root.join("outro/target/n.txt"), b"x").unwrap();
        let mut out = Vec::new();
        find_builds(&root, 0, &mut out, &|_| {});
        let mut labels: Vec<String> = out.iter().map(|s| s.label.clone()).collect();
        labels.sort();
        assert_eq!(labels, vec!["jogo · Rust", "site · node_modules"]);
        assert_eq!(out.iter().find(|s| s.label.contains("Rust")).unwrap().size, 5001);
        let mut spots = out.clone();
        spots.iter_mut().for_each(|s| s.marked = true);
        let (freed, errs) = clean(&spots, &|_| {});
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(freed, 5301);
        assert!(!rust.join("target").exists() && rust.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
