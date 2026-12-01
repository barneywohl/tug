fn main() {
    println!("cargo:rerun-if-env-changed=VITE_HB_DESKTOP_START_HERE");
    let start_here_enabled = std::env::var("VITE_HB_DESKTOP_START_HERE").ok().as_deref() == Some("1");
    println!("cargo:rustc-env=HB_DESKTOP_START_HERE={}", if start_here_enabled { "1" } else { "0" });
    tauri_build::build();
    link_compiler_rt_on_macos();
}

fn link_compiler_rt_on_macos() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let Ok(out) = std::process::Command::new("xcrun").args(["-f", "clang"]).output() else { return };
    let clang = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let Some(usr) = std::path::Path::new(&clang).parent().and_then(|b| b.parent()) else { return };
    let Ok(versions) = std::fs::read_dir(usr.join("lib/clang")) else { return };
    let mut candidates: Vec<std::path::PathBuf> = versions
        .flatten()
        .map(|e| e.path().join("lib/darwin/libclang_rt.osx.a"))
        .filter(|p| p.exists())
        .collect();
    candidates.sort();
    if let Some(lib) = candidates.pop() {
        println!("cargo:rustc-link-arg={}", lib.display());
    }
}
