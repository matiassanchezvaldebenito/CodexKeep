//! Only local images are sent as image input. Documents remain path references.
use crate::{reader::Result, repo};
use serde_json::{json, Value};
use std::{os::windows::fs::MetadataExt, path::Path};

pub fn validate(paths: &[String]) -> Result<()> {
    let mut budget = 64 * 1024 * 1024u64;
    for raw in paths {
        if let Some(id) = crate::clipboard_files::capture_id(raw) {
            let path = crate::clipboard_files::stored(id)?;
            let bytes = path
                .symlink_metadata()
                .map_err(|_| "Captura no disponible")?
                .len();
            budget = budget
                .checked_sub(bytes)
                .ok_or("Las capturas cifradas superan 64 MiB. Quita una antes de enviar.")?;
            continue;
        }
        let path = Path::new(raw);
        let invalid = "El adjunto no está disponible. Revisa las rutas locales antes de enviar.";
        let parent = path.parent().and_then(repo::local_dir).ok_or(invalid)?;
        let file = path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| repo::safe_name(s))
            .ok_or(invalid)?;
        let normalized = parent.join(file);
        if raw.ends_with(['/', '\\'])
            || normalized != path
            || !normalized
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.file_attributes() & 0x400 == 0)
        {
            return Err(invalid);
        }
    }
    Ok(())
}

pub fn input(text: &str, paths: &[String]) -> Value {
    let mut body = text.to_owned();
    let mut items = Vec::new();
    for path in paths {
        let extension = Path::new(path)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if crate::clipboard_files::capture_id(path).is_some()
            || matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif")
        {
            items.push(json!({"type":"localImage","path":path}));
        } else {
            body.push_str("\r\nArchivo local adjunto: ");
            body.push_str(path);
        }
    }
    if !body.is_empty() {
        items.insert(0, json!({"type":"text","text":body}));
    }
    Value::Array(items)
}

pub fn names(files: &[String]) -> String {
    let mut seen = std::collections::HashMap::new();
    let names = files
        .iter()
        .map(|path| {
            let name = match crate::clipboard_files::capture_id(path) {
                Some(id) => format!("captura-{}.png", &id[..8]),
                None => Path::new(path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(path)
                    .to_owned(),
            };
            *seen.entry(name.to_lowercase()).or_insert(0) += 1;
            name
        })
        .collect::<Vec<_>>();
    names
        .into_iter()
        .zip(files)
        .map(|(name, path)| {
            if seen[&name.to_lowercase()] > 1 {
                path.clone()
            } else {
                name
            }
        })
        .collect::<Vec<_>>()
        .join("|")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn documents_are_references_images_retain_order() {
        let paths = [
            r"C:\demo\uno.JPEG".into(),
            r"C:\demo\nota.md".into(),
            r"C:\demo\dos.png".into(),
        ];
        assert_eq!(names(&paths), "uno.JPEG|nota.md|dos.png");
        assert_eq!(
            input("texto", &paths),
            json!([
                {"type":"text","text":"texto\r\nArchivo local adjunto: C:\\demo\\nota.md"},
                {"type":"localImage","path":paths[0]},
                {"type":"localImage","path":paths[2]}
            ])
        );
        assert_eq!(input("", &paths[..1]).as_array().unwrap().len(), 1);
        assert!(validate(&[]).is_ok());
        let same = [r"C:\a\x.txt".into(), r"C:\b\x.txt".into()];
        assert_eq!(names(&same), same.join("|"));
        assert!(validate(&["keep-paste:../abc".into()]).is_err());
    }
    #[test]
    fn cannot_attach_a_directory_or_invalid_target() {
        for name in [
            r"\\server\share\file",
            r"relative.txt",
            r"C:\NUL.txt",
            r"C:\demo\file:stream",
            r"C:\",
        ] {
            assert!(validate(&[name.into()]).is_err());
        }
        assert!(validate(&[std::env::temp_dir().display().to_string()]).is_err());
    }
}
