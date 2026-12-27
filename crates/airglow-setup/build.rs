//! Embeds the Airglow icon, version metadata and an asInvoker manifest into
//! `AirglowSetup.exe`, mirroring the main app's resource setup.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "../../hardware/build/native.rs"]
pub mod native;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/openrgb/launcher.rs");
    println!("cargo:rerun-if-changed=src/openrgb/server.rs");
    println!("cargo:rerun-if-changed=airglow-setup.manifest");
    println!("cargo:rerun-if-changed=../../airglow.ico");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    // Generate for the target, including Linux cross-builds. The permissions
    // and the bridge's separate six-channel registration remain unchanged.
    let linux = env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux");
    let (_, _, detectors) = native::read(linux).expect("native hardware metadata");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    fs::write(out_dir.join("native_detectors.rs"), format!("&{detectors:?}"))
        .expect("write native OpenRGB detector exclusions");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    build_openrgb_launcher(&out_dir);
    let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let (maj, min, pat) = parse_version_triple(&pkg_version);

    let ico_path = manifest_dir.join("..").join("..").join("airglow.ico");
    let ico_abs = fs::canonicalize(&ico_path).unwrap_or(ico_path);
    let ico_clean = strip_extended_prefix(&ico_abs);

    let manifest_src = manifest_dir.join("airglow-setup.manifest");
    let manifest_xml = fs::read_to_string(&manifest_src)
        .unwrap_or_else(|e| panic!("read {}: {e}", manifest_src.display()));
    let synced = sync_manifest_version(&manifest_xml, &format!("{maj}.{min}.{pat}.0"));
    let out_manifest = out_dir.join("airglow-setup.manifest");
    fs::write(&out_manifest, synced)
        .unwrap_or_else(|e| panic!("write {}: {e}", out_manifest.display()));

    let rc_content = format!(
        "1 ICON \"{}\"\r\n\
         1 24 \"{}\"\r\n\
         \r\n\
         1 VERSIONINFO\r\n\
         FILEVERSION {maj},{min},{pat},0\r\n\
         PRODUCTVERSION {maj},{min},{pat},0\r\n\
         FILEFLAGSMASK 0x3fL\r\n\
         FILEFLAGS 0x0L\r\n\
         FILEOS 0x40004L\r\n\
         FILETYPE 0x1L\r\n\
         FILESUBTYPE 0x0L\r\n\
         BEGIN\r\n\
             BLOCK \"StringFileInfo\"\r\n\
             BEGIN\r\n\
                 BLOCK \"040904B0\"\r\n\
                 BEGIN\r\n\
                     VALUE \"CompanyName\", \"Heavenlystorm\"\r\n\
                     VALUE \"FileDescription\", \"Airglow Setup - sensors, fans and lighting backend helper\"\r\n\
                     VALUE \"FileVersion\", \"{pkg_version}\"\r\n\
                     VALUE \"InternalName\", \"AirglowSetup\"\r\n\
                     VALUE \"LegalCopyright\", \"Copyright (c) 2026 Heavenlystorm (MIT License)\"\r\n\
                     VALUE \"OriginalFilename\", \"AirglowSetup.exe\"\r\n\
                     VALUE \"ProductName\", \"Airglow\"\r\n\
                     VALUE \"ProductVersion\", \"{pkg_version}\"\r\n\
                 END\r\n\
             END\r\n\
             BLOCK \"VarFileInfo\"\r\n\
             BEGIN\r\n\
                 VALUE \"Translation\", 0x0409, 0x04B0\r\n\
             END\r\n\
         END\r\n",
        escape_rc_path(&ico_clean),
        escape_rc_path(&out_manifest),
    );

    let rc_path = out_dir.join("airglow-setup.rc");
    let res_path = out_dir.join("airglow-setup.res");
    fs::write(&rc_path, rc_content).unwrap_or_else(|e| panic!("write {}: {e}", rc_path.display()));

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "gnu" {
        compile_with_windres(&rc_path, &res_path);
    } else {
        compile_with_rc(&rc_path, &res_path);
    }
    if target_env == "msvc" {
        // Restrict static DLL import loading to %SystemRoot%\System32 before main() runs.
        println!("cargo:rustc-link-arg-bin=airglow-setup=/DEPENDENTLOADFLAG:0x800");
    }
    println!(
        "cargo:rustc-link-arg-bin=airglow-setup={}",
        res_path.display()
    );
}

fn parse_version_triple(raw: &str) -> (u16, u16, u16) {
    let core = raw.split(['-', '+']).next().unwrap_or(raw);
    let mut parts = core.split('.');
    let maj = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let min = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let pat = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (maj, min, pat)
}

fn strip_extended_prefix(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    let norm = s.replace('/', "\\");
    if norm.len() >= 8 && norm[..8].eq_ignore_ascii_case(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{}", &norm[8..]))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

fn escape_rc_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

fn sync_manifest_version(xml: &str, version_quad: &str) -> String {
    let Some(name_pos) = xml.find("name=\"Heavenlystorm.AirglowSetup\"") else {
        return xml.to_string();
    };
    let tail = &xml[name_pos..];
    let Some(ver_rel) = tail.find("version=\"") else {
        return xml.to_string();
    };
    let val_start = name_pos + ver_rel + "version=\"".len();
    let Some(val_end_rel) = xml[val_start..].find('"') else {
        return xml.to_string();
    };
    let val_end = val_start + val_end_rel;
    let mut out = String::with_capacity(xml.len() + 8);
    out.push_str(&xml[..val_start]);
    out.push_str(version_quad);
    out.push_str(&xml[val_end..]);
    out
}

/// The launcher's bytes are part of the trusted helper. Never copy or run a
/// separate launcher from user-writable installer or portable-pack folders.
fn build_openrgb_launcher(out_dir: &Path) {
    let target = env::var("TARGET").expect("Cargo target");
    let mut rustc = Command::new(env::var_os("RUSTC").expect("Cargo rustc"));
    rustc.args([
        "--edition=2024",
        "--crate-name=airglow_openrgb",
        "--target",
        &target,
        "-Copt-level=z",
        "-Cpanic=abort",
        "-Cstrip=symbols",
    ]);
    if let Some(linker) = env::var_os("RUSTC_LINKER") {
        let mut flag = std::ffi::OsString::from("-Clinker=");
        flag.push(linker);
        rustc.arg(flag);
    }
    if target.ends_with("-msvc") {
        // /Brepro alone can retain a changing PDB identifier in the image.
        rustc.args([
            "-Ctarget-feature=+crt-static",
            "-Clink-arg=/DEPENDENTLOADFLAG:0x800",
            "-Clink-arg=/Brepro",
            "-Clink-arg=/DEBUG:NONE",
            "-Clink-arg=/INCREMENTAL:NO",
        ]);
    }
    let status = rustc
        .arg("src/openrgb/launcher.rs")
        .arg("-o")
        .arg(out_dir.join("AirglowOpenRGB.exe"))
        .status()
        .expect("compile Airglow's private OpenRGB launcher");
    assert!(status.success(), "OpenRGB launcher compilation failed");
}

fn compile_with_rc(rc_path: &Path, res_path: &Path) {
    let rc_exe = find_rc_exe().unwrap_or_else(|| {
        panic!(
            "Could not locate Windows SDK rc.exe to embed AirglowSetup resources. \
             Install the Windows 10/11 SDK or set the RC environment variable."
        )
    });
    let output = Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/c65001")
        .arg("/fo")
        .arg(res_path)
        .arg(rc_path)
        .output()
        .unwrap_or_else(|e| panic!("failed to run {}: {e}", rc_exe.display()));
    if !output.status.success() {
        panic!(
            "{} failed with status {}:\nstdout: {}\nstderr: {}",
            rc_exe.display(),
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn compile_with_windres(rc_path: &Path, res_path: &Path) {
    for tool in ["windres", "x86_64-w64-mingw32-windres", "llvm-windres"] {
        if let Ok(output) = Command::new(tool)
            .arg("-O")
            .arg("coff")
            .arg("-i")
            .arg(rc_path)
            .arg("-o")
            .arg(res_path)
            .output()
            && output.status.success()
        {
            return;
        }
    }
    panic!("Could not find windres to compile Windows resources for GNU target");
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Some(explicit) = env::var_os("RC") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let host_arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "x64",
    };
    let mut candidate_archs = vec![host_arch];
    for fallback in ["x64", "x86"] {
        if !candidate_archs.contains(&fallback) {
            candidate_archs.push(fallback);
        }
    }
    let mut roots = Vec::new();
    for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(pf) = env::var_os(env_key) {
            roots.push(
                PathBuf::from(pf)
                    .join("Windows Kits")
                    .join("10")
                    .join("bin"),
            );
        }
    }
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"));
    for bin_root in roots {
        if !bin_root.is_dir() {
            continue;
        }
        for arch in &candidate_archs {
            let mut versions: Vec<(Vec<u32>, PathBuf)> = Vec::new();
            if let Ok(entries) = fs::read_dir(&bin_root) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if !p.is_dir() {
                        continue;
                    }
                    let rc = p.join(arch).join("rc.exe");
                    if rc.is_file() {
                        let parts: Vec<u32> = entry
                            .file_name()
                            .to_string_lossy()
                            .split('.')
                            .filter_map(|s| s.parse().ok())
                            .collect();
                        versions.push((parts, rc));
                    }
                }
            }
            versions.sort_by(|a, b| b.0.cmp(&a.0));
            if let Some((_, best)) = versions.into_iter().next() {
                return Some(best);
            }
        }
    }
    None
}
