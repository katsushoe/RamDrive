//! MSI-only entry point. No installation command is exposed by the tray.
#![cfg(any(feature = "installer", test))]

use std::io;
use windows_sys::Win32::Foundation::ERROR_SERVICE_DOES_NOT_EXIST;

#[derive(Debug, PartialEq)]
enum Outcome {
    Existing,
    Installed,
    Reboot,
}

fn ensure_driver(
    mut probe: impl FnMut() -> io::Result<()>,
    install: impl FnOnce() -> io::Result<i32>,
) -> io::Result<Outcome> {
    match probe() {
        Ok(()) => return Ok(Outcome::Existing),
        Err(e) if e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) => {}
        Err(e) => return Err(e),
    }
    match install()? {
        0 => {
            probe()?;
            Ok(Outcome::Installed)
        }
        1 | 3010 => Ok(Outcome::Reboot),
        code => Err(io::Error::other(format!("aim_ll --install exit {code}"))),
    }
}

#[cfg(feature = "installer")]
mod msi {
    use super::*;
    use std::{
        ffi::OsString,
        fs,
        os::windows::{
            ffi::{OsStrExt, OsStringExt},
            process::CommandExt,
        },
        path::PathBuf,
        process::{Command, Stdio},
        ptr::{null, null_mut},
    };
    use windows_sys::{
        core::{w, GUID},
        Win32::{
            Foundation::{LocalFree, ERROR_INSTALL_FAILURE, ERROR_SUCCESS},
            Security::{
                Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SECURITY_ATTRIBUTES,
            },
            Storage::FileSystem::CreateDirectoryW,
            System::{
                ApplicationInstallationAndServicing::*, Com::CoCreateGuid, Services::*,
                SystemInformation::GetSystemWindowsDirectoryW, Threading::CREATE_NO_WINDOW,
            },
        },
    };

    fn probe() -> io::Result<()> {
        unsafe {
            let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
            if scm.is_null() {
                return Err(io::Error::last_os_error());
            }
            let service = OpenServiceW(scm, w!("phdskmnt"), SERVICE_QUERY_STATUS);
            let result = if service.is_null() {
                Err(io::Error::last_os_error())
            } else {
                CloseServiceHandle(service);
                Ok(())
            };
            CloseServiceHandle(scm);
            result
        }
    }

    struct Staging(PathBuf);
    impl Staging {
        fn create() -> io::Result<Self> {
            let mut root = [0u16; 512];
            let len = unsafe { GetSystemWindowsDirectoryW(root.as_mut_ptr(), 512) } as usize;
            if len == 0 || len >= root.len() {
                return Err(io::Error::other("Windows directory"));
            }
            let mut id = GUID::default();
            if unsafe { CoCreateGuid(&mut id) } < 0 {
                return Err(io::Error::other("GUID"));
            }
            let dir = PathBuf::from(OsString::from_wide(&root[..len]))
                .join("Temp")
                .join(format!(
                    "RamDrive-{:08x}{:04x}{:04x}{:016x}",
                    id.data1,
                    id.data2,
                    id.data3,
                    u64::from_be_bytes(id.data4)
                ));
            let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
            let mut sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: null_mut(),
                bInheritHandle: 0,
            };
            unsafe {
                if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    w!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"),
                    1,
                    &mut sa.lpSecurityDescriptor,
                    null_mut(),
                ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                let created = CreateDirectoryW(path.as_ptr(), &sa);
                let error = io::Error::last_os_error();
                LocalFree(sa.lpSecurityDescriptor);
                if created == 0 {
                    return Err(error);
                }
            }
            Ok(Self(dir))
        }
    }
    impl Drop for Staging {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    macro_rules! payload {
        ($($file:literal),+) => {
            &[$(($file, include_bytes!(concat!("../target/", $file)) as &[u8])),+]
        };
    }
    const FILES: &[(&str, &[u8])] = payload!(
        "x64/aim_ll.exe",
        "x64/aimapi.dll",
        "CtlUnit/ctlunit.inf",
        "CtlUnit/ctlunit.cat",
        "Win10/phdskmnt.inf",
        "Win10/phdskmnt.cat",
        "Win10/x64/phdskmnt.sys",
        "Win10/x64/aimwrfltr.sys",
        "Win10/x64/awealloc.sys",
        "Win10/x64/deviodrv.sys",
        "Win10/x64/deviosvc.exe",
        "Win10/x64/VhdAccess.sys"
    );
    fn install() -> io::Result<i32> {
        let staging = Staging::create()?;
        let dir = &staging.0;
        for (name, bytes) in FILES {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, bytes)?;
        }
        Command::new(dir.join("x64/aim_ll.exe"))
            .current_dir(dir)
            .arg("--install")
            .arg(dir)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?
            .code()
            .ok_or_else(|| io::Error::other("aim_ll terminated"))
    }

    fn log(session: MSIHANDLE, kind: INSTALLMESSAGE, text: &str) {
        let line: Vec<u16> = format!("RamDrive AIM: {text}")
            .encode_utf16()
            .chain([0])
            .collect();
        unsafe {
            let record = MsiCreateRecord(0);
            if record != 0 {
                MsiRecordSetStringW(record, 0, line.as_ptr());
                MsiProcessMessage(session, kind, record);
                MsiCloseHandle(record);
            }
        }
    }

    #[no_mangle]
    pub extern "system" fn RemoveStartupTasks(session: MSIHANDLE) -> u32 {
        let mut dir = [0u16; 512];
        let n = unsafe {
            windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
                dir.as_mut_ptr(),
                512,
            )
        } as usize;
        if n == 0 || n >= dir.len() {
            return ERROR_INSTALL_FAILURE;
        }
        let system = PathBuf::from(OsString::from_wide(&dir[..n]));
        let status = Command::new(system.join(r"WindowsPowerShell\v1.0\powershell.exe"))
            .current_dir(system)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("remove-tasks.ps1"),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .status();
        if status.is_ok_and(|s| s.success()) {
            return ERROR_SUCCESS;
        }
        log(
            session,
            INSTALLMESSAGE_ERROR,
            "Could not remove startup tasks.",
        );
        ERROR_INSTALL_FAILURE
    }

    #[no_mangle]
    pub extern "system" fn EnsureAim(session: MSIHANDLE) -> u32 {
        match ensure_driver(probe, install) {
            Ok(result) => {
                log(session, INSTALLMESSAGE_INFO, &format!("{result:?}"));
                if result == Outcome::Reboot {
                    return unsafe { MsiSetMode(session, MSIRUNMODE_REBOOTATEND, 1) };
                }
                ERROR_SUCCESS
            }
            Err(e) => {
                log(
                    session,
                    INSTALLMESSAGE_ERROR,
                    &format!("Driver setup failed: {e}"),
                );
                ERROR_INSTALL_FAILURE
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn missing() -> io::Result<()> {
        Err(io::Error::from_raw_os_error(
            ERROR_SERVICE_DOES_NOT_EXIST as i32,
        ))
    }
    #[test]
    fn preserve_existing_and_unknown() {
        assert_eq!(
            ensure_driver(|| Ok(()), || panic!()).unwrap(),
            Outcome::Existing
        );
        assert!(
            ensure_driver(|| Err(io::ErrorKind::PermissionDenied.into()), || panic!()).is_err()
        );
    }
    #[test]
    fn install_only_when_missing_then_verify() {
        let mut states = [missing(), Ok(())].into_iter();
        assert_eq!(
            ensure_driver(|| states.next().unwrap(), || Ok(0)).unwrap(),
            Outcome::Installed
        );
        assert!(ensure_driver(missing, || Ok(0)).is_err());
        assert!(ensure_driver(missing, || Ok(4)).is_err());
        assert_eq!(ensure_driver(missing, || Ok(1)).unwrap(), Outcome::Reboot);
    }
}
