//! Start at login: an HKCU Run value on Windows, a LaunchAgent on macOS.
//! Neither needs admin rights. The entry points at the running executable.

pub fn set(enabled: bool, config: Option<&std::path::Path>) -> Result<(), String> {
    let mut args = vec!["--background".to_owned()];
    if let Some(path) = config {
        args.extend(["--config".into(), path.display().to_string()]);
    }
    set_login_item(enabled, &args)
}

#[cfg(windows)]
fn set_login_item(enabled: bool, args: &[String]) -> Result<(), String> {
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW},
    };
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let name = wide("Porter");
    let status = if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("Cannot locate Porter: {e}"))?;
        let mut line = format!("\"{}\"", exe.display());
        for arg in args {
            line.push_str(&format!(" \"{arg}\""));
        }
        let data = wide(&line);
        // SAFETY: all buffers are NUL-terminated UTF-16 that outlive the call.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        }
    } else {
        // SAFETY: both strings are NUL-terminated UTF-16 that outlive the call.
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) } {
            ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
            status => status,
        }
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!(
            "Cannot update the login item: {}",
            std::io::Error::from_raw_os_error(status as i32)
        ))
    }
}

#[cfg(target_os = "macos")]
fn set_login_item(enabled: bool, args: &[String]) -> Result<(), String> {
    let home = std::env::var_os("HOME").ok_or("Cannot locate the home directory.")?;
    let path = std::path::PathBuf::from(home).join("Library/LaunchAgents/dev.Porter.Porter.plist");
    let result = if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("Cannot locate Porter: {e}"))?;
        let escape = |s: &str| {
            s.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        let arguments: String = std::iter::once(exe.to_string_lossy().into_owned())
            .chain(args.iter().cloned())
            .map(|a| format!("<string>{}</string>", escape(&a)))
            .collect();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>dev.Porter.Porter</string>
<key>ProgramArguments</key><array>{arguments}</array>
<key>RunAtLoad</key><true/>
<key>ProcessType</key><string>Interactive</string>
</dict></plist>
"#
        );
        std::fs::create_dir_all(path.parent().unwrap()).and_then(|()| std::fs::write(&path, plist))
    } else {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    };
    result.map_err(|e| format!("Cannot update {}: {e}", path.display()))
}
