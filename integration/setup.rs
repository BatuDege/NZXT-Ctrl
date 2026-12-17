#![windows_subsystem = "windows"]

use std::os::windows::process::CommandExt;
use std::{env, fs, io, path::Path, process::Command};

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(owner: usize, text: *const u16, title: *const u16, flags: u32) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

fn show(de: &str, en: &str, flags: u32) -> bool {
    let german = unsafe { GetUserDefaultUILanguage() } & 0x3ff == 7;
    let message: Vec<_> = (if german { de } else { en })
        .encode_utf16()
        .chain([0])
        .collect();
    let title: Vec<_> = "NZXT Ctrl Setup".encode_utf16().chain([0]).collect();
    unsafe { MessageBoxW(0, message.as_ptr(), title.as_ptr(), flags) == 6 }
}

fn shell() -> io::Result<Command> {
    let mut command = Command::new(
        Path::new(&env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?)
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    command.creation_flags(0x08000000).args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
    ]);
    Ok(command)
}

fn powershell(script: &Path, args: &[&str]) -> io::Result<()> {
    let status = shell()?.arg("-File").arg(script).args(args).status()?;
    if !status.success() {
        return Err(io::Error::other(format!("{}: {status}", script.display())));
    }
    Ok(())
}

fn install() -> io::Result<()> {
    let dir =
        Path::new(&env::var_os("ProgramFiles").ok_or(io::ErrorKind::NotFound)?).join("NZXT-Ctrl");
    let app = dir.join("NZXT-Ctrl.exe");
    let version = env!("APP_VERSION");
    if env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--install-machine")
    {
        return install_machine(&dir, &app, version);
    }
    let legacy = Path::new(&env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?)
        .join(r"Programs\NZXT-Ctrl");
    if legacy.join("unins000.exe").exists() || legacy.join("maintenance.ps1").exists() {
        show(
            "Bitte zuerst die bisherige Benutzerinstallation über Windows deinstallieren. Behalte dabei deine Profile.",
            "Please uninstall the previous per-user installation through Windows first. Keep your profiles.",
            0x30,
        );
        std::process::exit(1);
    }
    let ask = 0x24;
    if !show(
        &format!(
            "NZXT Ctrl {version} installieren oder aktualisieren?\n\n{}\n\nLaufende Instanzen dieser Installation werden beendet.",
            dir.display()
        ),
        &format!(
            "Install or update NZXT Ctrl {version}?\n\n{}\n\nRunning instances of this installation will close.",
            dir.display()
        ),
        ask,
    ) {
        return Ok(());
    }
    let sensors = show(
        "PawnIO und den Sensordienst einrichten? Dafür sind Administratorrechte und ggf. ein Download erforderlich.",
        "Set up PawnIO and the sensor service? This requires administrator access and may require a download.",
        ask | 0x100,
    );
    // Keep sensor setup and the first app launch in the original user's session.
    let status = shell()?.env("NZXT_SETUP_EXE", env::current_exe()?)
        .args(["-Command", "$ErrorActionPreference='Stop'; $p = Start-Process -FilePath $env:NZXT_SETUP_EXE -ArgumentList '--install-machine' -Verb RunAs -Wait -PassThru; exit $p.ExitCode"])
        .status()?;
    if !status.success() {
        return Err(io::Error::other(
            "Windows: Installation abgebrochen / installation cancelled or failed",
        ));
    }
    if sensors
        && !Command::new(&app)
            .arg("--setup-install-sensors")
            .status()?
            .success()
    {
        show(
            "Sensor-Setup fehlgeschlagen. Du kannst es in der App erneut starten.",
            "Sensor setup failed. You can retry in the app.",
            0x30,
        );
    }
    if show(
        "Installation abgeschlossen. NZXT Ctrl jetzt starten?",
        "Installation complete. Start NZXT Ctrl now?",
        ask,
    ) {
        Command::new(app).current_dir(dir).spawn()?;
    }
    Ok(())
}

fn install_machine(dir: &Path, app: &Path, version: &str) -> io::Result<()> {
    fs::create_dir_all(dir.join("licenses/pawnio"))?;
    let files: &[(&str, &[u8])] = &[
        (
            "close-installed-app.ps1",
            include_bytes!("close-installed-app.ps1"),
        ),
        ("maintenance.ps1", include_bytes!("maintenance.ps1")),
        ("LICENSE", include_bytes!("../LICENSE")),
        (
            "THIRD-PARTY-NOTICES.md",
            include_bytes!("../THIRD-PARTY-NOTICES.md"),
        ),
        (
            "licenses/pawnio/NOTICE.md",
            include_bytes!("../assets/pawnio/NOTICE.md"),
        ),
        (
            "licenses/pawnio/COPYING",
            include_bytes!("../assets/pawnio/COPYING"),
        ),
        ("NZXT-Ctrl.exe", include_bytes!(env!("APP_BINARY"))),
    ];
    for &(name, data) in files {
        let path = dir.join(name);
        let stage = path.with_added_extension("new");
        fs::write(&stage, data)?;
        if path == app && app.exists() {
            powershell(
                &dir.join("close-installed-app.ps1"),
                &["-AppExe", app.to_str().ok_or(io::ErrorKind::InvalidInput)?],
            )?;
        }
        fs::rename(stage, path)?;
    }
    powershell(
        &dir.join("maintenance.ps1"),
        &["-Register", "-Version", version],
    )?;
    Ok(())
}

fn main() {
    if let Err(error) = install() {
        show(
            &format!("Installation fehlgeschlagen.\n{error}"),
            &format!("Installation failed.\n{error}"),
            0x10,
        );
        std::process::exit(1);
    }
}
