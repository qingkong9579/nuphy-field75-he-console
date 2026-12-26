//! 把应用图标打进 exe 的资源里。
//!
//! GPUI 在 Windows 上用 `LoadImageW(module, 1, IMAGE_ICON, ...)` 取窗口图标，
//! 也就是资源 ID 为 1 的 ICON；Explorer 也用同一份资源显示 exe 图标。

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app-icon.ico");
    println!("cargo:rerun-if-env-changed=RC_EXE");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest.join("assets").join("app-icon.ico");
    if !ico.is_file() {
        println!("cargo:warning=assets/app-icon.ico 不存在，跳过图标资源");
        return;
    }
    let Some(rc) = find_rc() else {
        println!("cargo:warning=找不到 rc.exe（Windows SDK），exe 不会内嵌图标");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc_file = out.join("app-icon.rc");
    let res_file = out.join("app-icon.res");
    // rc 文件里的路径要写成双反斜杠
    let ico_escaped = ico.to_string_lossy().replace('\\', "\\\\");
    let rc_text = format!("1 ICON \"{ico_escaped}\"\n");
    if let Err(e) = std::fs::write(&rc_file, rc_text) {
        println!("cargo:warning=写 app-icon.rc 失败：{e}");
        return;
    }

    let status = Command::new(&rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_file)
        .arg(&rc_file)
        .status();
    match status {
        Ok(s) if s.success() && res_file.is_file() => {
            println!("cargo:rustc-link-arg={}", res_file.display());
        }
        Ok(s) => println!("cargo:warning=rc.exe 退出码 {:?}，exe 不会内嵌图标", s.code()),
        Err(e) => println!("cargo:warning=调用 rc.exe 失败：{e}，exe 不会内嵌图标"),
    }
}

/// 找 Windows SDK 里的 rc.exe：优先 `RC_EXE`，然后扫 `Windows Kits\10\bin\<version>\x64`。
fn find_rc() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("RC_EXE") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for base in [
        r"C:\Program Files (x86)\Windows Kits\10\bin",
        r"C:\Program Files\Windows Kits\10\bin",
    ] {
        let base = Path::new(base);
        if base.is_dir() {
            roots.push(base.to_path_buf());
        }
    }
    if let Ok(dir) = std::env::var("WindowsSdkDir") {
        let bin = Path::new(&dir).join("bin");
        if bin.is_dir() {
            roots.push(bin);
        }
    }

    let mut versions: Vec<(Vec<u32>, PathBuf)> = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let ver: Vec<u32> = name
                .split('.')
                .filter_map(|n| n.parse::<u32>().ok())
                .collect();
            if ver.is_empty() {
                continue;
            }
            for arch in ["x64", "x86", "arm64"] {
                let candidate = path.join(arch).join("rc.exe");
                if candidate.is_file() {
                    versions.push((ver.clone(), candidate));
                    break;
                }
            }
        }
    }
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    versions.into_iter().next().map(|(_, p)| p)
}
