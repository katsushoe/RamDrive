use crate::aim::{self, wide, Memory};
use windows_sys::Win32::{Foundation::*, System::Registry::*};

const KEY: &str = r"Software\RamDrive";
const NAME: &str = "LastCreatedV1";

#[derive(Debug, PartialEq)]
pub struct Profile {
    pub drive: String,
    pub size: String,
    pub fs: String,
    pub kind: Memory,
    pub large: bool,
}

impl Profile {
    pub fn encode(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}",
            self.drive,
            self.size,
            self.fs,
            u8::from(self.kind == Memory::Physical),
            u8::from(self.large)
        )
    }
    pub fn decode(value: &str) -> Option<Self> {
        let fields: Vec<_> = value.split('|').collect();
        let [drive, size, fs, mode, layout] = fields.as_slice() else {
            return None;
        };
        aim::letter(drive).ok()?;
        let n = size.parse::<u64>().ok()?;
        if size.len() > 10 || !size.bytes().all(|b| b.is_ascii_digit()) || n < 64 {
            return None;
        }
        let kind = match *mode {
            "0" => Memory::Virtual,
            "1" => Memory::Physical,
            _ => return None,
        };
        let large = match *layout {
            "0" => false,
            "1" => true,
            _ => return None,
        };
        aim::layout_options(fs, kind, large, n).ok()?;
        Some(Self {
            drive: (*drive).into(),
            size: (*size).into(),
            fs: (*fs).into(),
            kind,
            large,
        })
    }
    pub fn load() -> Result<Option<Self>, ()> {
        let mut buf = [0u8; 48];
        let mut len = buf.len() as u32;
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide(KEY).as_ptr(),
                wide(NAME).as_ptr(),
                RRF_RT_REG_BINARY,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        match code {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
            ERROR_SUCCESS => {
                Self::decode(std::str::from_utf8(&buf[..len as usize]).map_err(|_| ())?)
                    .map(Some)
                    .ok_or(())
            }
            _ => Err(()),
        }
    }
    pub fn save(&self) -> bool {
        let value = self.encode();
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide(KEY).as_ptr(),
                wide(NAME).as_ptr(),
                REG_BINARY,
                value.as_ptr().cast(),
                value.len() as u32,
            ) == ERROR_SUCCESS
        }
    }
}

#[test]
fn profile_roundtrip() {
    for value in ["R:|1024|NTFS|1|1", "D:|64|exFAT|0|0", "Z:|128|NTFS|1|0"] {
        assert_eq!(Profile::decode(value).unwrap().encode(), value);
    }
}
#[test]
fn reject_bad_profile() {
    for value in [
        "",
        "C:|128|NTFS|0|0",
        "R:|63|NTFS|0|0",
        "R:|128|NTFS|1|1",
        "R:|1024|exFAT|1|1",
        "R:|1024|NTFS|0|1",
        "R:|1024|NTFS|2|0",
        "R:|1024|NTFS|0|0|",
        "R:|1024|NTFS /x|0|0",
    ] {
        assert!(Profile::decode(value).is_none());
    }
}
