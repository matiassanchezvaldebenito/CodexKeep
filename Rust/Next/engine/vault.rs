//! Local per-Windows-user storage. Only successfully replaced snapshots commit.
//! A damaged committed file must never resurrect a previously sent draft.
use crate::reader::Result;
use serde_json::{json, Value};
use std::{
    ffi::c_void,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const INVALID: &str = "Estado cifrado ilegible. No se recuperaron borradores anteriores.";
const WRITE: &str = "No se pudo guardar el estado cifrado.";
const CRYPTPROTECT_UI_FORBIDDEN: u32 = 1;
const REPLACE_WRITE_THROUGH: u32 = 0x1 | 0x8;

#[repr(C)]
struct Blob {
    size: u32,
    data: *mut u8,
}
impl Blob {
    fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Ok(Self {
            size: bytes.len().try_into().map_err(|_| INVALID)?,
            data: bytes.as_ptr().cast_mut(),
        })
    }
}

#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        input: *const Blob,
        description: *const u16,
        entropy: *const Blob,
        reserved: *mut c_void,
        prompt: *mut c_void,
        flags: u32,
        out: *mut Blob,
    ) -> i32;
    fn CryptUnprotectData(
        input: *const Blob,
        description: *mut *mut u16,
        entropy: *const Blob,
        reserved: *mut c_void,
        prompt: *mut c_void,
        flags: u32,
        out: *mut Blob,
    ) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(mem: *mut c_void) -> *mut c_void;
    fn MoveFileExW(source: *const u16, target: *const u16, flags: u32) -> i32;
}

fn wipe(bytes: &mut [u8]) {
    for b in bytes {
        unsafe { std::ptr::write_volatile(b, 0) }
    }
}

// DPAPI allocates its output with LocalAlloc. Keep the lifetime separate
// from the borrowed input blobs and erase decrypted bytes before freeing.
struct Output(Blob, bool);
impl Output {
    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.0.data, self.0.size as usize) }
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        unsafe {
            if self.1 {
                wipe(std::slice::from_raw_parts_mut(
                    self.0.data,
                    self.0.size as usize,
                ));
            }
            LocalFree(self.0.data.cast());
        }
    }
}

fn dpapi(bytes: &[u8], encrypt: bool) -> Result<Output> {
    protect(bytes, encrypt, b"CodexKeep/workspace/v1")
}

pub(crate) fn image<T>(
    id: &str,
    bytes: &[u8],
    encrypt: bool,
    consume: impl FnOnce(&[u8]) -> Result<T>,
) -> Result<T> {
    let blob = protect(
        bytes,
        encrypt,
        format!("CodexKeep/paste/v1/{id}").as_bytes(),
    )
    .map_err(|_| "No se pudo proteger o abrir la captura")?;
    consume(blob.bytes())
}

fn protect(bytes: &[u8], encrypt: bool, context: &[u8]) -> Result<Output> {
    let input = Blob::from_bytes(bytes)?;
    let entropy = Blob::from_bytes(context)?;
    let mut out = Blob {
        size: 0,
        data: null_mut(),
    };
    let ok = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                null(),
                &entropy,
                null_mut(),
                null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null_mut(),
                null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
    };
    if ok == 0 || out.data.is_null() {
        return Err(if encrypt { WRITE } else { INVALID });
    }
    Ok(Output(out, !encrypt))
}

pub struct Vault {
    _lock: File,
    path: PathBuf,
}
impl Vault {
    pub fn open(root: &Path) -> Result<Self> {
        fs::create_dir_all(root).map_err(|_| WRITE)?;
        let root = root.canonicalize().map_err(|_| WRITE)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(root.join("workspace.lock"))
            .map_err(|_| "Perfil ocupado o sin acceso.")?;
        Ok(Self {
            _lock: lock,
            path: root.join("workspace.dpapi"),
        })
    }

    pub fn load(&self) -> Result<Value> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(e)
                if e.kind() == ErrorKind::NotFound
                    && !self.path.try_exists().map_err(|_| INVALID)? =>
            {
                return Ok(json!({}))
            }
            Err(_) => return Err(INVALID),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| INVALID)?;
        if bytes.is_empty() || bytes.len() as u64 > MAX_BYTES {
            return Err(INVALID);
        }
        let plain = dpapi(&bytes, false)?;
        let value: Value = serde_json::from_slice(plain.bytes()).map_err(|_| INVALID)?;
        if !value.is_object() {
            return Err(INVALID);
        }
        Ok(value)
    }

    pub fn save(&self, value: &Value) -> Result<()> {
        if !value.is_object() {
            return Err(WRITE);
        }
        // Fail closed even if the caller tries to overwrite an unreadable file.
        self.load()?;
        let mut bytes = serde_json::to_vec(value).map_err(|_| WRITE)?;
        let result = dpapi(&bytes, true);
        wipe(&mut bytes);
        let sealed = result?;
        if u64::from(sealed.0.size) > MAX_BYTES {
            return Err(WRITE);
        }

        let temp = self.path.with_extension("dpapi.tmp");
        match fs::remove_file(&temp) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(WRITE),
            _ => {}
        }
        {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(0)
                .open(&temp)
                .map_err(|_| WRITE)?;
            f.write_all(sealed.bytes())
                .and_then(|_| f.sync_all())
                .map_err(|_| WRITE)?;
        }
        let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
        let (src, dst) = (wide(&temp), wide(&self.path));
        if unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), REPLACE_WRITE_THROUGH) } == 0 {
            return Err(WRITE);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    struct Sandbox(PathBuf);
    impl Sandbox {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "CodexKeep test {}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Sandbox {
        fn drop(&mut self) {
            for f in ["workspace.lock", "workspace.dpapi", "workspace.dpapi.tmp"] {
                let _ = fs::remove_file(self.0.join(f));
            }
            let _ = fs::remove_dir(&self.0);
        }
    }
    #[test]
    fn exclusive_until_drop() {
        let dir = Sandbox::new();
        let a = Vault::open(&dir.0).unwrap();
        assert!(Vault::open(&dir.0).is_err());
        drop(a);
        assert!(Vault::open(&dir.0).is_ok());
    }
    #[test]
    fn encrypted_restart_and_replace() {
        let dir = Sandbox::new();
        let a = Vault::open(&dir.0).unwrap();
        assert_eq!(a.load().unwrap(), json!({}));
        let draft = json!({"draft":"synthetic-secret-qa\nñ", "account":"fake"});
        a.save(&draft).unwrap();
        let raw = fs::read(&a.path).unwrap();
        assert!(!raw
            .windows(b"synthetic-secret-qa".len())
            .any(|w| w == b"synthetic-secret-qa"));
        drop(a);
        let b = Vault::open(&dir.0).unwrap();
        assert_eq!(b.load().unwrap(), draft);
        let pending = json!({"pending":"test-id"});
        b.save(&pending).unwrap();
        fs::write(b.path.with_extension("dpapi.tmp"), raw).unwrap();
        drop(b);
        assert_eq!(Vault::open(&dir.0).unwrap().load().unwrap(), pending);
    }
    #[test]
    fn damaged_commit_never_restores_or_overwrites() {
        let dir = Sandbox::new();
        let a = Vault::open(&dir.0).unwrap();
        a.save(&json!({"draft":"old"})).unwrap();
        let prev = fs::read(&a.path).unwrap();
        a.save(&json!({"pending":"sent"})).unwrap();
        fs::write(a.path.with_extension("dpapi.tmp"), prev).unwrap();
        let mut damaged = fs::read(&a.path).unwrap();
        damaged[0] ^= 1;
        fs::write(&a.path, &damaged).unwrap();
        drop(a);
        let b = Vault::open(&dir.0).unwrap();
        assert!(b.load().is_err());
        assert!(b.save(&json!({})).is_err());
        assert_eq!(fs::read(&b.path).unwrap(), damaged);
    }
}
