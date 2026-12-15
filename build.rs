use std::env;
use std::path::PathBuf;
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits_bin = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = std::fs::read_dir(&kits_bin).ok()?;
    let mut versions: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    for dir in versions.into_iter().rev() {
        let cand = dir.join("x64").join("rc.exe");
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/icon.png");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let assets_dir = manifest_dir.join("assets");
    let rc_path = assets_dir.join("app.rc");
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_env == "msvc" {
        let Some(rc_exe) = find_rc_exe() else {
            println!("cargo:warning=rc.exe not found; skipping Windows .exe icon resource");
            return;
        };
        let res_path = out_dir.join("rustcloud_res.res");
        let status = Command::new(rc_exe)
            .arg("/nologo")
            .arg("/i")
            .arg(&assets_dir)
            .arg("/fo")
            .arg(&res_path)
            .arg(&rc_path)
            .status();

        if let Ok(s) = status {
            if s.success() {
                println!("cargo:rustc-link-arg-bin=rustcloud={}", res_path.display());
            }
        }
        return;
    }

    let obj_path = out_dir.join("rustcloud_res.o");
    let windres = if target_env == "gnu"
        && Command::new("x86_64-w64-mingw32-windres")
            .arg("--version")
            .output()
            .is_ok()
    {
        "x86_64-w64-mingw32-windres"
    } else {
        "windres"
    };

    if let Ok(s) = Command::new(windres)
        .arg("-I")
        .arg(&assets_dir)
        .arg(&rc_path)
        .arg("-O")
        .arg("coff")
        .arg("-o")
        .arg(&obj_path)
        .status()
    {
        if s.success() {
            println!("cargo:rustc-link-arg-bin=rustcloud={}", obj_path.display());
        }
    }
}
