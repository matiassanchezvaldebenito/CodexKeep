//! Opt-in at sign-in. The tray offers this only for the single default profile.
//! Never replay the original command line (it can contain an import path).
use crate::{reader::Result, repo};
use std::{
    env,
    path::Path,
    ptr::{null, null_mut},
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "CodexKeepNative";
const HKCU: isize = 0x80000001u32 as i32 as isize;
const QUERY: u32 = 1;
const SET: u32 = 2;
const REG_SZ: u32 = 1;
const NOT_FOUND: i32 = 2;
const MORE_DATA: i32 = 234;
const MAX_COMMAND: usize = 260;
const ERROR: &str = "No se pudo consultar o cambiar el inicio con Windows.";
const CONFLICT: &str = "Ya existe otra entrada CodexKeepNative. Se conservó sin cambios.";

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(
        key: isize,
        path: *const u16,
        options: u32,
        access: u32,
        out: *mut isize,
    ) -> i32;
    fn RegCreateKeyExW(
        key: isize,
        path: *const u16,
        reserved: u32,
        class: *mut u16,
        options: u32,
        access: u32,
        security: *const std::ffi::c_void,
        out: *mut isize,
        disposition: *mut u32,
    ) -> i32;
    fn RegQueryValueExW(
        key: isize,
        name: *const u16,
        reserved: *mut u32,
        kind: *mut u32,
        data: *mut u8,
        size: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        key: isize,
        name: *const u16,
        reserved: u32,
        kind: u32,
        data: *const u8,
        size: u32,
    ) -> i32;
    fn RegDeleteValueW(key: isize, name: *const u16) -> i32;
    fn RegCloseKey(key: isize) -> i32;
}
struct Key(isize);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn executable<'a>(path: &'a Path, name: &str) -> Option<&'a str> {
    let raw = path.to_str()?;
    // Only literal drive paths. No expansion, shell, URI, device or share.
    if !path.is_absolute()
        || !raw.as_bytes().first()?.is_ascii_alphabetic()
        || raw.as_bytes().get(1) != Some(&b':')
        || raw.contains('%')
        || !raw[3..].split(['\\', '/']).all(repo::safe_name)
        || path.file_name()?.to_str()? != name
    {
        return None;
    }
    Some(raw)
}

fn command(app: &Path, cli: &Path) -> Option<Vec<u16>> {
    let app = executable(app, "CodexKeep.exe")?;
    let cli = executable(cli, "codex.exe")?;
    let line = wide(&format!("\"{app}\" --keep \"{cli}\""));
    (line.len() <= MAX_COMMAND + 1).then_some(line)
}

fn installed_command(app: &Path) -> Option<Vec<u16>> {
    let app = executable(app, "CodexKeep.exe")?;
    let line = wide(&format!("\"{app}\""));
    (line.len() <= MAX_COMMAND + 1).then_some(line)
}

pub struct Startup(Vec<u16>);
impl Startup {
    pub fn new(exe: &Path) -> Option<Self> {
        if env::var_os("CODEX_HOME").is_some() {
            return None;
        }
        let app = env::current_exe().ok()?;
        let line = if crate::discovery::installed().as_deref() == Ok(exe) {
            installed_command(&app)?
        } else {
            command(&app, exe)?
        };
        for path in [app.as_path(), exe] {
            repo::local_dir(path.parent()?)?;
            if !path.is_file() {
                return None;
            }
        }
        Some(Self(line))
    }
    // Only the exact REG_SZ written by this installation belongs to us.
    // A truncated, redirected or expanded command is never overwritten.
    fn state(&self, status: i32, kind: u32, size: u32, data: &[u16]) -> Result<bool> {
        match status {
            NOT_FOUND => Ok(false),
            0 if kind == REG_SZ
                && size as usize == self.0.len() * 2
                && data.starts_with(&self.0) =>
            {
                Ok(true)
            }
            0 | MORE_DATA => Err(CONFLICT),
            _ => Err(ERROR),
        }
    }
    fn read(&self, key: &Key, name: &[u16]) -> Result<bool> {
        let mut data = [0u16; MAX_COMMAND + 1];
        let mut size = std::mem::size_of_val(&data) as u32;
        let mut kind = 0;
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                name.as_ptr(),
                null_mut(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        self.state(status, kind, size, &data)
    }
    pub fn enabled(&self) -> Result<bool> {
        let mut handle = 0;
        match unsafe { RegOpenKeyExW(HKCU, wide(RUN).as_ptr(), 0, QUERY, &mut handle) } {
            NOT_FOUND => Ok(false),
            0 => self.read(&Key(handle), &wide(NAME)),
            _ => Err(ERROR),
        }
    }
    pub fn toggle(&self, expected: bool) -> Result<bool> {
        let mut handle = 0;
        if unsafe {
            RegCreateKeyExW(
                HKCU,
                wide(RUN).as_ptr(),
                0,
                null_mut(),
                0,
                QUERY | SET,
                null(),
                &mut handle,
                null_mut(),
            )
        } != 0
        {
            return Err(ERROR);
        }
        let key = Key(handle);
        let name = wide(NAME);
        // Re-read on the same handle, independent of the earlier menu state.
        let was_enabled = self.read(&key, &name)?;
        if was_enabled != expected {
            return Err(ERROR);
        }
        let status = unsafe {
            if was_enabled {
                RegDeleteValueW(key.0, name.as_ptr())
            } else {
                RegSetValueExW(
                    key.0,
                    name.as_ptr(),
                    0,
                    REG_SZ,
                    self.0.as_ptr().cast(),
                    (self.0.len() * 2) as u32,
                )
            }
        };
        if status != 0 {
            return Err(ERROR);
        }
        let enabled = self.read(&key, &name)?;
        if enabled == was_enabled {
            return Err(ERROR);
        }
        Ok(enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const APP: &str = r"C:\Aplicación Local\CodexKeep.exe";
    const CLI: &str = r"D:\Codex CLI\codex.exe";
    #[test]
    fn store_launch_does_not_pin_a_versioned_cli_path() {
        assert_eq!(
            installed_command(Path::new(APP)),
            Some(wide(&format!("\"{APP}\"")))
        );
        assert!(installed_command(Path::new("CodexKeep.exe")).is_none());
    }
    #[test]
    fn only_literal_quoted_executables() {
        let line = command(Path::new(APP), Path::new(CLI)).unwrap();
        assert_eq!(
            line,
            wide(r#""C:\Aplicación Local\CodexKeep.exe" --keep "D:\Codex CLI\codex.exe""#)
        );
        for bad in [
            r"codex.exe",
            r"D:codex.exe",
            r"\\server\share\codex.exe",
            r"\\?\D:\codex.exe",
            r"D:\%USER%\codex.exe",
            r"D:\..\codex.exe",
            r#"D:\test" --flag "\codex.exe"#,
            r"D:\test.cmd",
            "D:\\bad\0name\\codex.exe",
        ] {
            assert!(command(Path::new(APP), Path::new(bad)).is_none());
        }
        assert!(command(Path::new("native-pilot.exe"), Path::new(CLI)).is_none());
        let long = format!("D:\\{}\\codex.exe", "🎯".repeat(120));
        assert!(command(Path::new(APP), Path::new(&long)).is_none());
    }
    #[test]
    fn foreign_and_malformed_values_are_not_toggleable() {
        let startup = Startup(command(Path::new(APP), Path::new(CLI)).unwrap());
        let data = &startup.0;
        let size = (data.len() * 2) as u32;
        assert_eq!(startup.state(NOT_FOUND, 0, 0, &[]), Ok(false));
        assert_eq!(startup.state(0, REG_SZ, size, data), Ok(true));
        assert_eq!(startup.state(0, 2, size, data), Err(CONFLICT));
        assert_eq!(startup.state(0, REG_SZ, size - 1, data), Err(CONFLICT));
        assert_eq!(startup.state(0, REG_SZ, size + 2, data), Err(CONFLICT));
        assert_eq!(startup.state(MORE_DATA, REG_SZ, size, data), Err(CONFLICT));
        assert_eq!(startup.state(5, 0, 0, &[]), Err(ERROR));
        let mut other = data.clone();
        other[1] = b'E' as u16;
        assert_eq!(startup.state(0, REG_SZ, size, &other), Err(CONFLICT));
    }
}
