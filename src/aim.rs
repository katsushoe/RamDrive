use std::{
    env,
    io::Read,
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Storage::FileSystem::*,
    System::{
        SystemInformation::*,
        Threading::{CREATE_NO_WINDOW, NORMAL_PRIORITY_CLASS},
    },
};

pub type Result<T> = std::result::Result<T, String>;
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn timeout(args: &[&str]) -> Duration {
    Duration::from_secs(if args.first() == Some(&"-a") {
        900
    } else {
        180
    })
}
fn tool(dir: &Path, args: &[&str], limit: Duration) -> Result<String> {
    let exe = dir.join("aim_ll.exe");
    if !exe.is_file() || !dir.join("aimapi.dll").is_file() {
        return Err("AIM のツールがありません。RamDrive を修復してください。".into());
    }
    let mut child = Command::new(exe)
        .current_dir(dir)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("AIM を起動できません。{e}"))?;
    let creating = args.first() == Some(&"-a");
    if creating {
        crate::startup::stage(&format!("AIM create pid={}", child.id()));
    }
    let mut pipe = child.stdout.take().unwrap();
    let reader = thread::spawn(move || {
        let mut out = Vec::new();
        pipe.read_to_end(&mut out).map(|_| out)
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() < limit => thread::sleep(Duration::from_millis(50)),
            _ if creating => {
                // 作成中に終了させると、未フォーマットのデバイスが残る。
                return Err("AIM の作成完了を確認できません。処理が続いている可能性があります。再作成せずディスクの管理を確認してください。".into());
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(
                    "AIM の応答を確認できません。再操作前にディスクの管理を確認してください。"
                        .into(),
                );
            }
        }
    };
    if creating {
        crate::startup::stage(&format!("AIM exit={status}"));
    }
    if status.code() == Some(1) && matches!(args, ["--install", _]) {
        return Err("導入を完了するには Windows を再起動してください。".into());
    }
    if !status.success() && !(args == ["-l"] && status.code() == Some(1)) {
        return Err(match status.code() {
            Some(4) => {
                "AIM に接続できません。未導入の場合は「AIM を導入…」を選んでください。".into()
            }
            _ => format!(
                "AIM エラー（{}）。ドライバーとディスクの使用状況を確認してください。",
                status
            ),
        });
    }
    let bytes = reader
        .join()
        .map_err(|_| "AIM 応答の取得に失敗しました。")?
        .map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
fn run(args: &[&str]) -> Result<String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    tool(
        exe.parent().ok_or("配置先が不明です。")?,
        args,
        timeout(args),
    )
}
pub fn install() -> Result<String> {
    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("配置先が不明です。")?;
    if !dir.join("Win10/phdskmnt.inf").is_file() {
        return Err("ドライバーがありません。RamDrive を修復してください。".into());
    }
    tool(
        dir,
        &["--install", dir.to_str().ok_or("配置先を読み取れません。")?],
        Duration::from_secs(300),
    )?;
    run(&["-l"])?;
    Ok("AIM ドライバーを導入しました。".into())
}
pub fn letter(d: &str) -> Result<u32> {
    match d.as_bytes() {
        [c @ b'D'..=b'Z', b':'] => Ok(1u32 << (c - b'A')),
        _ => Err("D: ～ Z: を選択してください。".into()),
    }
}
fn size(input: &str, free: u64) -> Result<u64> {
    let n = input.parse::<u64>().unwrap_or(0);
    if n < 64 || n > free.saturating_sub(512) {
        return Err(format!(
            "64 MiB 以上を指定し、空きメモリを 512 MiB 以上残してください（現在 {free} MiB）。"
        ));
    }
    Ok(n)
}
pub fn free_memory() -> Result<u64> {
    let mut m = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return Err("空きメモリを取得できません。".into());
    }
    Ok(m.ullAvailPhys.min(m.ullAvailPageFile) >> 20)
}
fn volume(d: &str) -> Result<(Vec<u16>, String)> {
    let root = wide(&format!("{d}\\"));
    let mut id = vec![0; 64];
    let mut label = [0; 64];
    let mut fs = [0; 32];
    unsafe {
        if GetVolumeNameForVolumeMountPointW(root.as_ptr(), id.as_mut_ptr(), 64) == 0
            || GetVolumeInformationW(
                id.as_ptr(),
                label.as_mut_ptr(),
                64,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs.as_mut_ptr(),
                32,
            ) == 0
            || !label.starts_with(&wide("RamDrive"))
        {
            return Err("RamDrive ボリュームを確認できません。".into());
        }
    }
    Ok((
        id,
        String::from_utf16_lossy(&fs)
            .trim_end_matches('\0')
            .to_string(),
    ))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Memory {
    Virtual,
    Physical,
}
impl Memory {
    fn args(self) -> &'static [&'static str] {
        match self {
            Self::Virtual => &["-t", "vm"],
            Self::Physical => &["-t", "file", "-o", "awe"],
        }
    }
}
fn memory_type(s: &str) -> Option<Memory> {
    if !s.lines().any(|l| l == "No image file.") || s.lines().any(|l| l.starts_with("Image file:"))
    {
        return None;
    }
    let mut sizes = s.lines().filter(|line| line.starts_with("Size: "));
    let line = sizes.next()?;
    if sizes.next().is_some() || !line.contains(" bytes (") {
        return None;
    }
    match (
        line.contains(", Virtual Memory,"),
        line.contains(", Physical Memory,"),
    ) {
        (true, false) => Some(Memory::Virtual),
        (false, true) => Some(Memory::Physical),
        _ => None,
    }
}
fn verify(d: &str) -> Result<(Vec<u16>, String, Memory)> {
    let v = volume(d)?;
    let kind =
        memory_type(&run(&["-l", "-m", d])?).ok_or("AIM の RAM ディスクと確認できません。")?;
    if volume(d)? != v {
        return Err("対象のボリュームが変わりました。".into());
    }
    Ok((v.0, v.1, kind))
}
fn format_options(fs: &str) -> Result<String> {
    match fs {
        "NTFS" | "exFAT" => Ok(format!("/fs:{fs} /q /y /v:RamDrive")),
        _ => Err("形式を選択してください。".into()),
    }
}
pub fn layout_options(fs: &str, kind: Memory, large: bool, n: u64) -> Result<String> {
    let mut options = format_options(fs)?;
    if large {
        if fs != "NTFS" || kind != Memory::Physical || n < 1024 {
            return Err("大容量ファイル向けには NTFS、AWE、1024 MiB 以上が必要です。".into());
        }
        options.push_str(" /a:64k");
    }
    Ok(options)
}
fn large_layout(d: &str) -> bool {
    let mut sectors = 0;
    let mut bytes = 0;
    let mut free = 0;
    let mut total = 0;
    let root = wide(&format!("{d}\\"));
    let ok = unsafe {
        GetDiskFreeSpaceW(
            root.as_ptr(),
            &mut sectors,
            &mut bytes,
            &mut free,
            &mut total,
        )
    };
    ok != 0 && bytes == 4096 && sectors == 16
}
pub struct Created {
    pub message: String,
    pub root: std::path::PathBuf,
}
pub fn validate_creation(d: &str, input: &str, fs: &str, kind: Memory, large: bool) -> Result<()> {
    letter(d)?;
    layout_options(fs, kind, large, size(input, free_memory()?)?)?;
    Ok(())
}

pub fn recreate(
    d: &str,
    expected: Vec<u16>,
    input: &str,
    fs: &str,
    kind: Memory,
    large: bool,
) -> Result<Created> {
    validate_creation(d, input, fs, kind, large)?;
    remove(d, expected)?;
    create(d, input, fs, kind, large).map_err(|e| format!("{d} は解除済みです。再作成失敗。{e}"))
}
pub fn create(d: &str, input: &str, fs: &str, kind: Memory, large: bool) -> Result<Created> {
    let bit = letter(d)?;
    let n = size(input, free_memory()?)?;
    let options = layout_options(fs, kind, large, n)?;
    let drives = unsafe { GetLogicalDrives() };
    if drives == 0 || drives & bit != 0 {
        return Err(format!(
            "{d} は利用できません。空きドライブを選択してください。"
        ));
    }
    let capacity = format!("{n}M");
    let mut args = vec!["-a"];
    args.extend_from_slice(kind.args());
    if large {
        args.extend(["-S", "4096"]);
    }
    args.extend(["-s", &capacity, "-m", d, "-p", &options]);
    run(&args)?;
    crate::startup::stage("verify");
    // AIM が終了しても Windows への通知が遅れることがある。照会だけを再試行する。
    let (id, actual, mode) = wait_for_volume(|| verify(d), Duration::from_secs(30))?;
    if !actual.eq_ignore_ascii_case(fs) || mode != kind || (large && !large_layout(d)) {
        return Err(
            "作成結果が不明です。再作成前にディスクの管理で容量と形式を確認してください。".into(),
        );
    }
    let layout = if large { "  /  4 KiB・64 KiB" } else { "" };
    Ok(Created {
        message: format!("{d} を作成しました。{n} MiB  /  {fs}{layout}"),
        root: String::from_utf16_lossy(&id).trim_end_matches('\0').into(),
    })
}
fn wait_for_volume<T>(mut check: impl FnMut() -> Result<T>, limit: Duration) -> Result<T> {
    let start = Instant::now();
    let mut delay = Duration::from_millis(250);
    loop {
        match check() {
            Ok(v) => return Ok(v),
            Err(e) if start.elapsed() >= limit => return Err(e),
            Err(_) => {
                thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_secs(3));
            }
        }
    }
}
pub fn remove(d: &str, expected: Vec<u16>) -> Result<String> {
    let bit = letter(d)?;
    let (id, _, _) = verify(d)?;
    if id != expected {
        return Err("対象が変わったため解除を中止しました。".into());
    }
    run(&["-d", "-m", d])?;
    let drives = unsafe { GetLogicalDrives() };
    if drives == 0 || drives & bit != 0 {
        return Err("解除を確認できません。使用中のファイルを閉じて確認してください。".into());
    }
    Ok(format!("{d} を解除しました。"))
}
pub struct Status {
    pub description: String,
    pub id: Option<Vec<u16>>,
    pub available: bool,
}

#[derive(Default)]
pub struct Inventory {
    pub disks: Vec<(u8, String)>,
    pub unverified: Vec<String>,
}

pub fn inventory() -> Result<Inventory> {
    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        return Err("ドライブ一覧を取得できません。".into());
    }
    let mut result = Inventory::default();
    for c in b'D'..=b'Z' {
        if mask & (1 << (c - b'A')) == 0 {
            continue;
        }
        let d = format!("{}:", c as char);
        if !candidate(&d) {
            continue;
        }
        match inspect(&d) {
            Ok(s) if s.id.is_some() => result
                .disks
                .push((c, s.description.replace("\r\n", "      "))),
            _ => result.unverified.push(d),
        }
    }
    Ok(result)
}

fn candidate(d: &str) -> bool {
    matches!(
        unsafe { GetDriveTypeW(wide(&format!("{d}\\")).as_ptr()) },
        3 | 6
    ) && volume(d).is_ok()
}

pub fn inspect(d: &str) -> Result<Status> {
    let bit = letter(d)?;
    let drives = unsafe { GetLogicalDrives() };
    if drives == 0 {
        return Err("ドライブ一覧を取得できません。".into());
    }
    if drives & bit == 0 {
        return Ok(Status {
            description: format!("{d} は未使用です。"),
            id: None,
            available: true,
        });
    }
    // Only inspect fixed disks and RAM disks. Avoid querying network shares.
    if !candidate(d) {
        return Err(format!("{d} は使用中です。RamDrive の管理対象外です。"));
    }
    let (id, fs, kind) = verify(d)?;
    let mode = match kind {
        Memory::Virtual => "仮想メモリ",
        Memory::Physical => "物理メモリ (AWE)",
    };
    let (mut free, mut total) = (0, 0);
    let space =
        if unsafe { GetDiskFreeSpaceExW(id.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) }
            != 0
        {
            format!("空き {} MiB / 全体 {} MiB", free >> 20, total >> 20)
        } else {
            "空き容量は不明です。".into()
        };
    Ok(Status {
        description: format!("{d}  {fs}  {mode}\r\n{space}"),
        id: Some(id),
        available: false,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_creation_and_delayed_mount() {
        assert!(timeout(&["-a"]) > Duration::from_secs(90));
        let mut attempts = 0;
        let value = wait_for_volume(
            || {
                attempts += 1;
                if attempts == 1 {
                    Err("pending".into())
                } else {
                    Ok(42)
                }
            },
            Duration::from_secs(5),
        );
        assert_eq!(value, Ok(42));
        assert_eq!(attempts, 2);
        assert!(wait_for_volume::<()>(|| Err("missing".into()), Duration::ZERO).is_err());
    }
    #[test]
    fn drive_boundaries() {
        assert_eq!(letter("D:"), Ok(8));
        assert_eq!(letter("Z:"), Ok(1 << 25));
    }
    #[test]
    fn reject_invalid_targets() {
        for d in ["C:", "", "*", "R:\\", "R: -D", "a:"] {
            assert!(letter(d).is_err())
        }
    }
    #[test]
    fn size_limits() {
        assert_eq!(size("64", 576), Ok(64));
        assert!(size("63", 576).is_err());
        assert!(size("65", 576).is_err());
        assert!(size("64", 1).is_err())
    }
    #[test]
    fn invalid_size() {
        for s in ["-1", "1G", "18446744073709551616", ""] {
            assert!(size(s, 4096).is_err())
        }
    }
    #[test]
    fn format_allowlist() {
        for fs in ["exFAT", "NTFS"] {
            assert_eq!(
                format_options(fs).unwrap(),
                format!("/fs:{fs} /q /y /v:RamDrive")
            )
        }
        assert!(format_options("NTFS /x").is_err())
    }
    #[test]
    fn large_layout_requirements() {
        use Memory::*;
        assert_eq!(
            layout_options("NTFS", Physical, true, 1024).unwrap(),
            "/fs:NTFS /q /y /v:RamDrive /a:64k"
        );
        assert!(layout_options("NTFS", Physical, true, 1023).is_err());
        assert!(layout_options("NTFS", Virtual, true, 1024).is_err());
        assert!(layout_options("exFAT", Physical, true, 1024).is_err());
        assert_eq!(
            layout_options("exFAT", Virtual, false, 64),
            format_options("exFAT")
        );
    }
    #[test]
    fn memory_modes() {
        assert_eq!(Memory::Physical.args(), ["-t", "file", "-o", "awe"]);
        assert_eq!(Memory::Virtual.args(), ["-t", "vm"]);
        assert_eq!(
            memory_type(
                "No image file.\r\nSize: 1073741824 bytes (1 GB), Physical Memory, HDD, Modified."
            ),
            Some(Memory::Physical)
        );
        assert_eq!(
            memory_type("No image file.\r\nSize: 67108864 bytes (64 MB), Virtual Memory, HDD."),
            Some(Memory::Virtual)
        );
        assert!(memory_type(
            "No image file.\nSize: 67108864 bytes (64 MB), Queued buffered I/O Image File."
        )
        .is_none());
        assert!(memory_type("Virtual Memory").is_none())
    }
    #[test]
    fn reject_backed_or_spanned_volumes() {
        let disk = "Size: 67108864 bytes (64 MB), Virtual Memory, HDD.";
        assert!(memory_type(&format!("Image file: test.img\n{disk}")).is_none());
        assert!(memory_type(&format!("No image file.\n{disk}\n{disk}")).is_none());
    }
    #[test]
    #[ignore = "Requires the signed x64 AIM tools on a machine without the driver"]
    fn driver_missing() {
        let e = tool(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/x64")
                .as_path(),
            &["-l"],
            Duration::from_secs(15),
        )
        .unwrap_err();
        assert!(e.contains("AIM を導入"), "{e}");
    }
    #[test]
    fn missing_tools() {
        assert!(
            tool(Path::new("missing-dependency"), &["-l"], Duration::ZERO)
                .unwrap_err()
                .contains("ツール")
        )
    }
    #[test]
    fn wrong_volume() {
        assert!(inspect("C:").is_err())
    }
}
