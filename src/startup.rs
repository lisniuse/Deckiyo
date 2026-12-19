//! Login registration belongs to the current OS user. Query the actual
//! registration so an external change is reflected when Settings is reopened.
use std::{env, io, path::Path};

#[cfg(windows)]
mod platform {
    use super::*;
    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, KEY_SET_VALUE},
    };
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "PilotDeck";
    fn command(exe: &Path) -> io::Result<String> {
        let path = exe.to_str().ok_or(io::ErrorKind::InvalidInput)?;
        let command = format!("\"{path}\"");
        if command.encode_utf16().count() >= 260 || path.contains('"') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(command)
    }
    pub fn enabled(exe: &Path) -> io::Result<bool> {
        let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(RUN)?;
        Ok(key.get_value::<String, _>(NAME)? == command(exe)?)
    }
    pub fn set(exe: &Path, on: bool) -> io::Result<()> {
        let user = RegKey::predef(HKEY_CURRENT_USER);
        if on {
            let value = command(exe)?;
            user.create_subkey_with_flags(RUN, KEY_SET_VALUE)?
                .0
                .set_value(NAME, &value)
        } else if enabled(exe)? {
            user.open_subkey_with_flags(RUN, KEY_SET_VALUE)?
                .delete_value(NAME)
        } else {
            Err(io::ErrorKind::InvalidData.into())
        }
    }
    #[test]
    fn quoted_path() {
        assert_eq!(
            command(Path::new(r"C:\Program Files\PilotDeck.exe")).unwrap(),
            r#""C:\Program Files\PilotDeck.exe""#
        );
    }
}

#[cfg(any(unix, test))]
fn entry(exe: &Path, mac: bool) -> io::Result<String> {
    let path = exe.to_str().ok_or(io::ErrorKind::InvalidInput)?;
    if path.chars().any(char::is_control) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if mac {
        let path = path
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>com.github.lisniuse.pilotdeck</string>
<key>ProgramArguments</key><array><string>{path}</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
        ))
    } else {
        let mut escaped = String::new();
        for c in path.chars() {
            match c {
                '%' => escaped.push('%'),
                '\\' | '"' | '$' | '`' => escaped.push('\\'),
                _ => {}
            }
            escaped.push(c);
        }
        let escaped = escaped.replace('\\', r"\\");
        Ok(format!(
            "[Desktop Entry]\nType=Application\nName=PilotDeck\nExec=\"{escaped}\"\nTerminal=false\n"
        ))
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::{fs, io::Write, path::PathBuf};
    fn location() -> io::Result<PathBuf> {
        let home = env::home_dir().ok_or(io::ErrorKind::NotFound)?;
        if cfg!(target_os = "macos") {
            Ok(home.join("Library/LaunchAgents/com.github.lisniuse.pilotdeck.plist"))
        } else {
            let root = env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(".config"));
            Ok(root.join("autostart/pilotdeck.desktop"))
        }
    }
    pub fn enabled(exe: &Path) -> io::Result<bool> {
        Ok(fs::read_to_string(location()?)? == entry(exe, cfg!(target_os = "macos"))?)
    }
    pub fn set(exe: &Path, on: bool) -> io::Result<()> {
        let file = location()?;
        if on {
            let contents = entry(exe, cfg!(target_os = "macos"))?;
            let parent = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
            fs::create_dir_all(parent)?;
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            temp.write_all(contents.as_bytes())?;
            temp.as_file().sync_all()?;
            temp.persist(file).map_err(|e| e.error)?;
            Ok(())
        } else if enabled(exe)? {
            fs::remove_file(file)
        } else {
            Err(io::ErrorKind::InvalidData.into())
        }
    }
}

pub fn enabled() -> io::Result<bool> {
    match platform::enabled(&env::current_exe()?) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        other => other,
    }
}
pub fn set(on: bool) -> io::Result<()> {
    platform::set(&env::current_exe()?, on)?;
    if enabled()? != on {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[test]
fn platform_files_quote_the_executable() {
    let exe = Path::new("/Applications/Dev & Tools/Pilot deck 100%");
    assert!(
        entry(exe, true)
            .unwrap()
            .contains("Dev &amp; Tools/Pilot deck 100%")
    );
    assert!(
        entry(exe, false)
            .unwrap()
            .contains("Exec=\"/Applications/Dev & Tools/Pilot deck 100%%\"")
    );
    assert!(entry(Path::new("/home/test\nHidden=true"), false).is_err());
}
