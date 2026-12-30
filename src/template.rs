use crate::{
    aim::{wide, Result},
    show,
};
use std::{
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::*,
    Storage::FileSystem::*,
    System::{Com::*, Registry::*, Threading::*},
    UI::{Input::KeyboardAndMouse::EnableWindow, Shell::*, WindowsAndMessaging::*},
};

const KEY: &str = r"Software\RamDrive";
const NAME: &str = "TemplateV1";
const INVALID: &str = "初期フォルダ設定を読み込めません。設定を保存し直してください。";
const SOURCE: &str = "ローカルの読み取り可能なコピー元フォルダを指定してください。";
const LINK: &str = "リンクや再解析ポイントを含むフォルダはコピーできません。";
const LIMIT: usize = 1024;

#[derive(Default, Debug, PartialEq)]
struct Config {
    enabled: bool,
    files: bool,
    manual: bool,
    source: String,
}
impl Config {
    fn encode(&self) -> Vec<u8> {
        let mut buf = vec![self.enabled as u8, self.files as u8, self.manual as u8];
        buf.extend(self.source.as_bytes());
        buf
    }
    fn decode(b: &[u8]) -> Result<Self> {
        if b.len() < 3 || b[..3].iter().any(|&x| x > 1) || b[3..].contains(&0) {
            return Err(INVALID.into());
        }
        let source = std::str::from_utf8(&b[3..])
            .map_err(|_| INVALID)?
            .to_owned();
        if source.encode_utf16().count() >= LIMIT {
            return Err(INVALID.into());
        }
        Ok(Self {
            enabled: b[0] != 0,
            files: b[1] != 0,
            manual: b[2] != 0,
            source,
        })
    }
    fn load() -> Result<Self> {
        let mut buf = [0u8; LIMIT * 4 + 3];
        let mut n = buf.len() as u32;
        match unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide(KEY).as_ptr(),
                wide(NAME).as_ptr(),
                RRF_RT_REG_BINARY,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut n,
            )
        } {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(Self::default()),
            ERROR_SUCCESS => Self::decode(&buf[..n as usize]),
            _ => Err(INVALID.into()),
        }
    }
    fn save(&self) -> Result<()> {
        if self.enabled {
            as_user(|| validate(Path::new(&self.source)))?;
        }
        let b = self.encode();
        if unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide(KEY).as_ptr(),
                wide(NAME).as_ptr(),
                REG_BINARY,
                b.as_ptr().cast(),
                b.len() as u32,
            )
        } != ERROR_SUCCESS
        {
            return Err("設定を保存できません。".into());
        }
        Ok(())
    }
}

unsafe fn same_user(first: HANDLE, second: HANDLE) -> bool {
    let mut users = [[0usize; 64]; 2];
    for (token, buf) in [first, second].into_iter().zip(users.iter_mut()) {
        let mut n = 0;
        if GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            std::mem::size_of_val(buf) as u32,
            &mut n,
        ) == 0
        {
            return false;
        }
    }
    let sid = |i: usize| (*(users[i].as_ptr().cast::<TOKEN_USER>())).User.Sid;
    EqualSid(sid(0), sid(1)) != 0
}
// 同じユーザーの非昇格シェルの権限でのみテンプレートを読み書きする。
fn as_user<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    const DENIED: &str = "通常のユーザー権限を取得できません。";
    unsafe {
        let mut pid = 0;
        if GetWindowThreadProcessId(GetShellWindow(), &mut pid) == 0 {
            return Err(DENIED.into());
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(DENIED.into());
        }
        let mut shell = null_mut();
        let opened = OpenProcessToken(process, TOKEN_DUPLICATE | TOKEN_QUERY, &mut shell);
        CloseHandle(process);
        if opened == 0 {
            return Err(DENIED.into());
        }
        let mut token = null_mut();
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0;
        let ok = OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) != 0
            && same_user(token, shell)
            && GetTokenInformation(
                shell,
                TokenElevation,
                (&mut elevation as *mut TOKEN_ELEVATION).cast(),
                std::mem::size_of_val(&elevation) as u32,
                &mut size,
            ) != 0
            && elevation.TokenIsElevated == 0
            && ImpersonateLoggedOnUser(shell) != 0;
        if !token.is_null() {
            CloseHandle(token);
        }
        CloseHandle(shell);
        if !ok {
            return Err(DENIED.into());
        }
        let result = work();
        if RevertToSelf() == 0 {
            std::process::abort();
        }
        result
    }
}

fn checked(path: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(path).map_err(|_| SOURCE)?;
    if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(LINK.into());
    }
    Ok(m)
}
fn validate(source: &Path) -> Result<()> {
    let mut parts = source.components();
    let Some(Component::Prefix(p)) = parts.next() else {
        return Err(SOURCE.into());
    };
    let Prefix::Disk(letter) = p.kind() else {
        return Err(SOURCE.into());
    };
    let mut path = PathBuf::from(format!("{}:\\", letter as char));
    if parts.next() != Some(Component::RootDir)
        || parts.clone().next().is_none()
        || unsafe { GetDriveTypeW(wide(path.to_str().unwrap()).as_ptr()) } != 3
    {
        return Err(SOURCE.into());
    }
    for c in parts {
        let Component::Normal(name) = c else {
            return Err(SOURCE.into());
        };
        if name.to_string_lossy().contains(':') {
            return Err(SOURCE.into());
        }
        path.push(name);
        if !checked(&path)?.is_dir() {
            return Err(SOURCE.into());
        }
    }
    fs::read_dir(source).map_err(|_| SOURCE)?;
    Ok(())
}
fn failure(e: io::Error) -> String {
    match e.raw_os_error() {
        Some(112 | 39) => "空き容量が不足しています。".into(),
        Some(80 | 183) => "同名の項目があるため上書きしませんでした。".into(),
        _ => format!(
            "読み書きに失敗しました（{}）。",
            e.raw_os_error().unwrap_or_default()
        ),
    }
}
fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}
fn copy_tree(source: &Path, root: &Path, files: bool) -> Result<()> {
    validate(source)?;
    let src = fs::canonicalize(source).map_err(failure)?;
    let dst = fs::canonicalize(root).map_err(failure)?;
    if src.starts_with(&dst) || dst.starts_with(&src) {
        return Err("コピー元とコピー先が重複しています。".into());
    }
    let mut pending = vec![(src, root.to_owned())];
    while let Some((from, to)) = pending.pop() {
        checked(&from)?;
        checked(&to)?;
        for item in fs::read_dir(&from).map_err(failure)? {
            let entry = item.map_err(failure)?;
            let src = entry.path();
            let dest = to.join(entry.file_name());
            let meta = checked(&src)?;
            if meta.is_dir() {
                fs::create_dir(&dest).map_err(failure)?;
                pending.push((src, dest));
            } else if files
                && meta.is_file()
                && unsafe { CopyFileW(wide_path(&src).as_ptr(), wide_path(&dest).as_ptr(), 1) } == 0
            {
                return Err(failure(io::Error::last_os_error()));
            }
        }
    }
    Ok(())
}

pub fn apply(root: &Path, manual: bool) -> Result<bool> {
    let c = Config::load()?;
    if !c.enabled || (manual && !c.manual) {
        return Ok(false);
    }
    as_user(|| copy_tree(Path::new(&c.source), root, c.files))
        .map(|_| true)
        .map_err(|e| format!("初期コピー未完了。{e}"))
}

unsafe fn browse(h: HWND) {
    if CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) < 0 {
        return show(h, "フォルダ選択画面を開けません。");
    }
    let title = wide("初期フォルダのコピー元を選択");
    let mut display = [0u16; 260];
    let info = BROWSEINFOW {
        hwndOwner: h,
        pszDisplayName: display.as_mut_ptr(),
        lpszTitle: title.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | BIF_NONEWFOLDERBUTTON,
        ..Default::default()
    };
    let id = SHBrowseForFolderW(&info);
    if !id.is_null() {
        let mut path = [0u16; LIMIT];
        if SHGetPathFromIDListEx(id, path.as_mut_ptr(), LIMIT as u32, 0) != 0 {
            SetDlgItemTextW(h, 502, path.as_ptr());
        } else {
            show(h, SOURCE)
        }
        CoTaskMemFree(id.cast());
    }
    CoUninitialize();
}
unsafe fn tick(h: HWND, id: i32) -> bool {
    SendDlgItemMessageW(h, id, BM_GETCHECK, 0, 0) == 1
}
unsafe fn enable(h: HWND) {
    for id in 502..=506 {
        EnableWindow(GetDlgItem(h, id), tick(h, 501) as i32);
    }
}
pub unsafe extern "system" fn dialog(h: HWND, msg: u32, w: WPARAM, _: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => {
            let c = Config::load().unwrap_or_else(|e| {
                show(h, &e);
                Config::default()
            });
            SendDlgItemMessageW(h, 502, 0x00c5, LIMIT - 1, 0);
            SetDlgItemTextW(h, 502, wide(&c.source).as_ptr());
            for (id, on) in [
                (501, c.enabled),
                (504, !c.files),
                (505, c.files),
                (506, c.manual),
            ] {
                SendDlgItemMessageW(h, id, BM_SETCHECK, on as usize, 0);
            }
            enable(h);
        }
        WM_CLOSE => {
            EndDialog(h, 0);
        }
        WM_COMMAND => match w & 65535 {
            2 => {
                EndDialog(h, 0);
            }
            501 => enable(h),
            503 => browse(h),
            507 => {
                let mut buf = [0; LIMIT];
                let n = GetDlgItemTextW(h, 502, buf.as_mut_ptr(), LIMIT as i32);
                let c = Config {
                    source: String::from_utf16_lossy(&buf[..n as usize]),
                    enabled: tick(h, 501),
                    files: tick(h, 505),
                    manual: tick(h, 506),
                };
                match c.save() {
                    Ok(()) => {
                        EndDialog(h, 1);
                    }
                    Err(e) => show(h, &e),
                }
            }
            _ => return 0,
        },
        _ => return 0,
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config_roundtrip() {
        let c = Config {
            enabled: true,
            manual: false,
            files: true,
            source: r"C:\初期 フォルダ".into(),
        };
        assert_eq!(Config::decode(&c.encode()).unwrap(), c);
        for v in [&[0, 1][..], &[1, 2, 1], &[1, 1, 1, 0], &[1, 0, 0, 255]] {
            assert!(Config::decode(v).is_err());
        }
        for v in [
            r"\\host\share",
            r"C:\",
            r"..\relative",
            r"C:\..\windows",
            r"\\?\C:\test",
        ] {
            assert!(validate(Path::new(v)).is_err());
        }
        assert!(failure(io::Error::from_raw_os_error(112)).contains("容量"));
    }
    #[test]
    fn folders_files_and_conflicts() {
        let base = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!(
                "template-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir(&base).unwrap();
        let src = base.join("元 データ");
        let dst = base.join("folders");
        let full = base.join("all");
        fs::create_dir_all(src.join("Temp/空")).unwrap();
        fs::write(src.join("sample"), b"sample").unwrap();
        fs::write(src.join("Temp/テスト.txt"), b"data").unwrap();
        fs::create_dir(&dst).unwrap();
        fs::create_dir(&full).unwrap();
        copy_tree(&src, &dst, false).unwrap();
        assert!(dst.join("Temp/空").is_dir());
        assert!(!dst.join("Temp/テスト.txt").exists());
        assert!(!dst.join("sample").exists());
        copy_tree(&src, &full, true).unwrap();
        assert_eq!(fs::read(full.join("Temp/テスト.txt")).unwrap(), b"data");
        assert_eq!(fs::read(full.join("sample")).unwrap(), b"sample");
        fs::write(full.join("sample"), b"keep").unwrap();
        assert!(copy_tree(&src, &full, true).is_err());
        assert_eq!(fs::read(full.join("sample")).unwrap(), b"keep");
        assert_eq!(fs::read(src.join("sample")).unwrap(), b"sample");
        assert!(copy_tree(&src, &src, true).is_err());
        assert!(copy_tree(&src, &src.join("Temp"), true).is_err());
        assert_eq!(
            base.parent().unwrap(),
            std::env::current_dir().unwrap().join("target")
        );
        fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn dialog_resources() {
        unsafe {
            let h = CreateDialogParamW(
                windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null()),
                500usize as _,
                null_mut(),
                Some(dialog),
                0,
            );
            assert!(!h.is_null());
            SendDlgItemMessageW(h, 501, BM_SETCHECK, 1, 0);
            enable(h);
            SendDlgItemMessageW(h, 505, BM_CLICK, 0, 0);
            assert!(tick(h, 505) && !tick(h, 504));
            SendDlgItemMessageW(h, 504, BM_CLICK, 0, 0);
            assert!(!tick(h, 505) && tick(h, 504));
            SendDlgItemMessageW(h, 501, BM_CLICK, 0, 0);
            assert_eq!(
                windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(GetDlgItem(
                    h, 502
                )),
                0
            );
            DestroyWindow(h);
        }
    }
}
