use crate::{aim, profile::Profile};
use std::{
    env,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(PartialEq, Debug)]
pub enum Setting {
    Off,
    Tray,
    Disk(Profile),
}

impl Setting {
    fn value(&self) -> String {
        match self {
            Self::Off => "off".into(),
            Self::Tray => "--logon".into(),
            Self::Disk(p) => format!("--logon {}", p.encode()),
        }
    }
    fn parse(input: &str) -> Option<Self> {
        match input {
            "off" => Some(Self::Off),
            "--logon" => Some(Self::Tray),
            _ => Profile::decode(input.strip_prefix("--logon ")?).map(Self::Disk),
        }
    }
}

pub fn task(setting: Option<&Setting>) -> aim::Result<Setting> {
    run_task(setting, None)
}

pub fn migrate() -> aim::Result<()> {
    let current = task(None)?;
    if current != Setting::Off {
        run_task(Some(&current), Some(&current.value()))?;
    }
    Ok(())
}

fn run_task(setting: Option<&Setting>, expected: Option<&str>) -> aim::Result<Setting> {
    let value = setting.map(Setting::value).unwrap_or_else(|| "read".into());
    let failed =
        "自動起動設定を確認できません。インストール先とタスク スケジューラを確認してください。";
    let mut dir = [0u16; 512];
    let n = unsafe {
        windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(dir.as_mut_ptr(), 512)
    } as usize;
    if n == 0 || n >= dir.len() {
        return Err(failed.into());
    }
    let ps = std::path::PathBuf::from(String::from_utf16_lossy(&dir[..n]))
        .join(r"WindowsPowerShell\v1.0\powershell.exe");
    let mut child = Command::new(ps)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("startup.ps1").trim_start_matches('\u{feff}'),
        ])
        .env("RAMDRIVE_APP", env::current_exe().map_err(|_| failed)?)
        .env("RAMDRIVE_SETTING", value)
        .env("RAMDRIVE_PREVIOUS", expected.unwrap_or_default())
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failed)?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err(failed.into()),
            Ok(None) if start.elapsed() < Duration::from_secs(45) => {
                thread::sleep(Duration::from_millis(60))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed.into());
            }
        }
    }
    let output = child.wait_with_output().map_err(|_| failed)?;
    let actual = Setting::parse(String::from_utf8_lossy(&output.stdout).trim()).ok_or(failed)?;
    if setting.is_some_and(|s| s != &actual) {
        return Err(failed.into());
    }
    Ok(actual)
}

pub struct Resize {
    previous: String,
    updated: Setting,
}

impl Resize {
    pub fn prepare(drive: &str, size: &str) -> aim::Result<Self> {
        Self::from_setting(task(None)?, drive, size)
    }
    fn from_setting(current: Setting, drive: &str, size: &str) -> aim::Result<Self> {
        let previous = current.value();
        let Setting::Disk(mut disk) = current else {
            return Err("自動作成が無効です。「自動起動設定…」で有効にするか、容量の反映をオフにしてください。".into());
        };
        if disk.drive != drive {
            return Err(format!(
                "自動作成の対象は {} です。{drive} の容量は反映できません。",
                disk.drive
            ));
        }
        disk.size = size.into();
        if Profile::decode(&disk.encode()).is_none() {
            return Err(
                "自動起動設定の大容量ファイル向けには 1024 MiB 以上を指定してください。".into(),
            );
        }
        Ok(Self {
            previous,
            updated: Setting::Disk(disk),
        })
    }
    pub fn commit(self) -> aim::Result<()> {
        run_task(Some(&self.updated), Some(&self.previous)).map(|_| ())
    }
}

#[test]
fn resize_keeps_startup_options() {
    let stored = || Setting::parse("--logon R:|1024|NTFS|1|1").unwrap();
    let change = Resize::from_setting(stored(), "R:", "2048").unwrap();
    assert_eq!(change.previous, "--logon R:|1024|NTFS|1|1");
    assert_eq!(change.updated.value(), "--logon R:|2048|NTFS|1|1");
    assert!(Resize::from_setting(stored(), "R:", "512").is_err());
    assert!(Resize::from_setting(stored(), "T:", "2048").is_err());
    for setting in [Setting::Off, Setting::Tray] {
        assert!(Resize::from_setting(setting, "R:", "2048").is_err());
    }
}

thread_local! {
    static TRACE:std::cell::RefCell<Option<(Instant,String)>>=const {std::cell::RefCell::new(None)};
    static BOOT:std::cell::Cell<bool>=const {std::cell::Cell::new(false)};
}
pub fn stage(message: &str) {
    use windows_sys::Win32::System::Registry::*;
    TRACE.with_borrow_mut(|trace| {
        if let Some((start, log)) = trace {
            log.push_str(&format!(" | {}ms {message}", start.elapsed().as_millis()));
            let data = aim::wide(log);
            unsafe {
                RegSetKeyValueW(
                    if BOOT.get() {
                        HKEY_LOCAL_MACHINE
                    } else {
                        HKEY_CURRENT_USER
                    },
                    aim::wide(r"Software\RamDrive").as_ptr(),
                    aim::wide(if BOOT.get() {
                        "LastBootCreate"
                    } else {
                        "LastAutoCreate"
                    })
                    .as_ptr(),
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                );
            }
        }
    });
}
pub fn automatic(args: &[String]) -> aim::Result<()> {
    traced(false, || logon(args))
}
pub fn traced(boot: bool, work: impl FnOnce() -> aim::Result<()>) -> aim::Result<()> {
    BOOT.set(boot);
    TRACE.set(Some((
        Instant::now(),
        format!("pid={}", std::process::id()),
    )));
    stage("start");
    let result = work();
    match &result {
        Ok(()) => stage("OK"),
        Err(e) => stage(&format!("ERROR {e}")),
    }
    TRACE.set(None);
    BOOT.set(false);
    result
}
fn logon(args: &[String]) -> aim::Result<()> {
    match args {
        [] => Ok(()),
        [flag] if flag == "--logon" => Ok(()),
        [flag, pair] if flag == "--tray" => crate::boot::finish(pair),
        [flag, value] if flag == "--logon" => {
            let p = Profile::decode(value).ok_or("自動作成の設定が無効です。")?;
            // A pre-upgrade task can still fire once before the user opens settings.
            let setting = Setting::Disk(p);
            let migration = run_task(Some(&setting), Some(&setting.value()));
            let Setting::Disk(p) = setting else {
                unreachable!()
            };
            stage(&format!("inspect {} {}MiB", p.drive, p.size));
            if aim::inspect(&p.drive)?.available {
                let created = aim::create(&p.drive, &p.size, &p.fs, p.kind, p.large)?;
                stage("mounted");
                crate::template::apply(&created.root, false)?;
                stage("initialized");
            } else {
                stage("already mounted");
            }
            migration.map(|_| ())
        }
        _ => Err("起動引数を確認してください。".into()),
    }
}

#[test]
fn settings_and_logon() {
    for v in [
        "off",
        "--logon",
        "--logon Z:|1024|NTFS|1|1",
        "--logon D:|64|exFAT|0|0",
    ] {
        assert_eq!(Setting::parse(v).unwrap().value(), v);
    }
    assert!(logon(&[]).is_ok());
    assert!(logon(&["--logon".into()]).is_ok());
    for v in [
        "C:|64|NTFS|0|0",
        "R:|1024|NTFS|0|1",
        "R:|64|NTFS|1|0 /x",
        "",
    ] {
        assert!(logon(&["--logon".into(), v.into()]).is_err());
    }
}
