//! Resolve the current user's registered Codex package without PATH, aliases,
//! a shell, or enumeration of WindowsApps. Never cache a versioned path.
use crate::reader::Result;
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Component, PathBuf, Prefix},
    ptr::null_mut,
};

const FAMILY: &str = "OpenAI.Codex_2p2nqsd0c76g0";
const MISSING: &str = "No se encontró el ejecutable del paquete instalado de Codex.";
const PACKAGE_FILTER_HEAD: u32 = 0x10;
const PACKAGE_PROPERTY_DEVELOPMENT_MODE: u32 = 0x10000;
const ERROR_INSUFFICIENT_BUFFER: i32 = 122;

// Signatures from the Windows SDK appmodel.h. Lengths count UTF-16 units.
#[link(name = "kernel32")]
extern "system" {
    fn FindPackagesByPackageFamily(
        family: *const u16,
        filters: u32,
        count: *mut u32,
        names: *mut *mut u16,
        length: *mut u32,
        buffer: *mut u16,
        properties: *mut u32,
    ) -> i32;
    fn GetPackagePathByFullName(name: *const u16, length: *mut u32, path: *mut u16) -> i32;
}

// Compare the four numeric MSIX components, not their lexicographic order.
// Only a main package has an empty resource ID between the last two '_'.
fn version(name: &str, properties: u32) -> Option<[u16; 4]> {
    if properties & PACKAGE_PROPERTY_DEVELOPMENT_MODE != 0 {
        return None;
    }
    let (product, publisher) = FAMILY.split_once('_')?;
    let mut fields = name.split('_');
    if !fields.next()?.eq_ignore_ascii_case(product) {
        return None;
    }
    let mut parts = fields.next()?.split('.');
    let mut v = [0; 4];
    for unit in &mut v {
        let s = parts.next()?;
        if !s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *unit = s.parse().ok()?;
    }
    if parts.next().is_some()
        || fields.next()?.is_empty()
        || !fields.next()?.is_empty()
        || !fields.next()?.eq_ignore_ascii_case(publisher)
        || fields.next().is_some()
    {
        return None;
    }
    Some(v)
}

fn names() -> Result<Vec<String>> {
    let family: Vec<_> = FAMILY.encode_utf16().chain([0]).collect();
    let mut count = 0;
    let mut length = 0;
    let status = unsafe {
        FindPackagesByPackageFamily(
            family.as_ptr(),
            PACKAGE_FILTER_HEAD,
            &mut count,
            null_mut(),
            &mut length,
            null_mut(),
            null_mut(),
        )
    };
    if status != ERROR_INSUFFICIENT_BUFFER
        || !(1..=128).contains(&count)
        || !(1..=65536).contains(&length)
    {
        return Err(MISSING);
    }
    let mut pointers = vec![null_mut(); count as usize];
    let mut properties = vec![0; count as usize];
    let mut buffer = vec![0; length as usize];
    let status = unsafe {
        FindPackagesByPackageFamily(
            family.as_ptr(),
            PACKAGE_FILTER_HEAD,
            &mut count,
            pointers.as_mut_ptr(),
            &mut length,
            buffer.as_mut_ptr(),
            properties.as_mut_ptr(),
        )
    };
    if status != 0 || count as usize > pointers.len() || length as usize > buffer.len() {
        return Err(MISSING);
    }
    let mut packages = Vec::new();
    for (ptr, flags) in pointers.into_iter().zip(properties).take(count as usize) {
        // The returned names point into our buffer. Read only within that allocation.
        let offset = (ptr as usize)
            .checked_sub(buffer.as_ptr() as usize)
            .ok_or(MISSING)?;
        if offset % 2 != 0 {
            return Err(MISSING);
        }
        let tail = buffer.get(offset / 2..length as usize).ok_or(MISSING)?;
        let end = tail.iter().position(|&c| c == 0).ok_or(MISSING)?;
        let name = String::from_utf16(&tail[..end]).map_err(|_| MISSING)?;
        if let Some(v) = version(&name, flags) {
            packages.push((v, name));
        }
    }
    packages.sort_unstable_by(|a, b| b.cmp(a));
    Ok(packages.into_iter().map(|(_, name)| name).collect())
}

fn executable(root: &[u16]) -> Option<PathBuf> {
    let root = root.strip_suffix(&[0])?;
    if root.contains(&0) {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(root));
    let mut parts = path.components();
    if !matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        || parts.next() != Some(Component::RootDir)
        || parts.next().is_none()
        || path.components().any(|c| c == Component::ParentDir)
    {
        return None;
    }
    Some(path.join(r"app\resources\codex.exe"))
}

pub fn installed() -> Result<PathBuf> {
    let mut path = vec![0; 32768];
    for name in names()? {
        let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
        let mut length = path.len() as u32;
        let status =
            unsafe { GetPackagePathByFullName(wide.as_ptr(), &mut length, path.as_mut_ptr()) };
        if status == 0 {
            if let Some(exe) = path.get(..length as usize).and_then(executable) {
                if exe.is_file() {
                    return Ok(exe);
                }
            }
        }
    }
    Err(MISSING)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_registered_family_heads_with_numeric_versions() {
        let old = "OpenAI.Codex_26.9.8.0_x64__2p2nqsd0c76g0";
        let new = "OpenAI.Codex_26.10.0.1_x64__2p2nqsd0c76g0";
        assert_eq!(version(new, 0), Some([26, 10, 0, 1]));
        assert!(version(new, 0) > version(old, 0));
        assert!(version(new, PACKAGE_PROPERTY_DEVELOPMENT_MODE).is_none());
        for invalid in [
            "Other.Codex_26.9.8.0_x64__2p2nqsd0c76g0",
            "OpenAI.Codex_26.9.8.0_x64__wrong",
            "OpenAI.Codex_26.9.8.0_x64_resources_2p2nqsd0c76g0",
            "OpenAI.Codex_26.9.8_x64__2p2nqsd0c76g0",
            "OpenAI.Codex_26.9.8.65536_x64__2p2nqsd0c76g0",
        ] {
            assert!(version(invalid, 0).is_none());
        }
    }

    #[test]
    fn package_path_is_absolute_and_never_uses_a_relative_fallback() {
        let path = |s: &str| executable(&s.encode_utf16().chain([0]).collect::<Vec<_>>());
        assert_eq!(
            path(r"D:\Aplicaciones instaladas\Paquete"),
            Some(PathBuf::from(
                r"D:\Aplicaciones instaladas\Paquete\app\resources\codex.exe"
            ))
        );
        for bad in [
            "",
            ".",
            "C:local",
            r"\\server\share",
            r"C:\a\..\b",
            "D:\\a\0b",
        ] {
            assert!(path(bad).is_none());
        }
        assert!(executable(&[65]).is_none());
    }

    #[test]
    #[ignore = "read-only check against KEEP_TEST_CODEX for the current Windows user"]
    fn registered_codex_matches_expected_installation() -> Result<()> {
        let error = "Comprueba KEEP_TEST_CODEX y la instalación registrada.";
        let expected = PathBuf::from(std::env::var_os("KEEP_TEST_CODEX").ok_or(error)?);
        if !expected.is_absolute()
            || installed()?.canonicalize().map_err(|_| error)?
                != expected.canonicalize().map_err(|_| error)?
        {
            return Err(error);
        }
        Ok(())
    }
}
