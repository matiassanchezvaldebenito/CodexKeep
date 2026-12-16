//! Windows Shell folder picker. Keep the apartment alive until the last Release.
use crate::{native::win::H, reader::Result};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr::null_mut};

const FOS_NOCHANGEDIR: u32 = 0x8;
const FOS_PICKFOLDERS: u32 = 0x20;
const FOS_FORCEFILESYSTEM: u32 = 0x40;
const FOS_PATHMUSTEXIST: u32 = 0x800;
const FOS_DONTADDTORECENT: u32 = 0x02000000;
const OPTIONS: u32 = FOS_PICKFOLDERS
    | FOS_FORCEFILESYSTEM
    | FOS_PATHMUSTEXIST
    | FOS_NOCHANGEDIR
    | FOS_DONTADDTORECENT;
const SIGDN_FILESYSPATH: u32 = 0x80058000;
const CANCELLED: i32 = 0x800704c7u32 as i32;
const ERROR: &str = "No se pudo abrir el selector de carpetas.";
const PATH_ERROR: &str = "No se pudo obtener la ruta de la carpeta.";

// Vtable prefixes from ShObjIdl_core.h. Unused methods occupy one pointer each.
#[repr(C)]
struct Unknown {
    _query_addref: [usize; 2],
    release: unsafe extern "system" fn(*mut *const Unknown) -> u32,
}
type Interface<T> = *mut *const T;
#[repr(C)]
struct Dialog {
    _base: Unknown,
    show: unsafe extern "system" fn(Interface<Self>, H) -> i32,
    _file_types_and_events: [usize; 5],
    set_options: unsafe extern "system" fn(Interface<Self>, u32) -> i32,
    get_options: unsafe extern "system" fn(Interface<Self>, *mut u32) -> i32,
    _folders_and_labels: [usize; 9],
    get_result: unsafe extern "system" fn(Interface<Self>, *mut Interface<Item>) -> i32,
}
#[repr(C)]
struct Item {
    _base: Unknown,
    _bind_parent: [usize; 2],
    get_name: unsafe extern "system" fn(Interface<Self>, u32, *mut *mut u16) -> i32,
}

#[link(name = "uuid", kind = "static", modifiers = "-bundle")]
extern "system" {
    static CLSID_FileOpenDialog: [u32; 4];
    static IID_IFileOpenDialog: [u32; 4];
}
#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: H, flags: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        class: *const [u32; 4],
        outer: H,
        context: u32,
        iid: *const [u32; 4],
        result: *mut Interface<Dialog>,
    ) -> i32;
    fn CoTaskMemFree(p: *mut u16);
}

struct Apartment;
impl Apartment {
    unsafe fn enter() -> Result<Self> {
        // COINIT_APARTMENTTHREADED. S_FALSE also requires CoUninitialize.
        if CoInitializeEx(0, 2) < 0 {
            return Err(ERROR);
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
struct Com<T>(Interface<T>);
impl<T> Drop for Com<T> {
    fn drop(&mut self) {
        unsafe {
            let p = self.0.cast::<*const Unknown>();
            ((**p).release)(p);
        }
    }
}
struct Name(*mut u16);
impl Drop for Name {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(self.0) }
    }
}

unsafe fn create() -> Result<Com<Dialog>> {
    let mut raw = null_mut();
    if CoCreateInstance(&CLSID_FileOpenDialog, 0, 1, &IID_IFileOpenDialog, &mut raw) < 0
        || raw.is_null()
    {
        return Err(ERROR);
    }
    let dialog = Com(raw);
    let mut flags = 0;
    if ((**raw).get_options)(raw, &mut flags) < 0 || ((**raw).set_options)(raw, flags | OPTIONS) < 0
    {
        return Err(ERROR);
    }
    Ok(dialog)
}

fn accepted(hr: i32) -> Result<bool> {
    match hr {
        CANCELLED => Ok(false),
        n if n < 0 => Err(ERROR),
        _ => Ok(true),
    }
}

/// Call on the window thread without holding a UI borrow. Show pumps messages.
pub unsafe fn choose(owner: H) -> Result<Option<PathBuf>> {
    let _apartment = Apartment::enter()?;
    let dialog = create()?;
    if !accepted(((**dialog.0).show)(dialog.0, owner))? {
        return Ok(None);
    }
    let mut raw = null_mut();
    if ((**dialog.0).get_result)(dialog.0, &mut raw) < 0 || raw.is_null() {
        return Err(PATH_ERROR);
    }
    let item = Com(raw);
    let mut ptr = null_mut();
    if ((**item.0).get_name)(item.0, SIGDN_FILESYSPATH, &mut ptr) < 0 || ptr.is_null() {
        return Err(PATH_ERROR);
    }
    let name = Name(ptr);
    let mut len = 0;
    while *name.0.add(len) != 0 {
        len += 1;
    }
    let path = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(name.0, len)));
    if !path.is_absolute() {
        return Err(PATH_ERROR);
    }
    Ok(Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_is_not_a_shell_failure() {
        assert_eq!(accepted(CANCELLED), Ok(false));
        assert_eq!(accepted(0), Ok(true));
        assert!(accepted(-1).is_err());
    }

    #[test]
    fn configure_shell_without_showing_it() {
        unsafe {
            let _sta = Apartment::enter().unwrap();
            let _nested = Apartment::enter().unwrap();
            let dialog = create().unwrap();
            let mut flags = 0;
            assert!(((**dialog.0).get_options)(dialog.0, &mut flags) >= 0);
            assert_eq!(flags & OPTIONS, OPTIONS);
        }
    }
}
