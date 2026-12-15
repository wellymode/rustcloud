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
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let root_dir = manifest_dir.parent().unwrap();
    let payload_path = root_dir.join("target").join("release").join("rustcloud.exe");
    let assets_dir = root_dir.join("assets");
    let rc_path = manifest_dir.join("setup.rc");

    println!("cargo:rerun-if-changed={}", payload_path.display());
    println!("cargo:rerun-if-changed={}", rc_path.display());
    println!("cargo:rerun-if-changed={}", manifest_dir.join("setup.manifest").display());
    println!("cargo:rerun-if-changed={}", assets_dir.join("icon.ico").display());

    if !payload_path.is_file() {
        panic!(
            "Missing release binary at {}. Build it first with `cargo build --release` in the workspace root.",
            payload_path.display()
        );
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "msvc" {
        if let Some(rc_exe) = find_rc_exe() {
            let res_path = out_dir.join("rustcloud_setup_res.res");
            if let Ok(status) = Command::new(rc_exe)
                .arg("/nologo")
                .arg("/i")
                .arg(&assets_dir)
                .arg("/i")
                .arg(&manifest_dir)
                .arg("/fo")
                .arg(&res_path)
                .arg(&rc_path)
                .status()
            {
                if status.success() {
                    println!("cargo:rustc-link-arg-bin=rustcloud-setup={}", res_path.display());
                }
            }
        }
    }
}
