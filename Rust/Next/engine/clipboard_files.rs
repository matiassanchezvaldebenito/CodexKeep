//! Called only for an explicit Paste. Clipboard handles are borrowed.
//! The workspace references separate per-user DPAPI blobs, never plaintext PNGs.
use crate::{native::win::H, reader::Result};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::PathBuf,
    ptr::{null, null_mut},
};

const CF_HDROP: u32 = 15;
const CF_BITMAP: u32 = 2;
const IMAGE_ERROR: &str = "No se pudo convertir la imagen a PNG";
const FILE_ERROR: &str = "No se pudo leer la lista de archivos";
const SAVE_ERROR: &str = "No se pudo guardar la imagen en la carpeta local";
const MAX_BYTES: usize = 64 * 1024 * 1024;

#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(hwnd: H) -> i32;
    fn CloseClipboard() -> i32;
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn GetClipboardData(format: u32) -> H;
}
#[link(name = "shell32")]
extern "system" {
    fn DragQueryFileW(drop: H, index: u32, path: *mut u16, size: u32) -> u32;
}
#[link(name = "kernel32")]
extern "system" {
    fn SetFileInformationByHandle(file: H, class: u32, info: *const u8, size: u32) -> i32;
}
#[link(name = "ole32")]
extern "system" {
    fn CoCreateGuid(guid: *mut [u32; 4]) -> i32;
}
#[repr(C)]
#[derive(Default)]
struct Bitmap {
    kind: i32,
    width: i32,
    height: i32,
    stride: i32,
    planes: u16,
    depth: u16,
    bits: H,
}
#[link(name = "gdi32")]
extern "system" {
    fn GetObjectW(object: H, size: i32, buffer: *mut Bitmap) -> i32;
}

#[repr(C)]
struct Startup {
    version: u32,
    callback: H,
    suppress_background: i32,
    suppress_external_codecs: i32,
}
#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);
const PNG: Guid = Guid(
    0x557cf406,
    0x1a04,
    0x11d3,
    [0x9a, 0x73, 0, 0, 0xf8, 0x1e, 0xf3, 0x2e],
);

#[link(name = "gdiplus")]
extern "system" {
    fn GdiplusStartup(token: *mut usize, input: *const Startup, output: H) -> i32;
    fn GdiplusShutdown(token: usize);
    fn GdipCreateBitmapFromHBITMAP(bitmap: H, palette: H, image: *mut H) -> i32;
    fn GdipDisposeImage(image: H) -> i32;
    fn GdipSaveImageToStream(image: H, stream: H, encoder: *const Guid, params: H) -> i32;
}
#[link(name = "shlwapi")]
extern "system" {
    fn SHCreateMemStream(data: *const u8, length: u32) -> H;
}

// IStream prefix through Seek (IUnknown and ISequentialStream precede it).
#[repr(C)]
struct StreamVtable {
    query: H,
    add_ref: H,
    release: unsafe extern "system" fn(H) -> u32,
    read: unsafe extern "system" fn(H, *mut u8, u32, *mut u32) -> i32,
    write: H,
    seek: unsafe extern "system" fn(H, i64, u32, *mut u64) -> i32,
}
struct Stream(H);
impl Stream {
    unsafe fn vtable(&self) -> &StreamVtable {
        &**(self.0 as *const *const StreamVtable)
    }
    unsafe fn bytes(&self) -> Result<Vec<u8>> {
        let vt = self.vtable();
        let mut size = 0u64;
        if (vt.seek)(self.0, 0, 2, &mut size) < 0
            || !(8..=MAX_BYTES as u64).contains(&size)
            || (vt.seek)(self.0, 0, 0, null_mut()) < 0
        {
            return Err(IMAGE_ERROR);
        }
        let mut bytes = vec![0; size as usize];
        let mut read = 0;
        if (vt.read)(self.0, bytes.as_mut_ptr(), size as u32, &mut read) != 0
            || u64::from(read) != size
            || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            || !bytes.ends_with(b"IEND\xae\x42\x60\x82")
        {
            return Err(IMAGE_ERROR);
        }
        Ok(bytes)
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        unsafe {
            (self.vtable().release)(self.0);
        }
    }
}
struct Gdi(usize);
impl Drop for Gdi {
    fn drop(&mut self) {
        unsafe { GdiplusShutdown(self.0) }
    }
}
struct Image(H);
impl Drop for Image {
    fn drop(&mut self) {
        unsafe {
            GdipDisposeImage(self.0);
        }
    }
}

unsafe fn encode(bitmap: H) -> Result<Vec<u8>> {
    let mut info = Bitmap::default();
    let size = std::mem::size_of::<Bitmap>() as i32;
    if bitmap == 0
        || GetObjectW(bitmap, size, &mut info) != size
        || info.width <= 0
        || info.height <= 0
        || i64::from(info.width) * i64::from(info.height) > (MAX_BYTES / 4) as i64
    {
        return Err(IMAGE_ERROR);
    }
    let startup = Startup {
        version: 1,
        callback: 0,
        suppress_background: 0,
        suppress_external_codecs: 1,
    };
    let mut token = 0;
    if GdiplusStartup(&mut token, &startup, 0) != 0 {
        return Err(IMAGE_ERROR);
    }
    let _gdi = Gdi(token);
    let mut image = 0;
    if GdipCreateBitmapFromHBITMAP(bitmap, 0, &mut image) != 0 || image == 0 {
        return Err(IMAGE_ERROR);
    }
    let image = Image(image);
    let stream = SHCreateMemStream(null(), 0);
    if stream == 0 {
        return Err(IMAGE_ERROR);
    }
    let stream = Stream(stream);
    if GdipSaveImageToStream(image.0, stream.0, &PNG, 0) != 0 {
        return Err(IMAGE_ERROR);
    }
    drop(image);
    drop(_gdi);
    stream.bytes()
}

unsafe fn paths(drop: H) -> Result<Vec<String>> {
    if drop == 0 {
        return Err(FILE_ERROR);
    }
    let count = DragQueryFileW(drop, u32::MAX, null_mut(), 0);
    if !(1..=64).contains(&count) {
        return Err(FILE_ERROR);
    }
    let mut files = Vec::with_capacity(count as usize);
    for index in 0..count {
        let length = DragQueryFileW(drop, index, null_mut(), 0);
        if !(1..32768).contains(&length) {
            return Err(FILE_ERROR);
        }
        let mut buffer = vec![0; length as usize + 1];
        if DragQueryFileW(drop, index, buffer.as_mut_ptr(), length + 1) != length
            || buffer.pop() != Some(0)
            || buffer.contains(&0)
        {
            return Err(FILE_ERROR);
        }
        files.push(String::from_utf16(&buffer).map_err(|_| FILE_ERROR)?);
    }
    Ok(files)
}

// Keep non-delete-sharing handles on the directory chain until the new file
// is closed. Never follow a reparse point or create missing ancestors of LocalAppData.
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
fn pin(path: &std::path::Path) -> Result<File> {
    let dir = OpenOptions::new()
        .access_mode(0x80) // FILE_READ_ATTRIBUTES
        .share_mode(1 | 2)
        .custom_flags(0x0200_0000 | OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| SAVE_ERROR)?;
    let info = dir.metadata().map_err(|_| SAVE_ERROR)?;
    if !info.is_dir() || info.file_attributes() & 0x400 != 0 {
        return Err(SAVE_ERROR);
    }
    Ok(dir)
}

fn save(bytes: &[u8]) -> Result<String> {
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(SAVE_ERROR)?);
    save_at(base, bytes)
}

fn save_at(base: PathBuf, bytes: &[u8]) -> Result<String> {
    let base = crate::repo::local_dir(&base).ok_or(SAVE_ERROR)?;
    let mut held = Vec::new();
    for ancestor in base.ancestors().collect::<Vec<_>>().into_iter().rev() {
        held.push(pin(ancestor)?);
    }
    let mut path = base;
    for child in ["CodexKeep", "Native", "Paste"] {
        path.push(child);
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(SAVE_ERROR),
        }
        held.push(pin(&path)?);
    }
    let mut guid = [0u32; 4];
    if unsafe { CoCreateGuid(&mut guid) } != 0 {
        return Err(SAVE_ERROR);
    }
    let [a, b, c, d] = guid;
    let id = format!("{a:08x}{b:08x}{c:08x}{d:08x}");
    path.push(format!("{id}.dpapi"));
    crate::vault::image(&id, bytes, true, |bytes| {
        let mut file = OpenOptions::new()
            .write(true)
            .access_mode(0x4000_0000 | 0x0001_0000) // GENERIC_WRITE | DELETE
            .create_new(true)
            .share_mode(0)
            .custom_flags(OPEN_REPARSE_POINT)
            .open(&path)
            .map_err(|_| SAVE_ERROR)?;
        if file
            .write_all(bytes)
            .and_then(|_| file.sync_data())
            .is_err()
        {
            // Best effort cleanup via this exact handle, never by looking up the name again.
            unsafe {
                SetFileInformationByHandle(file.as_raw_handle() as H, 4, &1, 1);
            }
            return Err(SAVE_ERROR);
        }
        Ok(format!("keep-paste:{id}"))
    })
}

pub fn capture_id(value: &str) -> Option<&str> {
    value
        .strip_prefix("keep-paste:")
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn location(base: PathBuf, id: &str) -> Result<PathBuf> {
    let mut dir = crate::repo::local_dir(&base.join("CodexKeep/Native/Paste")).ok_or(SAVE_ERROR)?;
    dir.push(format!("{id}.dpapi"));
    let metadata = dir.symlink_metadata().map_err(|_| SAVE_ERROR)?;
    if !metadata.is_file()
        || metadata.file_attributes() & 0x400 != 0
        || metadata.len() > (MAX_BYTES + 4096) as u64
    {
        return Err(SAVE_ERROR);
    }
    Ok(dir)
}

pub fn stored(id: &str) -> Result<PathBuf> {
    location(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(SAVE_ERROR)?),
        id,
    )
}

#[link(name = "crypt32")]
extern "system" {
    fn CryptBinaryToStringA(
        bytes: *const u8,
        size: u32,
        flags: u32,
        out: *mut u8,
        len: *mut u32,
    ) -> i32;
}

fn data_url(png: &[u8]) -> Result<String> {
    if png.len() > MAX_BYTES || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(IMAGE_ERROR);
    }
    const HEADER: &[u8] = b"data:image/png;base64,";
    let mut size = (4 * png.len().div_ceil(3) + 1) as u32;
    let mut out = vec![0; HEADER.len() + size as usize];
    out[..HEADER.len()].copy_from_slice(HEADER);
    // CRYPT_STRING_BASE64 | CRYPT_STRING_NOCRLF
    if unsafe {
        CryptBinaryToStringA(
            png.as_ptr(),
            png.len() as u32,
            0x40000001,
            out[HEADER.len()..].as_mut_ptr(),
            &mut size,
        )
    } == 0
    {
        return Err(IMAGE_ERROR);
    }
    out.truncate(HEADER.len() + size as usize);
    String::from_utf8(out).map_err(|_| IMAGE_ERROR)
}

fn read_url(path: &std::path::Path) -> Result<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| SAVE_ERROR)?;
    let mut encrypted = Vec::new();
    file.take((MAX_BYTES + 4097) as u64)
        .read_to_end(&mut encrypted)
        .map_err(|_| SAVE_ERROR)?;
    if encrypted.len() > MAX_BYTES + 4096 {
        return Err(IMAGE_ERROR);
    }
    crate::vault::image(
        path.file_stem()
            .and_then(|s| s.to_str())
            .ok_or(SAVE_ERROR)?,
        &encrypted,
        false,
        data_url,
    )
}

// Only materialize an image for an explicit dispatch. No encoded data in
// draft snapshots, pending records, diagnostics, or comparison keys.
pub fn expand(input: &mut serde_json::Value) -> Result<()> {
    for part in input.as_array_mut().ok_or(IMAGE_ERROR)? {
        if let Some(id) = part["path"].as_str().and_then(capture_id) {
            let url = read_url(&stored(id)?)?;
            *part = serde_json::json!({"type":"image"});
            part["url"] = serde_json::Value::String(url);
        }
    }
    Ok(())
}

struct Clipboard;
impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

/// Call on the UI thread only in response to an explicit Paste request.
/// The caller must validate returned paths before adding them to the intended card.
pub unsafe fn paste(hwnd: H) -> Result<Vec<String>> {
    if OpenClipboard(hwnd) == 0 {
        return Err("No se pudo abrir el portapapeles");
    }
    let guard = Clipboard;
    if IsClipboardFormatAvailable(CF_HDROP) != 0 {
        return paths(GetClipboardData(CF_HDROP));
    }
    // Windows can synthesize CF_BITMAP for a clipboard DIB.
    let bytes = encode(GetClipboardData(CF_BITMAP))?;
    drop(guard);
    Ok(vec![save(&bytes)?])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[link(name = "gdi32")]
    extern "system" {
        fn CreateBitmap(width: i32, height: i32, planes: u32, bpp: u32, bits: *const u8) -> H;
    }

    #[test]
    fn synthetic_bitmap_encodes_png_in_memory() {
        let pixels: [u8; 8] = [0, 0, 255, 255, 0, 255, 0, 255];
        unsafe {
            let bitmap = CreateBitmap(2, 1, 1, 32, pixels.as_ptr());
            assert_ne!(bitmap, 0);
            let png = encode(bitmap);
            assert_ne!(crate::native::win::DeleteObject(bitmap), 0);
            let png = png.unwrap();
            let base = std::env::temp_dir().join(format!(
                "keep-png-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&base).unwrap();
            let token = save_at(base.clone(), &png).unwrap();
            let path = location(base.clone(), capture_id(&token).unwrap()).unwrap();
            let mut bytes = fs::read(&path).unwrap();
            assert!(!bytes.windows(8).any(|s| s == &png[..8]));
            let url = read_url(&path).unwrap();
            assert!(url.starts_with("data:image/png;base64,iVBOR"));
            assert!(!url.contains(['\0', '\r', '\n']));
            let other = save_at(base.clone(), &png).unwrap();
            let other_path = location(base.clone(), capture_id(&other).unwrap()).unwrap();
            fs::write(&other_path, &bytes).unwrap();
            assert!(read_url(&other_path).is_err());
            fs::remove_file(other_path).unwrap();
            let last = bytes.len() - 1;
            bytes[last] ^= 1;
            fs::write(&path, bytes).unwrap();
            assert!(read_url(&path).is_err());
            fs::remove_file(path).unwrap();
            for part in [
                "CodexKeep/Native/Paste",
                "CodexKeep/Native",
                "CodexKeep",
                "",
            ] {
                fs::remove_dir(base.join(part)).unwrap();
            }
            assert_eq!(&png[12..16], b"IHDR");
            assert_eq!(&png[16..24], &[0, 0, 0, 2, 0, 0, 0, 1]);
        }
    }

    #[test]
    fn missing_bitmap_never_creates_a_file() {
        assert!(unsafe { encode(0) }.is_err());
    }
}
