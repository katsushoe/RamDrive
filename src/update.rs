use crate::wide;
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{ChildStdin, Command, Stdio},
    ptr::null_mut,
    sync::Mutex,
};
use windows_sys::Win32::{
    Foundation::*,
    System::{Registry::*, SystemInformation::GetSystemDirectoryW},
    UI::WindowsAndMessaging::*,
};

pub const FINISHED: u32 = WM_APP + 14;
const TIMER: usize = 901;
const KEY: &str = r"Software\RamDrive";
const FLAG: &str = "UpdateDisabled";
const FAILED: &str = "更新を確認できません。通信、インストール先、MSI と署名を確認してください。";

enum Check {
    Idle,
    Running,
    Done(bool, Result<(String, ChildStdin), &'static str>),
}
static STATE: Mutex<Check> = Mutex::new(Check::Idle);

pub unsafe fn enabled() -> bool {
    let mut value = 0u32;
    let result = RegGetValueW(
        HKEY_CURRENT_USER,
        wide(KEY).as_ptr(),
        wide(FLAG).as_ptr(),
        RRF_RT_REG_DWORD,
        null_mut(),
        (&mut value as *mut u32).cast(),
        &mut 4,
    );
    result == ERROR_FILE_NOT_FOUND || (result == ERROR_SUCCESS && value == 0)
}

pub unsafe fn schedule(h: HWND, retry: bool) {
    KillTimer(h, TIMER);
    if enabled() {
        SetTimer(h, TIMER, if retry { 60_000 } else { 86_400_000 }, None);
    }
}

pub unsafe fn toggle(h: HWND) {
    let disabled = u32::from(enabled());
    if RegSetKeyValueW(
        HKEY_CURRENT_USER,
        wide(KEY).as_ptr(),
        wide(FLAG).as_ptr(),
        REG_DWORD,
        (&disabled as *const u32).cast(),
        4,
    ) != ERROR_SUCCESS
    {
        crate::error();
    }
    schedule(h, true);
}

fn check(auto: bool) -> Result<(String, ChildStdin), &'static str> {
    let mut dir = [0; 512];
    let n = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), 512) } as usize;
    if n == 0 || n >= dir.len() {
        return Err(FAILED);
    }
    let system = std::path::PathBuf::from(String::from_utf16_lossy(&dir[..n]));
    let mut child = Command::new(system.join(r"WindowsPowerShell\v1.0\powershell.exe"))
        .current_dir(system)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("update.ps1"),
        ])
        .env("RAMDRIVE_PUBLIC", include_str!("update-public.txt").trim())
        .env("RAMDRIVE_VERSION", env!("CARGO_PKG_VERSION"))
        .env("RAMDRIVE_PID", std::process::id().to_string())
        .env("RAMDRIVE_AUTO", if auto { "1" } else { "0" })
        .env("RAMDRIVE_APP", std::env::current_exe().map_err(|_| FAILED)?)
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| FAILED)?;
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .map_err(|_| FAILED)?;
    match line.trim() {
        "CURRENT" => Err("最新版を使用しています。"),
        "UNAVAILABLE" => Err("GitHub で公開版を取得できませんでした。"),
        "WAIT" => Err("自動更新の再試行を待っています。"),
        s => Ok((
            s.strip_prefix("READY ").ok_or(FAILED)?.into(),
            child.stdin.take().unwrap(),
        )),
    }
}

unsafe fn info(h: HWND, message: &str) {
    MessageBoxW(
        h,
        wide(message).as_ptr(),
        wide("RamDrive 更新").as_ptr(),
        MB_ICONINFORMATION,
    );
}

pub unsafe fn start(h: HWND, auto: bool) {
    let mut state = STATE.lock().unwrap();
    if !matches!(*state, Check::Idle) {
        drop(state);
        if !auto {
            info(h, "更新を確認中です。");
        }
        return;
    }
    *state = Check::Running;
    let hwnd = h as usize;
    if std::thread::Builder::new()
        .spawn(move || {
            let result = check(auto);
            *STATE.lock().unwrap() = Check::Done(auto, result);
            if PostMessageW(hwnd as HWND, FINISHED, 0, 0) == 0 {
                *STATE.lock().unwrap() = Check::Idle;
            }
        })
        .is_err()
    {
        *state = Check::Idle;
        drop(state);
        if !auto {
            info(h, FAILED);
        }
    }
}

pub unsafe fn timer(h: HWND, id: usize, idle: bool) {
    if id == TIMER && enabled() {
        schedule(h, !idle);
        if idle {
            start(h, true);
        }
    }
}

pub unsafe fn finish(h: HWND, idle: bool) {
    let mut state = STATE.lock().unwrap();
    if !matches!(*state, Check::Done(..)) {
        return;
    }
    let Check::Done(auto, result) = std::mem::replace(&mut *state, Check::Idle) else {
        unreachable!()
    };
    drop(state);
    if !idle || (auto && (IsWindowVisible(h) != 0 || !enabled())) {
        if auto {
            schedule(h, true);
        } else {
            info(h, "操作が終了してからもう一度確認してください。");
        }
        return;
    }
    match result {
        Err(message) => {
            if !auto {
                info(h, message);
            }
        }
        Ok((version, mut pipe)) => {
            if !auto
                && MessageBoxW(
                    h,
                    wide(&format!(
                        "RamDrive {version} に更新しますか？\nトレイアプリを再起動します。"
                    ))
                    .as_ptr(),
                    wide("RamDrive 更新").as_ptr(),
                    MB_YESNO | MB_ICONQUESTION,
                ) != IDYES
            {
                return;
            }
            if pipe.write_all(b"GO\n").is_ok() {
                DestroyWindow(h);
            } else if !auto {
                info(h, FAILED);
            }
        }
    }
}
