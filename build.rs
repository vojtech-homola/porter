use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=assets/porter.ico");
    println!("cargo:rerun-if-changed=assets/porter.rc");
    match env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => return,
        Ok("windows") => {}
        _ => panic!("Porter supports Windows and macOS only"),
    }
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let resource = out_dir.join("porter.rc");
    let out = out_dir.join("porter.res");
    let contents = format!(
        include_str!("assets/porter.rc"),
        version = env!("CARGO_PKG_VERSION"),
        major = env!("CARGO_PKG_VERSION_MAJOR"),
        minor = env!("CARGO_PKG_VERSION_MINOR"),
        patch = env!("CARGO_PKG_VERSION_PATCH"),
    );
    std::fs::write(&resource, contents).expect("Failed to write Porter version resources");
    let mut candidates = vec![];
    if let Some(sdk) = env::var_os("WindowsSdkDir") {
        let bin = PathBuf::from(sdk).join("bin");
        add_candidates(&bin, &mut candidates);
    }
    if let Some(program_files) = env::var_os("ProgramFiles(x86)") {
        add_candidates(
            &PathBuf::from(program_files).join("Windows Kits/10/bin"),
            &mut candidates,
        );
    }
    let compiler = candidates
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("rc.exe"));
    let status = Command::new(compiler)
        .current_dir("assets")
        .arg("/nologo")
        .arg(format!("/fo{}", out.display()))
        .arg(resource)
        .status()
        .expect("Windows SDK resource compiler (rc.exe) is required");
    assert!(
        status.success(),
        "Failed to compile Porter executable resources"
    );
    println!("cargo:rustc-link-arg-bin=porter={}", out.display());
}
fn add_candidates(bin: &std::path::Path, candidates: &mut Vec<PathBuf>) {
    let mut versions: Vec<_> = std::fs::read_dir(bin)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    versions.sort();
    versions.reverse();
    candidates.extend(versions.into_iter().map(|p| p.join("x64/rc.exe")));
}
