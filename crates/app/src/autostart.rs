//! "Start Brisk when I sign in to Windows" = one value in the per-user Run key.
//!
//! The value name must stay equal to the installer's product name ("Brisk"): the uninstaller
//! deletes `Run\<product name>` itself, and `--cleanup` does too, so nothing is left behind.

use std::path::Path;

// RUN_KEY / VALUE_NAME / command_for are only used by the Windows implementation

#[cfg_attr(not(windows), allow(dead_code))]
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg_attr(not(windows), allow(dead_code))]
pub const VALUE_NAME: &str = "Brisk";

/// What Windows runs at sign-in: start hidden in the tray.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn command_for(exe: &Path) -> String {
    format!("\"{}\" --minimized", exe.display())
}

#[cfg(windows)]
pub fn is_enabled() -> bool {
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(VALUE_NAME))
        .is_ok()
}

#[cfg(windows)]
pub fn set(enabled: bool) -> Result<(), String> {
    use winreg::{enums::*, RegKey};
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey_with_flags(RUN_KEY, KEY_SET_VALUE).map_err(|e| e.to_string())?;
    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        key.set_value(VALUE_NAME, &command_for(&exe)).map_err(|e| e.to_string())
    } else {
        match key.delete_value(VALUE_NAME) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

#[cfg(not(windows))]
pub fn is_enabled() -> bool {
    false
}

#[cfg(not(windows))]
pub fn set(_enabled: bool) -> Result<(), String> {
    Err("Starting with Windows is only available on Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_command_quotes_the_path_and_starts_hidden() {
        let p = Path::new(r"C:\Users\Ann Lee\AppData\Local\Programs\Brisk\brisk-app.exe");
        assert_eq!(command_for(p), r#""C:\Users\Ann Lee\AppData\Local\Programs\Brisk\brisk-app.exe" --minimized"#);
    }

    #[test]
    fn value_name_matches_the_installer_product_name() {
        // tauri.conf.json `productName`; the NSIS uninstaller removes Run\<productName>
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["productName"], VALUE_NAME);
    }
}
