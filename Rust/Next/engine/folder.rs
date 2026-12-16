//! Windows Shell folder and file pickers. Keep the apartment alive until the last Release.
use crate::{native::win::H, reader::Result};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr::null_mut};

const FOS_NOCHANGEDIR: u32 = 0x8;
const FOS_PICKFOLDERS: u32 = 0x20;
const FOS_FORCEFILESYSTEM: u32 = 0x40;
const FOS_PATHMUSTEXIST: u32 = 0x800;
const FOS_DONTADDTORECENT: u32 = 0x02000000;
const FOS_ALLOWMULTISELECT: u32 = 0x200;
const FOS_FILEMUSTEXIST: u32 = 0x1000;
const FOLDER: u32 = FOS_PICKFOLDERS;
const FILES: u32 = FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST;
const COMMON: u32 = FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR | FOS_DONTADDTORECENT;
const SIGDN_FILESYSPATH: u32 = 0x80058000;
const CANCELLED: i32 = 0x800704c7u32 as i32;
const ERROR: &str = "No se pudo abrir el selector de Windows.";
const PATH_ERROR: &str = "No se pudo obtener la ruta seleccionada.";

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
    _remaining_dialog_methods: [usize; 6],
    get_results: unsafe extern "system" fn(Interface<Self>, *mut Interface<Items>) -> i32,
}
#[repr(C)]
struct Items {
    _base: Unknown,
    _bind_and_properties: [usize; 4],
    count: unsafe extern "system" fn(Interface<Self>, *mut u32) -> i32,
    at: unsafe extern "system" fn(Interface<Self>, u32, *mut Interface<Item>) -> i32,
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

unsafe fn create(mode: u32) -> Result<Com<Dialog>> {
    let mut raw = null_mut();
    if CoCreateInstance(&CLSID_FileOpenDialog, 0, 1, &IID_IFileOpenDialog, &mut raw) < 0
        || raw.is_null()
    {
        return Err(ERROR);
    }
    let dialog = Com(raw);
    let mut flags = 0;
    if ((**raw).get_options)(raw, &mut flags) < 0
        || ((**raw).set_options)(raw, flags | COMMON | mode) < 0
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

unsafe fn path(item: Com<Item>) -> Result<PathBuf> {
    let mut ptr = null_mut();
    if ((**item.0).get_name)(item.0, SIGDN_FILESYSPATH, &mut ptr) < 0 || ptr.is_null() {
        return Err(PATH_ERROR);
    }
    let name = Name(ptr);
    let mut len = 0;
    while *name.0.add(len) != 0 {
        len += 1;
    }
    Ok(PathBuf::from(OsString::from_wide(
        std::slice::from_raw_parts(name.0, len),
    )))
}

/// Call on the window thread without holding a UI borrow. Show pumps messages.
pub unsafe fn choose(owner: H) -> Result<Option<PathBuf>> {
    let _apartment = Apartment::enter()?;
    let dialog = create(FOLDER)?;
    if !accepted(((**dialog.0).show)(dialog.0, owner))? {
        return Ok(None);
    }
    let mut raw = null_mut();
    if ((**dialog.0).get_result)(dialog.0, &mut raw) < 0 || raw.is_null() {
        return Err(PATH_ERROR);
    }
    let folder = path(Com(raw))?;
    if !folder.is_absolute() {
        return Err(PATH_ERROR);
    }
    Ok(Some(folder))
}

fn file_name(path: PathBuf) -> Result<String> {
    path.into_os_string().into_string().map_err(|_| PATH_ERROR)
}

/// GetResults returns one full path per item. Reject the whole selection if
/// a name cannot be represented losslessly. Attachment checks run downstream.
pub unsafe fn choose_files(hwnd: H) -> Result<Vec<String>> {
    let _apartment = Apartment::enter()?;
    let dialog = create(FILES)?;
    if !accepted(((**dialog.0).show)(dialog.0, hwnd))? {
        return Ok(Vec::new());
    }
    let mut array = null_mut();
    if ((**dialog.0).get_results)(dialog.0, &mut array) < 0 || array.is_null() {
        return Err(PATH_ERROR);
    }
    let items = Com(array);
    let mut count = 0;
    if ((**items.0).count)(items.0, &mut count) < 0 || count == 0 {
        return Err(PATH_ERROR);
    }
    (0..count)
        .map(|index| {
            let mut raw = null_mut();
            if ((**items.0).at)(items.0, index, &mut raw) < 0 || raw.is_null() {
                return Err(PATH_ERROR);
            }
            file_name(path(Com(raw))?)
        })
        .collect()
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
            for mode in [FOLDER, FILES] {
                let dialog = create(mode).unwrap();
                let mut flags = 0;
                assert!(((**dialog.0).get_options)(dialog.0, &mut flags) >= 0);
                assert_eq!(flags & COMMON, COMMON);
                assert_eq!(
                    flags & (FOS_PICKFOLDERS | FOS_ALLOWMULTISELECT),
                    mode & (FOS_PICKFOLDERS | FOS_ALLOWMULTISELECT)
                );
                assert_eq!(flags & mode, mode);
            }
        }
    }

    #[test]
    fn file_selection_preserves_long_names_and_rejects_invalid_utf16() {
        let input = format!("C:\\{}Imagen Ñ 🧩 & copia.png", "una carpeta\\".repeat(50));
        let mut units: Vec<_> = input.encode_utf16().collect();
        assert_eq!(file_name(OsString::from_wide(&units).into()), Ok(input));
        units.push(0xd800);
        assert!(file_name(OsString::from_wide(&units).into()).is_err());
    }

    #[test]
    fn shell_vtable_slots_match_windows_sdk() {
        use std::mem::{offset_of, size_of};
        let slot = size_of::<usize>();
        assert_eq!(offset_of!(Dialog, get_result), 20 * slot);
        assert_eq!(offset_of!(Dialog, get_results), 27 * slot);
        assert_eq!(offset_of!(Items, count), 7 * slot);
        assert_eq!(offset_of!(Items, at), 8 * slot);
        assert_eq!(offset_of!(Item, get_name), 5 * slot);
    }
}
