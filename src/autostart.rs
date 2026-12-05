use windows::core::w;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

const RUN_SUBKEY: windows::core::PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE_NAME: windows::core::PCWSTR = w!("YTMusicOverlay");

pub fn is_enabled() -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            None,
            KEY_QUERY_VALUE,
            &mut hkey,
        ) != ERROR_SUCCESS
        {
            return false;
        }
        let res = RegQueryValueExW(hkey, VALUE_NAME, None, None, None, None);
        let _ = RegCloseKey(hkey);
        res == ERROR_SUCCESS
    }
}

pub fn set_enabled(enable: bool) -> Result<(), String> {
    unsafe {
        let mut hkey = HKEY::default();
        let open_err = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        );
        if open_err != ERROR_SUCCESS {
            return Err(format!("RegCreateKeyExW failed: {:?}", open_err));
        }

        let result = if enable {
            match std::env::current_exe() {
                Ok(exe_path) => {
                    let cmd = format!("\"{}\"", exe_path.display());
                    let bytes: Vec<u8> = cmd
                        .encode_utf16()
                        .chain(std::iter::once(0))
                        .flat_map(u16::to_le_bytes)
                        .collect();
                    let err = RegSetValueExW(hkey, VALUE_NAME, None, REG_SZ, Some(&bytes));
                    if err == ERROR_SUCCESS {
                        Ok(())
                    } else {
                        Err(format!("RegSetValueExW failed: {:?}", err))
                    }
                }
                Err(e) => Err(format!("current_exe failed: {e}")),
            }
        } else {
            let err = RegDeleteValueW(hkey, VALUE_NAME);
            if err == ERROR_SUCCESS || err == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("RegDeleteValueW failed: {:?}", err))
            }
        };

        let _ = RegCloseKey(hkey);
        result
    }
}

/// Returns whether auto-start is currently enabled in HKCU Run.
/// If enabled, refreshes the stored executable path to match the current binary.
pub fn sync_if_enabled() -> bool {
    if is_enabled() {
        let _ = set_enabled(true);
        true
    } else {
        false
    }
}
