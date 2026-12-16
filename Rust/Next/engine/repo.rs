//! Local checkout hints only. No Git process, config, remotes or object reads.
//! Skip network paths, junctions, symlinks, bare repositories and custom gitdirs.
//! The detached label is a display prefix, not a uniqueness check against objects.
use std::{
    fs::{self, OpenOptions},
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf, Prefix},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Branch {
    /// Case-folded checkout path for comparisons, never the shared Git directory.
    pub root: String,
    pub name: String,
    pub branch: String,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetDriveTypeW(root: *const u16) -> u32;
}

pub(crate) fn safe_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name
            .chars()
            .any(|c| c.is_control() || r#"<>:"|?*"#.contains(c))
    {
        return false;
    }
    // Windows also recognizes device names with extensions and superscript digits.
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    !["LPT", "COM"].iter().any(|prefix| {
        stem.strip_prefix(*prefix)
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    })
}

// Check each ancestor before traversing it. In particular do not canonicalize
// an unchecked path: that can follow a local junction onto a network share.
pub(crate) fn local_dir(path: &Path) -> Option<PathBuf> {
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return None;
    };
    if parts.next()? != Component::RootDir {
        return None;
    }
    let root = [letter as u16, 58, 92, 0];
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6) {
        return None;
    }
    let mut dir = PathBuf::from(format!("{}:\\", letter as char));
    for part in parts {
        let Component::Normal(s) = part else {
            return None;
        };
        if !safe_name(s.to_str()?) {
            return None;
        }
        dir.push(s);
        let info = dir.symlink_metadata().ok()?;
        if !info.is_dir() || info.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    Some(dir)
}

fn line(path: &Path) -> Option<String> {
    const LIMIT: u64 = 4096;
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let regular =
        |m: fs::Metadata| m.is_file() && m.file_attributes() & 0x400 == 0 && m.len() <= LIMIT;
    if !regular(path.symlink_metadata().ok()?) {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    if !regular(file.metadata().ok()?) {
        return None;
    }
    let mut text = String::new();
    if file.take(LIMIT + 1).read_to_string(&mut text).ok()? as u64 > LIMIT {
        return None;
    }
    if text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    (!text.chars().any(char::is_control)).then_some(text)
}

fn gitdir(root: &Path, marker: &Path) -> Option<PathBuf> {
    let raw = line(marker)?;
    let target = Path::new(raw.strip_prefix("gitdir: ")?);
    let dir = if target.is_absolute() {
        target.to_owned()
    } else {
        // A submodule commonly points back to ../.git/modules/<name>.
        let mut dir = root.to_owned();
        for part in target.components() {
            match part {
                Component::Normal(name) if safe_name(name.to_str()?) => dir.push(name),
                Component::CurDir => {}
                Component::ParentDir if dir.pop() => {}
                _ => return None,
            }
        }
        dir
    };
    let names: Vec<_> = dir.components().map(|c| c.as_os_str()).collect();
    let marker = names
        .iter()
        .rposition(|n| n.to_str().is_some_and(|s| s.eq_ignore_ascii_case(".git")))?;
    match &names[marker + 1..] {
        [kind, _]
            if kind
                .to_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("worktrees")) => {}
        [kind, _, ..]
            if kind
                .to_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("modules")) => {}
        _ => return None,
    }
    local_dir(&dir)
}

fn label(head: &str) -> Option<String> {
    if matches!(head.len(), 40 | 64) && head.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(format!("Sin rama · {}", &head[..7]));
    }
    let name = head.strip_prefix("ref: refs/heads/")?;
    if name.ends_with('.')
        || name.contains("..")
        || name.contains("@{")
        || name
            .chars()
            .any(|c| c.is_control() || " ~^:?*[\\".contains(c))
        || name
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.') || part.ends_with(".lock"))
    {
        return None;
    }
    Some(name.to_owned())
}

pub fn inspect(folder: &str) -> Option<Branch> {
    let dir = local_dir(Path::new(folder))?;
    for root in dir.ancestors() {
        let marker = root.join(".git");
        let info = match marker.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(m) if m.file_attributes() & 0x400 == 0 => m,
            _ => return None,
        };
        // An invalid inner checkout never inherits its parent's branch.
        let metadata = if info.is_dir() {
            marker
        } else {
            gitdir(root, &marker)?
        };
        let branch = label(&line(&metadata.join("HEAD"))?)?;
        let canonical = root.canonicalize().ok()?;
        let path = canonical.to_str()?.strip_prefix(r"\\?\")?;
        if !matches!(Path::new(path).components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        {
            return None;
        }
        return Some(Branch {
            root: path.to_lowercase(),
            name: canonical
                .file_name()
                .map_or(Some(path), |name| name.to_str())?
                .to_owned(),
            branch,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_identity_and_local_gitfiles() {
        let tmp = std::env::temp_dir().join(format!(
            "keep-repo-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&tmp).unwrap();
        let primary = tmp.join("main");
        let linked = tmp.join("linked");
        let sub = primary.join("sub");
        let nested = primary.join("src");
        for dir in [
            "main/.git/worktrees/w",
            "main/.git/modules/sub",
            "main/sub",
            "main/src",
            "linked",
        ] {
            fs::create_dir_all(tmp.join(dir)).unwrap();
        }
        // No objects or refs exist yet.
        fs::write(
            primary.join(".git/HEAD"),
            "ref: refs/heads/feature/inicial\r\n",
        )
        .unwrap();
        let entry = inspect(primary.to_str().unwrap()).unwrap();
        assert_eq!(entry.branch, "feature/inicial");
        assert_eq!(entry.name, "main");
        assert_eq!(inspect(nested.to_str().unwrap()), Some(entry.clone()));

        let target = primary.join(".git/worktrees/w");
        fs::write(target.join("HEAD"), "abcd1234".repeat(5)).unwrap();
        fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", target.display()),
        )
        .unwrap();
        let other = inspect(linked.to_str().unwrap()).unwrap();
        assert_ne!(entry.root, other.root);
        assert_eq!(other.branch, "Sin rama · abcd123");

        fs::write(
            primary.join(".git/modules/sub/HEAD"),
            "ref: refs/heads/topic\n",
        )
        .unwrap();
        fs::write(sub.join(".git"), "gitdir: ../.git/modules/sub\n").unwrap();
        assert_eq!(inspect(sub.to_str().unwrap()).unwrap().branch, "topic");

        for bad in [
            r"gitdir: \\server\share\.git\worktrees\w",
            r"gitdir: \\.\C:\.git\worktrees\w",
            r"gitdir: C:relative\.git\worktrees\w",
            "gitdir: ../.git",
            "gitdir: ../.git/modules/sub:stream",
            "gitdir: ../.git/worktrees/w\nignored",
        ] {
            fs::write(sub.join(".git"), bad).unwrap();
            assert_eq!(inspect(sub.to_str().unwrap()), None);
        }
        fs::write(
            primary.join(".git/HEAD"),
            format!("ref: refs/heads/{}", "a".repeat(4096)),
        )
        .unwrap();
        assert_eq!(inspect(primary.to_str().unwrap()), None);

        for file in [
            "main/.git/HEAD",
            "main/.git/worktrees/w/HEAD",
            "main/.git/modules/sub/HEAD",
            "main/sub/.git",
            "linked/.git",
        ] {
            fs::remove_file(tmp.join(file)).unwrap();
        }
        for dir in [
            "main/.git/worktrees/w",
            "main/.git/worktrees",
            "main/.git/modules/sub",
            "main/.git/modules",
            "main/.git",
            "main/sub",
            "main/src",
            "main",
            "linked",
        ] {
            fs::remove_dir(tmp.join(dir)).unwrap();
        }
        fs::remove_dir(tmp).unwrap();
    }

    #[test]
    fn rejects_device_paths_and_malformed_refs() {
        for unsafe_path in [
            r"\\server\share",
            r"\\?\C:\repo",
            r"\\.\pipe\example",
            r"C:repo",
            r"C:\NUL.txt",
            r"C:\aux",
            r"C:\x:stream",
        ] {
            assert!(inspect(unsafe_path).is_none());
        }
        for invalid in [
            "",
            "ref: refs/tags/tag",
            "ref: refs/heads/",
            "ref: refs/heads/../topic",
            "ref: refs/heads/a\nb",
            "abcd123",
        ] {
            assert_eq!(label(invalid), None);
        }
        assert_eq!(label(&"b".repeat(64)).unwrap(), "Sin rama · bbbbbbb");
    }
}
