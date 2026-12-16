//! Only the encrypted desk supports adding an already authenticated Codex home.
//! No credential files are read here. A Reader pins the user and workspace.
use crate::{
    reader::{Reader, Result},
    repo,
    sync::{self, Owner, Profile},
};
use serde_json::{json, Value};
use std::{
    env,
    path::{Path, PathBuf},
};

const INVALID: &str = "Selecciona una carpeta local de perfil de Codex disponible.";
const DUPLICATE: &str = "Ese directorio de perfil ya está en uso.";
const BUSY: &str = "Revisa los envíos pendientes antes de cambiar las cuentas.";

pub enum Change {
    Add(PathBuf, Owner),
    Remove(usize),
}

// Reader inherits CODEX_HOME for the default desktop. Resolve it only for
// comparison, never replace None in the saved profile or in the URI guard.
fn effective(home: Option<&Path>) -> Option<PathBuf> {
    match home {
        Some(path) => Some(path.to_owned()),
        None => match env::var_os("CODEX_HOME") {
            Some(value) => Some(PathBuf::from(value)),
            None => Some(PathBuf::from(env::var_os("USERPROFILE")?).join(".codex")),
        },
    }
}

fn directory(path: &Path) -> Option<String> {
    let local = repo::local_dir(path)?;
    local.canonicalize().ok()?.to_str().map(str::to_lowercase)
}

// Called again before each connection. A disconnected neighbor must not
// block a healthy profile. Never substitute a default for an unavailable home.
pub fn check_home(home: Option<&Path>, homes: &[Option<PathBuf>]) -> Result<()> {
    let target = effective(home).ok_or(INVALID)?;
    let key = directory(&target).ok_or(INVALID)?;
    let mut found = false;
    for other in homes {
        if other.as_deref() == home && !found {
            found = true;
            continue;
        }
        if effective(other.as_deref())
            .and_then(|p| directory(&p))
            .as_ref()
            == Some(&key)
        {
            return Err(DUPLICATE);
        }
    }
    if !found {
        return Err(INVALID);
    }
    Ok(())
}

fn candidate(home: &Path, profiles: &[Profile]) -> Result<()> {
    if profiles.len() >= sync::MAX_VISIBLE {
        return Err("Ya hay seis cuentas.");
    }
    if home.to_str().is_none() {
        return Err(INVALID);
    }
    let mut homes: Vec<_> = profiles.iter().map(|p| p.home.clone()).collect();
    homes.push(Some(home.to_owned()));
    check_home(Some(home), &homes)
}

fn distinct(owner: &Owner, profiles: &[Profile]) -> Result<()> {
    if owner.0.trim().is_empty() || owner.1.trim().is_empty() {
        return Err("No se pudo verificar la cuenta.");
    }
    if profiles.iter().any(|p| p.owner.as_ref() == Some(owner)) {
        return Err("Ya existe esa cuenta en este espacio de trabajo.");
    }
    Ok(())
}

fn pinned(profiles: &[Profile], mut read: impl FnMut() -> Result<Owner>) -> Result<Owner> {
    let owner = read()?;
    distinct(&owner, profiles)?;
    if read()? != owner {
        return Err("Cambió la cuenta o el espacio de trabajo.");
    }
    Ok(owner)
}

pub fn verify(exe: &Path, home: &Path, existing: &Value) -> Result<Owner> {
    let profiles = sync::desk_profiles(existing)?;
    candidate(home, &profiles)?;
    let mut reader = Reader::profile(exe, Some(home))?;
    pinned(&profiles, || reader.identity())
}

// Called on the latest workspace, not the snapshot sent for verification.
// Removing a profile without routes never renumbers a slot in order/hidden.
// Historical drafts stay keyed by (user, workspace, thread) for later reuse.
pub fn edit(data: &Value, change: Change) -> Result<Value> {
    let profiles = sync::desk_profiles(&data["profiles"])?;
    let state = data["state"]
        .as_object()
        .ok_or("Estado de cuentas no válido")?;
    if state.values().any(|v| {
        !v["pending"].is_null()
            || !v["queued"].is_null()
            || v["queuedFiles"].as_array().is_some_and(|a| !a.is_empty())
    }) {
        return Err(BUSY);
    }
    let mut next = data.clone();
    let rows = next["profiles"]
        .as_array_mut()
        .ok_or("Lista de cuentas no válida")?;
    match change {
        Change::Add(home, owner) => {
            candidate(&home, &profiles)?;
            distinct(&owner, &profiles)?;
            rows.push(
                json!({"home":home,"userId":owner.0,"chatgptAccountId":owner.1,"threads":[]}),
            );
        }
        Change::Remove(index) => {
            let profile = profiles.get(index).ok_or("Cuenta no disponible")?;
            if profiles.len() == 1 {
                return Err("Debe quedar al menos una cuenta.");
            }
            if !profile.ids.is_empty() {
                return Err("La cuenta conserva chats visibles o retirados.");
            }
            rows.remove(index);
        }
    }
    sync::desk_profiles(&next["profiles"])?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn owner(user: &str) -> Owner {
        (user.into(), "team".into())
    }
    fn fixture() -> Value {
        json!({"version":1,"profiles":[{"userId":"A","chatgptAccountId":"team","threads":[]}],"state":{"old":{"draft":"keep"}},"shortcut":2,"hidden":[],"order":[]})
    }
    #[test]
    fn identity_must_be_stable_and_distinct() {
        let p = sync::desk_profiles(&fixture()["profiles"]).unwrap();
        let mut answers = [owner("B"), owner("C")].into_iter();
        assert!(pinned(&p, || Ok(answers.next().unwrap())).is_err());
        assert!(pinned(&p, || Ok(owner("A"))).is_err());
        assert!(pinned(&p, || Err("offline")).is_err());
        assert_eq!(pinned(&p, || Ok(owner("B"))), Ok(owner("B")));
    }
    #[test]
    fn edits_only_change_profiles_and_preserve_private_state() {
        let data = fixture();
        let home = env::temp_dir();
        let added = edit(&data, Change::Add(home.clone(), owner("B"))).unwrap();
        assert_eq!(added["profiles"][1]["threads"], json!([]));
        assert!(added["profiles"][0]["home"].is_null());
        assert_eq!(added["state"], data["state"]);
        assert!(edit(&added, Change::Add(home, owner("C"))).is_err());
        assert!(edit(&data, Change::Add(env::temp_dir(), owner("A"))).is_err());
        assert!(edit(&data, Change::Remove(0)).is_err());
        assert!(edit(&added, Change::Remove(2)).is_err());
        assert_eq!(edit(&added, Change::Remove(1)).unwrap(), data);
        let mut busy = added.clone();
        busy["state"]["old"]["pending"] = json!({"hold":true});
        assert_eq!(edit(&busy, Change::Remove(1)), Err(BUSY));
        busy["state"]["old"] = json!({"queued":"","queuedFiles":["private"]});
        assert_eq!(edit(&busy, Change::Remove(1)), Err(BUSY));
        let mut hidden = added;
        hidden["profiles"][1]["threads"] = json!(["aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"]);
        hidden["order"] = json!([0]);
        hidden["hidden"] = json!([[0, 0]]);
        assert!(edit(&hidden, Change::Remove(1)).is_err());
        let removed = edit(&hidden, Change::Remove(0)).unwrap();
        assert_eq!(removed["profiles"][0], hidden["profiles"][1]);
        assert_eq!(removed["hidden"], hidden["hidden"]);
        assert_eq!(removed["order"], hidden["order"]);
    }
    #[test]
    fn missing_neighbor_does_not_redirect_or_block_healthy_profile() {
        let local = env::temp_dir();
        let missing = local.join(format!("CodexKeep-missing-{}", std::process::id()));
        let homes = [Some(local.clone()), Some(missing.clone())];
        assert!(check_home(Some(&missing), &homes).is_err());
        assert!(check_home(Some(&local), &homes).is_ok());
        let duplicate = [Some(local.clone()), Some(local.join("."))];
        assert_eq!(check_home(Some(&local), &duplicate), Err(DUPLICATE));
        for invalid in [r"relative", r"\\server\share", r"\\?\C:\device"] {
            assert!(check_home(Some(Path::new(invalid)), &[Some(invalid.into())]).is_err());
        }
    }
}
