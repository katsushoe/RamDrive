use crate::{
    aim::{self, wide, Result},
    profile::Profile,
    startup, template,
};
use std::{
    path::Path,
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::*,
    UI::WindowsAndMessaging::GetShellWindow,
};

const KEY: &str = r"SOFTWARE\RamDrive\Boot";
const FAILED: &str = "Windows 起動時の RAM ディスク作成結果を確認できません。";

fn valid_pair(pair: &str) -> bool {
    pair.len() == 32 && pair.bytes().all(|b| b.is_ascii_hexdigit())
}

// One volatile value per task pair. Only the elevated launcher writes it.
struct State(HKEY, Vec<u16>);
impl State {
    fn open(pair: &str) -> Result<Self> {
        if !valid_pair(pair) {
            return Err(FAILED.into());
        }
        let mut key = null_mut();
        let result = unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                wide(KEY).as_ptr(),
                0,
                null(),
                REG_OPTION_VOLATILE,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                null(),
                &mut key,
                null_mut(),
            )
        };
        if result != ERROR_SUCCESS {
            return Err(FAILED.into());
        }
        Ok(Self(key, wide(pair)))
    }
    fn write(&self, value: &str) -> Result<()> {
        let data = wide(value);
        let status = unsafe {
            RegSetValueExW(
                self.0,
                self.1.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(FAILED.into());
        }
        Ok(())
    }
    fn read(&self) -> Result<String> {
        let mut data = [0u16; 128];
        let mut len = std::mem::size_of_val(&data) as u32;
        match unsafe {
            RegGetValueW(
                self.0,
                null(),
                self.1.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                data.as_mut_ptr().cast(),
                &mut len,
            )
        } {
            ERROR_FILE_NOT_FOUND => Ok(String::new()),
            ERROR_SUCCESS => Ok(String::from_utf16_lossy(&data)
                .trim_end_matches('\0')
                .into()),
            _ => Err(FAILED.into()),
        }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

pub fn run(args: &[String]) -> Result<()> {
    let [pair, value] = args else {
        return Err(FAILED.into());
    };
    let p = Profile::decode(value).ok_or(FAILED)?;
    let state = State::open(pair)?;
    startup::traced(true, || {
        startup::stage(&format!("inspect {} {}MiB", p.drive, p.size));
        let previous = state.read()?;
        state.write("busy")?;
        let result = prepare(&p, &previous);
        if result.is_err() {
            state.write("failed")?;
        }
        state.write(&result?)
    })
}

fn prepare(p: &Profile, previous: &str) -> Result<String> {
    aim::wait_for_driver()?;
    let status = aim::inspect(&p.drive)?;
    if !status.available {
        startup::stage("already mounted");
        if let Some(id) = status.id {
            let marker = marker(&p.drive, &id);
            if marker == previous {
                return Ok(marker);
            }
        }
        return Ok("done".into());
    }
    let created = aim::create(&p.drive, &p.size, &p.fs, p.kind, p.large)?;
    startup::stage("mounted");
    Ok(format!("{} {}", p.drive, created.root.display()))
}

fn marker(drive: &str, id: &[u16]) -> String {
    format!(
        "{drive} {}",
        String::from_utf16_lossy(id).trim_end_matches('\0')
    )
}

pub fn finish(pair: &str) -> Result<()> {
    let state = State::open(pair)?;
    let start = Instant::now();
    let pending =
        loop {
            let value = state.read()?;
            match value.as_str() {
                "done" => return Ok(()),
                "failed" => return Err(
                    "Windows 起動時の自動作成に失敗しました。LastBootCreate を確認してください。"
                        .into(),
                ),
                "" if start.elapsed() > Duration::from_secs(30) => return Err(FAILED.into()),
                "busy" if start.elapsed() > Duration::from_secs(1080) => return Err(FAILED.into()),
                "" | "busy" => thread::sleep(Duration::from_millis(500)),
                _ => break value,
            }
        };
    let (drive, root) = pending.split_once(' ').ok_or(FAILED)?;
    let id = aim::inspect(drive)?.id.ok_or(FAILED)?;
    if pending != marker(drive, &id) {
        return Err(FAILED.into());
    }
    while unsafe { GetShellWindow() }.is_null() {
        if start.elapsed() > Duration::from_secs(120) {
            return Err(FAILED.into());
        }
        thread::sleep(Duration::from_millis(250));
    }
    // Consume before copying so a partial copy is never repeated on next sign-in.
    if state.read()? != pending {
        return Err(FAILED.into());
    }
    state.write("done")?;
    template::apply(Path::new(root), false)?;
    startup::stage("initialized");
    Ok(())
}

#[test]
fn pair_and_volume_binding() {
    assert!(valid_pair("1234567890abcdef1234567890abcdef"));
    assert!(!valid_pair("..\\invalid"));
    assert!(!valid_pair(""));
    let id = wide(r"\\?\Volume{abc}\");
    assert_eq!(marker("R:", &id), r"R: \\?\Volume{abc}\");
    assert_ne!(marker("T:", &id), marker("R:", &id));
    assert!(run(&["invalid".into(), "C:|2048|NTFS|0|0".into()]).is_err());
}
