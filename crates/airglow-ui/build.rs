//! Embeds the Windows application icon (`RT_ICON`), version metadata (`VS_VERSION_INFO`),
//! and application manifest (`RT_MANIFEST`) into the `airglow-ui` binary using the Windows
//! SDK resource compiler (`rc.exe`), with zero external build-dependency crates.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=airglow.manifest");
    println!("cargo:rerun-if-changed=../../airglow.ico");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".to_string());
    let (maj, min, pat) = parse_version_triple(&pkg_version);
    let version_quad = format!("{maj}.{min}.{pat}.0");

    let ico_path = manifest_dir.join("..").join("..").join("airglow.ico");
    let ico_abs = fs::canonicalize(&ico_path).unwrap_or(ico_path);
    let ico_clean = strip_extended_prefix(&ico_abs);

    let manifest_src_path = manifest_dir.join("airglow.manifest");
    let manifest_xml = fs::read_to_string(&manifest_src_path)
        .unwrap_or_else(|e| panic!("read {}: {e}", manifest_src_path.display()));
    let synced_manifest = sync_manifest_version(&manifest_xml, &version_quad);
    let out_manifest_path = out_dir.join("airglow.manifest");
    fs::write(&out_manifest_path, synced_manifest)
        .unwrap_or_else(|e| panic!("write {}: {e}", out_manifest_path.display()));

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
                     VALUE \"FileDescription\", \"Airglow - RGB lighting, fan curves, and hardware telemetry\"\r\n\
                     VALUE \"FileVersion\", \"{pkg_version}\"\r\n\
                     VALUE \"InternalName\", \"Airglow\"\r\n\
                     VALUE \"LegalCopyright\", \"Copyright (c) 2026 Heavenlystorm (MIT License)\"\r\n\
                     VALUE \"OriginalFilename\", \"Airglow.exe\"\r\n\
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
        escape_rc_path(&out_manifest_path),
    );

    let rc_path = out_dir.join("airglow.rc");
    let res_path = out_dir.join("airglow.res");
    fs::write(&rc_path, rc_content)
        .unwrap_or_else(|e| panic!("write {}: {e}", rc_path.display()));

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "gnu" {
        compile_with_windres(&rc_path, &res_path);
    } else {
        compile_with_rc(&rc_path, &res_path);
    }

    // Link the compiled .res strictly into the main `airglow-ui` executable (not unit tests/benches).
    println!("cargo:rustc-link-arg-bin=airglow-ui={}", res_path.display());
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
    if let Some(unc_rest) = s
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| s.strip_prefix(r"\\?\unc\"))
    {
        PathBuf::from(format!(r"\\{unc_rest}"))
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
    let Some(name_pos) = xml.find("name=\"Heavenlystorm.Airglow\"") else {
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

fn compile_with_rc(rc_path: &Path, res_path: &Path) {
    let rc_exe = find_rc_exe().unwrap_or_else(|| {
        panic!(
            "Could not locate Windows SDK rc.exe to embed Airglow icon/version/manifest resources. \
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
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        panic!(
            "{} failed with status {}:\nstdout: {stdout}\nstderr: {stderr}",
            rc_exe.display(),
            output.status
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

fn map_sdk_arch(arch: &str) -> &'static str {
    match arch {
        "x86" => "x86",
        "aarch64" | "arm64" => "arm64",
        "x86_64" | "x64" | "amd64" => "x64",
        _ => "x64",
    }
}

fn sdk_arch_candidates() -> Vec<&'static str> {
    let mut dirs = Vec::with_capacity(3);
    // Prefer host architecture first so rc.exe executes natively even when cross-compiling.
    dirs.push(map_sdk_arch(std::env::consts::ARCH));
    if let Ok(target_arch) = env::var("CARGO_CFG_TARGET_ARCH") {
        let mapped = map_sdk_arch(&target_arch);
        if !dirs.contains(&mapped) {
            dirs.push(mapped);
        }
    }
    for fallback in ["x64", "arm64", "x86"] {
        if !dirs.contains(&fallback) {
            dirs.push(fallback);
        }
    }
    dirs
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Some(explicit) = env::var_os("RC") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }

    let arch_dirs = sdk_arch_candidates();
    let host_arch_dir = map_sdk_arch(std::env::consts::ARCH);

    if let Some(ver_bin) = env::var_os("WindowsSdkVerBinPath") {
        let base = PathBuf::from(ver_bin);
        for arch_dir in &arch_dirs {
            let candidate = base.join(arch_dir).join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    if let (Some(sdk_dir), Some(sdk_ver)) = (env::var_os("WindowsSdkDir"), env::var_os("WindowsSDKVersion")) {
        let ver = sdk_ver.to_string_lossy();
        let ver_trimmed = ver.trim_end_matches(['\\', '/']);
        for arch_dir in &arch_dirs {
            let candidate = PathBuf::from(&sdk_dir)
                .join("bin")
                .join(ver_trimmed)
                .join(arch_dir)
                .join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                // If PATH points into a target-arch SDK bin subfolder, prefer the sibling host-arch folder.
                if let Some(leaf) = dir.file_name().and_then(|n| n.to_str())
                    && matches!(leaf, "x64" | "arm64" | "x86")
                    && !leaf.eq_ignore_ascii_case(host_arch_dir)
                    && let Some(parent) = dir.parent()
                {
                    let host_sibling = parent.join(host_arch_dir).join("rc.exe");
                    if host_sibling.is_file() {
                        return Some(host_sibling);
                    }
                }
                return Some(candidate);
            }
        }
    }

    let mut kit_roots = Vec::new();
    for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(pf) = env::var_os(env_key) {
            kit_roots.push(PathBuf::from(pf).join("Windows Kits").join("10").join("bin"));
        }
    }
    kit_roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"));

    for bin_root in kit_roots {
        if !bin_root.is_dir() {
            continue;
        }
        let mut versions: Vec<(usize, Vec<u32>, PathBuf)> = Vec::new();
        if let Ok(entries) = fs::read_dir(&bin_root) {
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_dir() {
                    continue;
                }
                for (arch_rank, arch_dir) in arch_dirs.iter().enumerate() {
                    let rc = p.join(arch_dir).join("rc.exe");
                    if rc.is_file() {
                        let name = entry.file_name();
                        let parts: Vec<u32> = name
                            .to_string_lossy()
                            .split('.')
                            .filter_map(|s| s.parse().ok())
                            .collect();
                        versions.push((arch_rank, parts, rc));
                        break;
                    }
                }
            }
        }
        versions.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
        if let Some((_, _, best)) = versions.into_iter().next() {
            return Some(best);
        }
        for arch_dir in &arch_dirs {
            let direct = bin_root.join(arch_dir).join("rc.exe");
            if direct.is_file() {
                return Some(direct);
            }
        }
    }

    for env_key in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(pf) = env::var_os(env_key) {
            for arch_dir in &arch_dirs {
                let candidate = PathBuf::from(&pf)
                    .join("Windows Kits")
                    .join("8.1")
                    .join("bin")
                    .join(arch_dir)
                    .join("rc.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    None
}
