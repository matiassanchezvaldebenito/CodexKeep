//! One command per popup. Only the caller may commit a change to the card.
use crate::{native::win::H, reader::Result};
use std::path::PathBuf;

const ADD: i32 = 1;
const AUTO: i32 = 2;
const CANCEL: i32 = 3;
const REMOVE: i32 = 4;
const MENU_ERROR: &str = "No se pudo abrir el menú de repositorios.";

#[link(name = "user32")]
extern "system" {
    fn CreatePopupMenu() -> H;
    fn AppendMenuW(menu: H, flags: u32, id: H, text: *const u16) -> i32;
    fn DestroyMenu(menu: H) -> i32;
    fn GetCursorPos(point: &mut [i32; 2]) -> i32;
    fn TrackPopupMenu(menu: H, flags: u32, x: i32, y: i32, reserved: i32, owner: H, rect: H)
        -> i32;
}

struct Menu(H);
impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.0);
        }
    }
}

fn label(text: &str) -> Vec<u16> {
    text.replace('&', "&&")
        .replace(char::is_control, " ")
        .encode_utf16()
        .chain([0])
        .collect()
}

impl Menu {
    unsafe fn append(&self, id: i32, flags: u32, text: &str) -> Result<()> {
        if AppendMenuW(self.0, flags, id as H, label(text).as_ptr()) == 0 {
            return Err(MENU_ERROR);
        }
        Ok(())
    }

    unsafe fn show(hwnd: H, folders: &[String]) -> Result<i32> {
        let mut point = [0; 2];
        if GetCursorPos(&mut point) == 0 {
            return Err(MENU_ERROR);
        }
        let h = CreatePopupMenu();
        if h == 0 {
            return Err(MENU_ERROR);
        }
        let menu = Menu(h);
        menu.append(ADD, 0, "Añadir carpeta…")?;
        for (i, path) in folders.iter().enumerate() {
            menu.append(REMOVE + i as i32, 0, &format!("Quitar {path}"))?;
        }
        const MF_CHECKED: u32 = 8;
        let check = if folders.is_empty() { MF_CHECKED } else { 0 };
        menu.append(AUTO, check, "Detección automática")?;
        menu.append(CANCEL, 0, "Cancelar")?;
        // TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON. No second WM_COMMAND.
        Ok(TrackPopupMenu(h, 0x182, point[0], point[1], 0, hwnd, 0))
    }
}

fn apply(
    mut folders: Vec<String>,
    command: i32,
    choose: impl FnOnce() -> Result<Option<PathBuf>>,
) -> Result<Option<Vec<String>>> {
    match command {
        ADD => {
            let Some(folder) = choose()? else {
                return Ok(None);
            };
            let path = folder
                .into_os_string()
                .into_string()
                .map_err(|_| "Ruta de carpeta no válida.")?;
            folders.push(path);
        }
        AUTO if !folders.is_empty() => folders.clear(),
        id if id >= REMOVE && ((id - REMOVE) as usize) < folders.len() => {
            folders.remove((id - REMOVE) as usize);
        }
        _ => return Ok(None),
    }
    Ok(Some(folders))
}

/// Both native dialogs pump messages. Recheck the card before saving the result.
pub unsafe fn edit(hwnd: H, folders: Vec<String>) -> Result<Option<Vec<String>>> {
    let command = Menu::show(hwnd, &folders)?;
    apply(folders, command, || crate::folder::choose(hwnd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_command_preserves_other_paths_and_can_restore_auto() {
        let a = r"C:\A & B";
        let b = r"D:\Diseño";
        let paths = vec![a.to_owned(), b.to_owned()];
        let no_picker = || -> Result<Option<PathBuf>> { panic!("unexpected picker") };
        for cmd in [0, CANCEL, REMOVE + 2] {
            assert_eq!(apply(paths.clone(), cmd, no_picker), Ok(None));
        }
        let first = apply(paths.clone(), REMOVE + 1, no_picker)
            .unwrap()
            .unwrap();
        assert_eq!(first, [a]);
        assert_eq!(
            apply(first, ADD, || Ok(Some(b.into()))),
            Ok(Some(paths.clone()))
        );
        assert_eq!(apply(paths.clone(), ADD, || Ok(None)), Ok(None));
        assert_eq!(apply(paths.clone(), ADD, || Err("error")), Err("error"));
        assert_eq!(apply(paths, AUTO, no_picker), Ok(Some(vec![])));
        assert_eq!(apply(vec![], AUTO, no_picker), Ok(None));
    }

    #[test]
    fn paths_cannot_define_accelerators_or_truncate_the_label() {
        let text = String::from_utf16(&label("A&B\tC\0D")).unwrap();
        assert_eq!(text, "A&&B C D\0");
    }
}
