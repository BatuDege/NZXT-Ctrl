use std::{fs, io, path::Path, process::Command};

fn main() -> io::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = "x86_64-pc-windows-msvc";
    let dir = root.join("target/installer");
    fs::create_dir_all(&dir)?;
    let status = Command::new(env!("CARGO"))
        .current_dir(root)
        .args([
            "build",
            "--release",
            "--locked",
            "--bin",
            "NZXT-Ctrl",
            "--target",
            target,
            "--target-dir",
            "target",
        ])
        .status()?;
    if !status.success() {
        return Err(io::Error::other("Release build failed"));
    }

    let output = dir.join("NZXT-Ctrl-Setup.exe");
    let icon = Path::new(env!("OUT_DIR")).join("app-icon.lib");
    let status = Command::new("rustc")
        .current_dir(root)
        .args([
            "--edition=2024",
            "--target",
            target,
            "-O",
            "integration/setup.rs",
            "-C",
        ])
        .arg(format!("link-arg={}", icon.display()))
        .arg("-o")
        .arg(&output)
        .env("APP_VERSION", env!("CARGO_PKG_VERSION"))
        .env(
            "APP_BINARY",
            root.join("target")
                .join(target)
                .join("release/NZXT-Ctrl.exe"),
        )
        .status()?;
    if !status.success() {
        return Err(io::Error::other("Setup build failed"));
    }
    println!("{}", output.display());
    Ok(())
}
