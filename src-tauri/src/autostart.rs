use std::path::Path;

use crate::error::DownloadError;

#[cfg(target_os = "windows")]
const RUN_KEY: &str = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
#[cfg(target_os = "windows")]
const RUN_VALUE_NAME: &str = "SpliceDM";
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[allow(dead_code)]
fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[allow(dead_code)]
pub fn build_macos_launch_agent_plist(exe_path: &Path) -> String {
    let escaped = xml_escape(&exe_path.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.splicedm.app</string>
  <key>ProgramArguments</key>
  <array>
    <string>{escaped}</string>
    <string>--minimized</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
</dict>
</plist>
"#
    )
}

#[allow(dead_code)]
pub fn build_linux_desktop_entry(exe_path: &Path) -> String {
    let path_str = exe_path.to_string_lossy().replace('"', "\\\"");
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=SpliceDM\n\
         Comment=High-performance multi-segment download manager\n\
         Exec=\"{path_str}\" --minimized\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

pub fn is_autostart_enabled() -> Result<bool, DownloadError> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new("reg")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["query", RUN_KEY, "/v", RUN_VALUE_NAME])
            .output()?;
        Ok(output.status.success())
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").ok_or(DownloadError::NoSystemDir("HOME"))?;
        let plist = std::path::PathBuf::from(home)
            .join("Library/LaunchAgents/com.splicedm.app.plist");
        Ok(plist.exists())
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let home = std::env::var_os("HOME").ok_or(DownloadError::NoSystemDir("HOME"))?;
        let desktop = std::path::PathBuf::from(home)
            .join(".config/autostart/splicedm.desktop");
        Ok(desktop.exists())
    }
}

pub fn set_autostart_enabled(enabled: bool) -> Result<bool, DownloadError> {
    let exe = std::env::current_exe()?;

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        if enabled {
            let cmd_val = format!("\"{}\" --minimized", exe.to_string_lossy());
            let status = std::process::Command::new("reg")
                .creation_flags(CREATE_NO_WINDOW)
                .args([
                    "add",
                    RUN_KEY,
                    "/v",
                    RUN_VALUE_NAME,
                    "/t",
                    "REG_SZ",
                    "/d",
                    &cmd_val,
                    "/f",
                ])
                .status()?;
            if !status.success() {
                return Err(DownloadError::Io(std::io::Error::other(
                    "Failed to register Windows startup entry",
                )));
            }
            Ok(true)
        } else {
            let _ = std::process::Command::new("reg")
                .creation_flags(CREATE_NO_WINDOW)
                .args(["delete", RUN_KEY, "/v", RUN_VALUE_NAME, "/f"])
                .status();
            Ok(false)
        }
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").ok_or(DownloadError::NoSystemDir("HOME"))?;
        let dir = std::path::PathBuf::from(home).join("Library/LaunchAgents");
        let plist = dir.join("com.splicedm.app.plist");
        if enabled {
            std::fs::create_dir_all(&dir)?;
            std::fs::write(&plist, build_macos_launch_agent_plist(&exe))?;
            Ok(true)
        } else {
            let _ = std::fs::remove_file(&plist);
            Ok(false)
        }
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let home = std::env::var_os("HOME").ok_or(DownloadError::NoSystemDir("HOME"))?;
        let dir = std::path::PathBuf::from(home).join(".config/autostart");
        let desktop = dir.join("splicedm.desktop");
        if enabled {
            std::fs::create_dir_all(&dir)?;
            std::fs::write(&desktop, build_linux_desktop_entry(&exe))?;
            Ok(true)
        } else {
            let _ = std::fs::remove_file(&desktop);
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_macos_and_linux_autostart_manifests() {
        let plist = build_macos_launch_agent_plist(Path::new("/Applications/SpliceDM.app/Contents/MacOS/splicedm"));
        assert!(plist.contains("<string>com.splicedm.app</string>"));
        assert!(plist.contains("<string>--minimized</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>"));

        let desktop = build_linux_desktop_entry(Path::new("/usr/bin/splicedm"));
        assert!(desktop.contains("Exec=\"/usr/bin/splicedm\" --minimized"));
        assert!(desktop.contains("X-GNOME-Autostart-enabled=true"));
    }
}
