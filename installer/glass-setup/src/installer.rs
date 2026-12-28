//! Self-extracting overlay reader and Windows installation actions (copy binary,
//! Desktop/Start Menu shortcuts, HKCU Add/Remove Programs registration, uninstaller).

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Sender;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub const APP_NAME: &str = "Aeri Liquid Glass";
pub const APP_VERSION: &str = "10.1.0";
pub const EXE_NAME: &str = "Aeri-Liquid-Glass.exe";
pub const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Aeri-Liquid-Glass";
const MAGIC: &[u8; 8] = b"AERIGLAS";
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug)]
pub struct InstallOptions {
    pub install_dir: PathBuf,
    pub desktop_shortcut: bool,
    pub start_menu_shortcut: bool,
    pub register_uninstall: bool,
    #[allow(dead_code)]
    pub launch_after: bool,
}

#[derive(Clone, Debug)]
pub enum InstallMsg {
    Status { stage: u8, label: String, progress: f32, done_mb: f32, total_mb: f32 },
    Finished { exe_path: PathBuf },
    Failed(String),
}

pub enum PayloadSource {
    /// Embedded as binary overlay `[payload bytes][u64 len LE][b"AERIGLAS"]` inside self.
    Embedded { offset: u64, len: u64 },
    /// Fallback for local dev testing of the unstitched stub.
    External(PathBuf),
}

pub fn default_install_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Programs").join("Aeri-Liquid-Glass")
    } else {
        PathBuf::from(r"C:\Program Files\Aeri-Liquid-Glass")
    }
}

pub fn locate_payload() -> Option<PayloadSource> {
    if let Ok(self_exe) = std::env::current_exe() {
        if let Some((offset, len)) = read_trailer(&self_exe) {
            return Some(PayloadSource::Embedded { offset, len });
        }
        // Dev fallback: check sibling / repo target\release\ytm-rs.exe
        let candidates = [
            self_exe.parent().map(|p| p.join("ytm-rs.exe")),
            Some(PathBuf::from(r"C:\Users\soumya\.gemini\antigravity\scratch\aeri\target\release\ytm-rs.exe")),
        ];
        for c in candidates.into_iter().flatten() {
            if c.is_file() {
                return Some(PayloadSource::External(c));
            }
        }
    }
    None
}

pub fn payload_size_mb() -> f32 {
    match locate_payload() {
        Some(PayloadSource::Embedded { len, .. }) => len as f32 / (1024.0 * 1024.0),
        Some(PayloadSource::External(p)) => fs::metadata(p).map(|m| m.len() as f32 / (1024.0 * 1024.0)).unwrap_or(64.4),
        None => 64.4,
    }
}

fn read_trailer(path: &Path) -> Option<(u64, u64)> {
    let mut f = File::open(path).ok()?;
    let file_len = f.metadata().ok()?.len();
    if file_len < 16 {
        return None;
    }
    f.seek(SeekFrom::End(-16)).ok()?;
    let mut tail = [0u8; 16];
    f.read_exact(&mut tail).ok()?;
    if &tail[8..16] != MAGIC {
        return None;
    }
    let payload_len = u64::from_le_bytes(tail[0..8].try_into().ok()?);
    let offset = file_len.checked_sub(16)?.checked_sub(payload_len)?;
    if payload_len < 1024 {
        return None;
    }
    Some((offset, payload_len))
}

fn run_hidden(mut cmd: Command) -> io::Result<()> {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let status = cmd.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("command exited with {status}")))
    }
}

fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn create_shortcut(lnk_path: &Path, target: &Path, work_dir: &Path, desc: &str) -> io::Result<()> {
    if let Some(parent) = lnk_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $s = $ws.CreateShortcut({}); \
         $s.TargetPath = {}; \
         $s.WorkingDirectory = {}; \
         $s.IconLocation = {}; \
         $s.Description = {}; \
         $s.Save()",
        ps_quote(&lnk_path.to_string_lossy()),
        ps_quote(&target.to_string_lossy()),
        ps_quote(&work_dir.to_string_lossy()),
        ps_quote(&format!("{},0", target.to_string_lossy())),
        ps_quote(desc),
    );
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script]);
    run_hidden(cmd)
}

fn desktop_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Desktop"))
}

fn start_menu_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs"))
}

fn write_uninstaller(install_dir: &Path) -> io::Result<PathBuf> {
    let uninst = install_dir.join("uninstall.cmd");
    let desk_lnk = desktop_dir().map(|d| d.join(format!("{APP_NAME}.lnk"))).unwrap_or_default();
    let menu_lnk = start_menu_dir().map(|d| d.join(format!("{APP_NAME}.lnk"))).unwrap_or_default();
    let body = format!(
        "@echo off\r\n\
         echo Uninstalling {APP_NAME}...\r\n\
         taskkill /IM \"{EXE_NAME}\" /F >nul 2>&1\r\n\
         del /Q \"{}\" >nul 2>&1\r\n\
         del /Q \"{}\" >nul 2>&1\r\n\
         reg delete \"{UNINSTALL_KEY}\" /f >nul 2>&1\r\n\
         echo Removing installed files...\r\n\
         start \"\" /b cmd /c \"ping 127.0.0.1 -n 2 >nul & rmdir /s /q \"\"{}\"\"\"\r\n",
        desk_lnk.to_string_lossy(),
        menu_lnk.to_string_lossy(),
        install_dir.to_string_lossy(),
    );
    fs::write(&uninst, body)?;
    Ok(uninst)
}

fn register_uninstall_entry(install_dir: &Path, exe_path: &Path, uninst_path: &Path, size_kb: u64) -> io::Result<()> {
    let entries: &[(&str, &str, &str)] = &[
        ("DisplayName", "REG_SZ", APP_NAME),
        ("DisplayVersion", "REG_SZ", APP_VERSION),
        ("Publisher", "REG_SZ", "byteWizard-zero"),
        ("InstallLocation", "REG_SZ", &install_dir.to_string_lossy()),
        ("DisplayIcon", "REG_SZ", &exe_path.to_string_lossy()),
        ("UninstallString", "REG_SZ", &format!("\"{}\"", uninst_path.to_string_lossy())),
        ("URLInfoAbout", "REG_SZ", "https://github.com/byteWizard-zero/aeri-liquid-glass"),
        ("NoModify", "REG_DWORD", "1"),
        ("NoRepair", "REG_DWORD", "1"),
    ];
    for (name, ty, val) in entries {
        let mut cmd = Command::new("reg");
        cmd.args(["add", UNINSTALL_KEY, "/v", name, "/t", ty, "/d", val, "/f"]);
        run_hidden(cmd)?;
    }
    let mut cmd = Command::new("reg");
    cmd.args(["add", UNINSTALL_KEY, "/v", "EstimatedSize", "/t", "REG_DWORD", "/d", &size_kb.to_string(), "/f"]);
    let _ = run_hidden(cmd);
    Ok(())
}

pub fn run_install(opts: InstallOptions, tx: Sender<InstallMsg>) {
    let send = |m| {
        let _ = tx.send(m);
    };
    let Some(source) = locate_payload() else {
        send(InstallMsg::Failed("Installer payload not found inside executable.".into()));
        return;
    };

    if let Err(e) = fs::create_dir_all(&opts.install_dir) {
        send(InstallMsg::Failed(format!("Could not create folder:\n{e}")));
        return;
    }

    let exe_path = opts.install_dir.join(EXE_NAME);
    let (mut reader, total_len): (Box<dyn Read>, u64) = match source {
        PayloadSource::Embedded { offset, len } => {
            let self_exe = match std::env::current_exe() {
                Ok(p) => p,
                Err(e) => {
                    send(InstallMsg::Failed(format!("Could not open installer: {e}")));
                    return;
                }
            };
            let mut f = match File::open(self_exe) {
                Ok(f) => f,
                Err(e) => {
                    send(InstallMsg::Failed(format!("Could not read installer payload: {e}")));
                    return;
                }
            };
            if let Err(e) = f.seek(SeekFrom::Start(offset)) {
                send(InstallMsg::Failed(format!("Seek failed: {e}")));
                return;
            }
            (Box::new(f.take(len)), len)
        }
        PayloadSource::External(path) => {
            let len = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            match File::open(&path) {
                Ok(f) => (Box::new(f), len),
                Err(e) => {
                    send(InstallMsg::Failed(format!("Could not open payload: {e}")));
                    return;
                }
            }
        }
    };

    let total_mb = (total_len as f32 / (1024.0 * 1024.0)).max(0.01);
    let mut out = match File::create(&exe_path) {
        Ok(f) => f,
        Err(e) => {
            send(InstallMsg::Failed(format!(
                "Could not write {EXE_NAME}:\n{e}\n\nClose Aeri if it is currently running."
            )));
            return;
        }
    };

    let mut buf = vec![0u8; 512 * 1024];
    let mut copied: u64 = 0;
    let mut last_emit = 0.0_f32;
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Err(e) = out.write_all(&buf[..n]) {
                    send(InstallMsg::Failed(format!("Write error: {e}")));
                    return;
                }
                copied += n as u64;
                let frac = (copied as f32 / total_len.max(1) as f32).clamp(0.0, 1.0);
                if frac - last_emit >= 0.015 || frac >= 1.0 {
                    last_emit = frac;
                    send(InstallMsg::Status {
                        stage: 0,
                        label: format!("Extracting {EXE_NAME}…"),
                        progress: frac * 0.78,
                        done_mb: copied as f32 / (1024.0 * 1024.0),
                        total_mb,
                    });
                }
            }
            Err(e) => {
                send(InstallMsg::Failed(format!("Read error: {e}")));
                return;
            }
        }
    }
    let _ = out.flush();
    drop(out);

    // Stage 1: Write uninstaller helper script.
    let uninst_path = write_uninstaller(&opts.install_dir).ok();
    send(InstallMsg::Status {
        stage: 1,
        label: "Creating shortcuts…".into(),
        progress: 0.84,
        done_mb: total_mb,
        total_mb,
    });

    if opts.desktop_shortcut
        && let Some(dir) = desktop_dir()
    {
        let _ = create_shortcut(&dir.join(format!("{APP_NAME}.lnk")), &exe_path, &opts.install_dir, "Aeri Liquid Glass Music Player");
    }
    if opts.start_menu_shortcut
        && let Some(dir) = start_menu_dir()
    {
        let _ = create_shortcut(&dir.join(format!("{APP_NAME}.lnk")), &exe_path, &opts.install_dir, "Aeri Liquid Glass Music Player");
    }

    // Stage 2: Registry entry (per-user HKCU, zero admin prompt!).
    send(InstallMsg::Status {
        stage: 2,
        label: "Registering with Windows…".into(),
        progress: 0.94,
        done_mb: total_mb,
        total_mb,
    });
    if opts.register_uninstall
        && let Some(uninst) = uninst_path.as_deref()
    {
        let _ = register_uninstall_entry(&opts.install_dir, &exe_path, uninst, total_len / 1024);
    }

    send(InstallMsg::Status {
        stage: 3,
        label: "All set! Liquid Glass is ready.".into(),
        progress: 1.0,
        done_mb: total_mb,
        total_mb,
    });
    std::thread::sleep(std::time::Duration::from_millis(280));
    send(InstallMsg::Finished { exe_path });
}

pub fn launch_installed(exe_path: &Path) {
    let mut cmd = Command::new(exe_path);
    if let Some(dir) = exe_path.parent() {
        cmd.current_dir(dir);
    }
    let _ = cmd.spawn();
}

pub fn run_silent_install(install_dir: Option<PathBuf>) -> i32 {
    let (tx, rx) = std::sync::mpsc::channel();
    let opts = InstallOptions {
        install_dir: install_dir.unwrap_or_else(default_install_dir),
        desktop_shortcut: false,
        start_menu_shortcut: false,
        register_uninstall: true,
        launch_after: false,
    };
    run_install(opts, tx);
    let mut code = 1;
    while let Ok(msg) = rx.recv() {
        match msg {
            InstallMsg::Finished { .. } => code = 0,
            InstallMsg::Failed(e) => {
                eprintln!("Install failed: {e}");
                code = 1;
            }
            InstallMsg::Status { .. } => {}
        }
    }
    code
}
