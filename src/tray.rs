use crate::{aim, dialog, error, update, wide};
use std::{
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Mutex,
    },
    thread,
};
use windows_sys::Win32::{
    Foundation::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled},
        Shell::*,
        WindowsAndMessaging::*,
    },
};

const TRAY: u32 = WM_APP + 10;
const READY: u32 = WM_APP + 11;
const OPEN: u32 = WM_APP + 12;
const CREATED: u32 = WM_APP + 13;
static CREATING: AtomicBool = AtomicBool::new(false);
static COMPLETED: Mutex<Option<aim::Result<()>>> = Mutex::new(None);
static TASKBAR: AtomicU32 = AtomicU32::new(0);
static SCANNING: AtomicBool = AtomicBool::new(false);
static AGAIN: AtomicBool = AtomicBool::new(false);
static RESULT: Mutex<Option<aim::Result<aim::Inventory>>> = Mutex::new(None);

unsafe fn notify(h: HWND, action: u32) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: h,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: TRAY,
        hIcon: LoadIconW(GetModuleHandleW(null()), 1usize as _),
        ..Default::default()
    };
    let tip = wide("RamDrive ・ ダブルクリックで一覧を開く");
    data.szTip[..tip.len()].copy_from_slice(&tip);
    Shell_NotifyIconW(action, &data) != 0
}

unsafe fn selected(h: HWND) -> Option<usize> {
    let index = SendDlgItemMessageW(h, 201, LB_GETCURSEL, 0, 0);
    if index < 0 {
        return None;
    }
    let key = SendDlgItemMessageW(h, 201, LB_GETITEMDATA, index as usize, 0) as usize;
    (68..=90).contains(&key).then_some(key)
}

unsafe fn render(h: HWND, result: aim::Result<aim::Inventory>) {
    let old = selected(h);
    SendDlgItemMessageW(h, 201, LB_RESETCONTENT, 0, 0);
    let message = match result {
        Err(e) => e,
        Ok(items) => {
            let mut index = 0;
            for (key, line) in &items.disks {
                let row =
                    SendDlgItemMessageW(h, 201, LB_ADDSTRING, 0, wide(line).as_ptr() as isize);
                if row < 0 {
                    continue;
                }
                SendDlgItemMessageW(h, 201, LB_SETITEMDATA, row as usize, *key as isize);
                if old == Some(*key as usize) {
                    index = row as usize;
                }
            }
            SendDlgItemMessageW(h, 201, LB_SETCURSEL, index, 0);
            if !items.unverified.is_empty() {
                format!(
                    "確認できないドライブがあります。 {}",
                    items.unverified.join(" ")
                )
            } else if items.disks.is_empty() {
                "RAM ディスクはありません。「作成設定…」から作成できます。".into()
            } else {
                format!(
                    "{} 台  ・  行をダブルクリックすると管理画面が開きます。",
                    items.disks.len()
                )
            }
        }
    };
    SetDlgItemTextW(h, 202, wide(&message).as_ptr());
    EnableWindow(GetDlgItem(h, 205), selected(h).is_some() as i32);
    EnableWindow(GetDlgItem(h, 204), 1);
}

unsafe fn refresh(h: HWND) {
    if CREATING.load(Ordering::Relaxed) {
        SetDlgItemTextW(
            h,
            202,
            wide("自動作成の結果と初期フォルダを確認しています…").as_ptr(),
        );
        return;
    }
    if SCANNING.swap(true, Ordering::Relaxed) {
        AGAIN.store(true, Ordering::Relaxed);
        return;
    }
    EnableWindow(GetDlgItem(h, 204), 0);
    SetDlgItemTextW(h, 202, wide("ドライブを確認しています…").as_ptr());
    let hwnd = h as usize;
    if thread::Builder::new()
        .spawn(move || {
            let rows = aim::inventory();
            *RESULT.lock().unwrap() = Some(rows);
            PostMessageW(hwnd as HWND, READY, 0, 0);
        })
        .is_err()
    {
        SCANNING.store(false, Ordering::Relaxed);
        render(
            h,
            Err("一覧を取得できませんでした。「更新」で再試行してください。".into()),
        );
    }
}

unsafe fn popup(h: HWND) -> usize {
    let menu = LoadMenuW(GetModuleHandleW(null()), 300usize as _);
    if menu.is_null() {
        error();
        return 0;
    }
    if update::enabled() {
        CheckMenuItem(GetSubMenu(menu, 0), 306, MF_BYCOMMAND | MF_CHECKED);
    }
    let mut pt = POINT::default();
    GetCursorPos(&mut pt);
    SetForegroundWindow(h);
    let id = TrackPopupMenu(
        GetSubMenu(menu, 0),
        TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
        pt.x,
        pt.y,
        0,
        h,
        null(),
    );
    PostMessageW(h, WM_NULL, 0, 0);
    DestroyMenu(menu);
    id as usize
}

unsafe fn open(h: HWND) {
    ShowWindow(h, SW_RESTORE);
    SetForegroundWindow(h);
    refresh(h);
}

unsafe fn command(h: HWND, id: usize) {
    if CREATING.load(Ordering::Relaxed) && matches!(id, 203 | 205 | 303..=305) {
        open(h);
        return;
    }
    match id {
        301 | 204 => open(h),
        306 => update::toggle(h),
        307 => update::start(h, false),
        305 => {
            if DialogBoxParamW(
                GetModuleHandleW(null()),
                500usize as _,
                h,
                Some(crate::template::dialog),
                0,
            ) == -1
            {
                error();
            }
        }
        304 => {
            if DialogBoxParamW(GetModuleHandleW(null()), 400usize as _, h, Some(dialog), -1) == -1 {
                error();
            }
        }
        203 | 205 => {
            let target = if id == 203 {
                1
            } else if let Some(key) = selected(h) {
                key as isize
            } else {
                return;
            };
            if DialogBoxParamW(
                GetModuleHandleW(null()),
                100usize as _,
                h,
                Some(dialog),
                target,
            ) == -1
            {
                error();
            }
            if IsWindowVisible(h) != 0 {
                refresh(h);
            }
        }
        302 => {
            MessageBoxW(
                h,
                wide(concat!(
                    "RamDrive ",
                    env!("CARGO_PKG_VERSION"),
                    "\nWindows 11 x64  /  Arsenal Image Mounter"
                ))
                .as_ptr(),
                wide("バージョン情報").as_ptr(),
                MB_ICONINFORMATION,
            );
        }
        2 => {
            ShowWindow(h, SW_HIDE);
        }
        303 => {
            DestroyWindow(h);
        }
        _ => {}
    }
}

unsafe fn idle(h: HWND) -> bool {
    IsWindowEnabled(h) != 0
        && !CREATING.load(Ordering::Relaxed)
        && !SCANNING.load(Ordering::Relaxed)
}

unsafe extern "system" fn window(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    match msg {
        WM_TIMER => update::timer(h, w, idle(h) && IsWindowVisible(h) == 0),
        update::FINISHED => update::finish(h, idle(h)),
        WM_INITDIALOG => {
            EnableWindow(GetDlgItem(h, 205), 0);
            SendMessageW(
                h,
                WM_SETICON,
                ICON_SMALL as usize,
                LoadIconW(GetModuleHandleW(null()), 1usize as _) as isize,
            );
        }
        WM_DESTROY => {
            notify(h, NIM_DELETE);
            PostQuitMessage(0);
        }
        CREATED => {
            let result = COMPLETED.lock().unwrap().take();
            if let Some(result) = result {
                CREATING.store(false, Ordering::Relaxed);
                for id in [203, 204] {
                    EnableWindow(GetDlgItem(h, id), 1);
                }
                if let Err(e) = result {
                    warn(h, e);
                }
                if IsWindowVisible(h) != 0 {
                    refresh(h);
                }
            }
        }
        READY => {
            let result = RESULT.lock().unwrap().take();
            if let Some(rows) = result {
                SCANNING.store(false, Ordering::Relaxed);
                render(h, rows);
                if AGAIN.swap(false, Ordering::Relaxed) && IsWindowVisible(h) != 0 {
                    refresh(h);
                }
            }
        }
        m if m != 0 && m == TASKBAR.load(Ordering::Relaxed) => {
            if !notify(h, NIM_ADD) && !notify(h, NIM_MODIFY) {
                MessageBoxW(h,wide("トレイアイコンを復元できません。ディスクを維持したまま終了します。RamDrive を起動し直してください。").as_ptr(),wide("RamDrive").as_ptr(),MB_ICONWARNING);
                DestroyWindow(h);
            }
        }
        TRAY | OPEN | WM_COMMAND | WM_CLOSE if IsWindowEnabled(h) == 0 => {
            SetForegroundWindow(GetLastActivePopup(h));
        }
        TRAY if w == 1 => match l as u32 {
            WM_LBUTTONDBLCLK => open(h),
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                let id = popup(h);
                command(h, id);
            }
            _ => return 0,
        },
        OPEN => open(h),
        WM_CLOSE => command(h, 2),
        WM_COMMAND if w & 0xffff == 201 && w >> 16 == LBN_DBLCLK as usize => command(h, 205),
        WM_COMMAND => command(h, w & 0xffff),
        _ => return 0,
    }
    1
}

pub unsafe fn run(args: Vec<String>) -> bool {
    let logon = !args.is_empty();
    let existing = FindWindowW(wide("#32770").as_ptr(), wide("RamDrive 一覧").as_ptr());
    if !existing.is_null() {
        if logon {
            if crate::startup::automatic(&args).is_err() {
                std::process::exit(2);
            }
            return true;
        }
        return PostMessageW(existing, OPEN, 0, 0) != 0;
    }
    let h = CreateDialogParamW(
        GetModuleHandleW(null()),
        200usize as _,
        null_mut(),
        Some(window),
        0,
    );
    if h.is_null() {
        return false;
    }
    let taskbar = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
    if taskbar != 0 {
        TASKBAR.store(taskbar, Ordering::Relaxed);
        ChangeWindowMessageFilterEx(h, taskbar, MSGFLT_ALLOW, null_mut());
    }
    if logon {
        CREATING.store(true, Ordering::Relaxed);
        for id in [203, 204] {
            EnableWindow(GetDlgItem(h, id), 0);
        }
        let hwnd = h as usize;
        if thread::Builder::new()
            .spawn(move || {
                let result = crate::startup::automatic(&args);
                *COMPLETED.lock().unwrap() = Some(result);
                PostMessageW(hwnd as HWND, CREATED, 0, 0);
            })
            .is_err()
        {
            DestroyWindow(h);
            return false;
        }
    }
    let attempts = if logon { 120 } else { 1 };
    if !(0..attempts).any(|i| {
        if i > 0 {
            thread::sleep(std::time::Duration::from_secs(1));
        }
        notify(h, NIM_ADD)
    }) {
        if !CREATING.load(Ordering::Relaxed) {
            DestroyWindow(h);
            return false;
        }
        open(h);
    }
    update::schedule(h, true);
    let mut msg = MSG::default();
    loop {
        let code = GetMessageW(&mut msg, null_mut(), 0, 0);
        if code <= 0 {
            return code == 0;
        }
        if IsDialogMessageW(h, &msg) == 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
unsafe fn warn(h: HWND, reason: String) {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: h,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_WARNING,
        ..Default::default()
    };
    let title = wide("RamDrive ・ 自動作成時のエラー");
    data.szInfoTitle[..title.len()].copy_from_slice(&title);
    for (dst, ch) in data.szInfo.iter_mut().take(255).zip(reason.encode_utf16()) {
        *dst = ch;
    }
    Shell_NotifyIconW(NIM_MODIFY, &data);
}

#[test]
#[ignore = "Requires an interactive Windows desktop with Explorer"]
fn tray_lifecycle() {
    unsafe {
        let h = CreateDialogParamW(
            GetModuleHandleW(null()),
            200usize as _,
            null_mut(),
            Some(window),
            0,
        );
        assert!(!h.is_null());
        assert_eq!(IsWindowVisible(h), 0);
        assert!(notify(h, NIM_ADD));
        SendMessageW(h, TRAY, 1, WM_LBUTTONDBLCLK as isize);
        assert_ne!(IsWindowVisible(h), 0);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while SCANNING.load(Ordering::Relaxed) {
            assert!(std::time::Instant::now() < deadline);
            let mut msg = MSG::default();
            if PeekMessageW(&mut msg, h, 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            } else {
                thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        assert_ne!(IsWindowEnabled(GetDlgItem(h, 204)), 0);
        SendMessageW(h, WM_CLOSE, 0, 0);
        assert_eq!(IsWindowVisible(h), 0);
        assert!(notify(h, NIM_MODIFY));
        command(h, 303);
        assert_eq!(IsWindow(h), 0);
        assert!(!notify(h, NIM_MODIFY));
    }
}

#[test]
fn list_and_menu_resources() {
    unsafe {
        let module = GetModuleHandleW(null());
        let h = CreateDialogParamW(module, 200usize as _, null_mut(), None, 0);
        assert!(!h.is_null());
        assert!(!LoadIconW(module, 1usize as _).is_null());
        let menu = LoadMenuW(module, 300usize as _);
        let root = GetSubMenu(menu, 0);
        assert_eq!(GetMenuItemID(root, 0), 301);
        assert_eq!(GetMenuItemID(root, 2), 304);
        assert_eq!(GetMenuItemID(root, 3), 305);
        assert_eq!(GetMenuItemID(root, 4), 306);
        assert_eq!(GetMenuItemID(root, 5), 307);
        assert_eq!(GetMenuItemID(root, 10), 303);
        assert_eq!(GetMenuItemID(GetSubMenu(root, 8), 0), 204);
        DestroyMenu(menu);
        render(h, Ok(aim::Inventory::default()));
        assert_eq!(selected(h), None);
        render(
            h,
            Ok(aim::Inventory {
                disks: vec![(b'R', "R:".into()), (b'Z', "Z:".into())],
                unverified: vec![],
            }),
        );
        assert_eq!(selected(h), Some(82));
        SendDlgItemMessageW(h, 201, LB_SETCURSEL, 1, 0);
        assert_eq!(selected(h), Some(90));
        render(h, Err("失敗".into()));
        assert_eq!(selected(h), None);
        DestroyWindow(h);
    }
}
