//! HKCU Run-key autostart.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
};

const RUN_KEY: PCWSTR = windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = windows::core::w!("OpenDock");

fn exe_command() -> String {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("\"{exe}\"")
}

#[allow(dead_code)]
pub fn get() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, Some(0), KEY_READ, &mut hkey) != ERROR_SUCCESS {
            return false;
        }
        let mut buf = [0u16; 512];
        let mut size = (buf.len() * 2) as u32;
        let r = RegGetValueW(
            hkey,
            PCWSTR::null(),
            VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        );
        let _ = RegCloseKey(hkey);
        r == ERROR_SUCCESS
    }
}

pub fn set(on: bool) {
    unsafe {
        if !on {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, Some(0), KEY_WRITE, &mut hkey) == ERROR_SUCCESS {
                let _ = RegDeleteValueW(hkey, VALUE_NAME);
                let _ = RegCloseKey(hkey);
            }
            return;
        }
        let mut hkey = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            Some(0),
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        ) != ERROR_SUCCESS
        {
            return;
        }
        let data: Vec<u8> = exe_command()
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let _ = RegSetValueExW(
            hkey,
            VALUE_NAME,
            Some(0),
            REG_SZ,
            Some(&data[..]),
        );
        let _ = RegCloseKey(hkey);
    }
}

