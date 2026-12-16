//! Create a durable empty thread without submitting a turn.
use crate::{
    catalog::Chat,
    reader::{Reader, Result},
    sync::{self, Owner, Profile},
};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};

trait Rpc {
    fn owner(&mut self) -> Result<Owner>;
    fn request(&mut self, method: &str, params: Value) -> Result<Value>;
}

impl Rpc for Reader {
    fn owner(&mut self) -> Result<Owner> {
        self.identity()
    }
    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.creation_call(method, params)
    }
}

fn title(folder: &Path) -> Result<String> {
    let leaf = folder
        .file_name()
        .unwrap_or(folder.as_os_str())
        .to_str()
        .ok_or("Carpeta no válida")?;
    let mut units = 0;
    Ok(format!("Nuevo chat · {leaf}")
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 100
        })
        .collect())
}

// An acknowledgement can precede the actual release of the writer.
fn release(rpc: &mut impl Rpc, id: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    rpc.request("thread/unsubscribe", json!({"threadId":id}))?;
    let error = "No se confirmó la liberación del chat";
    while Instant::now() < deadline {
        let page = rpc.request("thread/loaded/list", json!({"limit":100}))?;
        let loaded = page["data"].as_array().ok_or(error)?;
        if !page["nextCursor"].is_null() || loaded.iter().any(|v| !v.is_string()) {
            return Err(error);
        }
        if !loaded
            .iter()
            .any(|v| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(id)))
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Err(error)
}

fn same_folder(thread: &Value, canonical: &Path) -> bool {
    thread["parentThreadId"].is_null()
        && thread["attachedToThreadId"].is_null()
        && thread["cwd"].as_str().map(Path::new).is_some_and(|p| {
            p.is_absolute() && p.canonicalize().is_ok_and(|path| path == canonical)
        })
}

pub fn create(rpc: &mut Reader, profile: &Profile, folder: &Path) -> Result<Chat> {
    create_with(rpc, profile, folder)
}

fn create_with(rpc: &mut impl Rpc, profile: &Profile, folder: &Path) -> Result<Chat> {
    let missing = "Selecciona una carpeta existente";
    if !folder.is_absolute() || !folder.is_dir() {
        return Err(missing);
    }
    let canonical = folder.canonicalize().map_err(|_| missing)?;
    let cwd = folder.to_str().ok_or(missing)?;
    let name = title(folder)?;
    let expected = profile.owner.as_ref().ok_or("Perfil sin identificar")?;
    let check = |actual: Owner| {
        if &actual == expected {
            Ok(())
        } else {
            Err("Cambió la cuenta o el espacio de trabajo")
        }
    };
    check(rpc.owner()?)?;
    let start = rpc.request("thread/start", json!({"cwd":cwd,"ephemeral":false}))?;
    let thread = &start["thread"];
    let invalid = "Codex no confirmó el nuevo chat";
    let id = thread["id"].as_str().ok_or(invalid)?;
    // Apply the same ID rules as the picker before using it in another RPC.
    sync::validate(&[Profile {
        home: None,
        owner: Some(expected.clone()),
        ids: vec![id.into()],
    }])?;
    if profile
        .ids
        .iter()
        .any(|known| known.eq_ignore_ascii_case(id))
    {
        return Err(invalid);
    }
    let named = (|| {
        check(rpc.owner()?)?;
        if !same_folder(thread, &canonical)
            || ["name", "preview"].iter().any(|key| {
                let value = &thread[*key];
                !value.is_null() && value.as_str() != Some("")
            })
            || !thread["turns"].as_array().is_some_and(Vec::is_empty)
            || thread["ephemeral"] == true
        {
            return Err(invalid);
        }
        rpc.request("thread/name/set", json!({"threadId":id,"name":name}))
    })();
    // Once a fresh ID is known, release it even if naming failed. Neither
    // write may be retried after an ambiguous response.
    release(rpc, id)?;
    named?;
    let read = rpc.request("thread/read", json!({"threadId":id,"includeTurns":false}))?;
    check(rpc.owner()?)?;
    let saved = &read["thread"];
    if saved["id"] != id || !same_folder(saved, &canonical) || saved["name"] != name {
        return Err(invalid);
    }
    Ok(Chat {
        id: id.into(),
        title: name,
        cwd: cwd.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env, fs,
        time::{SystemTime, UNIX_EPOCH},
    };
    const ID: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";

    struct Fake {
        start: Value,
        calls: Vec<String>,
        checks: usize,
        swap_at: usize,
        fail: &'static str,
        wrong_read: bool,
    }

    impl Rpc for Fake {
        fn owner(&mut self) -> Result<Owner> {
            self.checks += 1;
            let account = if self.checks >= self.swap_at {
                "other"
            } else {
                "test"
            };
            Ok((account.into(), "workspace".into()))
        }
        fn request(&mut self, method: &str, params: Value) -> Result<Value> {
            self.calls.push(method.into());
            if self.fail == method {
                return Err("timeout");
            }
            match method {
                "thread/start" => {
                    assert_eq!(params, json!({"cwd":env::temp_dir(),"ephemeral":false}));
                    Ok(json!({"thread":self.start}))
                }
                "thread/name/set" => {
                    assert_eq!(
                        params,
                        json!({"threadId":ID,"name":title(&env::temp_dir()).unwrap()})
                    );
                    Ok(json!({}))
                }
                "thread/unsubscribe" => {
                    assert_eq!(params, json!({"threadId":ID}));
                    Ok(json!({}))
                }
                "thread/loaded/list" => {
                    assert_eq!(params, json!({"limit":100}));
                    if self.calls.iter().filter(|s| s.as_str() == method).count() == 1 {
                        Ok(json!({"data":[ID]}))
                    } else {
                        Ok(json!({"data":[]}))
                    }
                }
                "thread/read" => {
                    assert_eq!(params, json!({"threadId":ID,"includeTurns":false}));
                    let id = if self.wrong_read { "different" } else { ID };
                    Ok(
                        json!({"thread":{"id":id,"name":title(&env::temp_dir()).unwrap(),"cwd":env::temp_dir()}}),
                    )
                }
                _ => panic!("unexpected call"),
            }
        }
    }

    fn fixture() -> (Fake, Profile) {
        let rpc = Fake {
            start: json!({"id":ID,"cwd":env::temp_dir(),"turns":[]}),
            calls: Vec::new(),
            checks: 0,
            swap_at: usize::MAX,
            fail: "",
            wrong_read: false,
        };
        let profile = Profile {
            home: None,
            owner: Some(("test".into(), "workspace".into())),
            ids: Vec::new(),
        };
        (rpc, profile)
    }

    #[test]
    fn durable_chat_is_released_then_read_without_a_turn() {
        let (mut rpc, p) = fixture();
        let chat = create_with(&mut rpc, &p, &env::temp_dir()).unwrap();
        assert_eq!(chat.id, ID);
        assert_eq!(rpc.checks, 3);
        assert_eq!(
            rpc.calls,
            [
                "thread/start",
                "thread/name/set",
                "thread/unsubscribe",
                "thread/loaded/list",
                "thread/loaded/list",
                "thread/read"
            ]
        );
        let leaf = format!("{}🎯", "x".repeat(86));
        let name = title(Path::new(&leaf)).unwrap();
        assert_eq!(name, format!("Nuevo chat · {}", "x".repeat(86)));
    }

    #[test]
    fn wrong_identity_or_different_read_cannot_return_a_chat() {
        for at in 1..=3 {
            let (mut rpc, p) = fixture();
            rpc.swap_at = at;
            assert!(create_with(&mut rpc, &p, &env::temp_dir()).is_err());
            if at == 1 {
                assert!(rpc.calls.is_empty());
            }
            if at <= 2 {
                assert!(!rpc.calls.iter().any(|s| s == "thread/name/set"));
            }
        }
        let (mut rpc, p) = fixture();
        rpc.wrong_read = true;
        assert!(create_with(&mut rpc, &p, &env::temp_dir()).is_err());
    }

    #[test]
    fn unsafe_targets_are_never_named() {
        for (key, value) in [
            ("id", json!("bad")),
            ("cwd", json!("relative")),
            ("turns", json!([{}])),
            ("turns", json!(null)),
            ("turns", json!("invalid")),
            ("preview", json!(false)),
            ("name", json!(123)),
            ("name", json!("existing")),
        ] {
            let (mut rpc, p) = fixture();
            rpc.start[key] = value;
            assert!(create_with(&mut rpc, &p, &env::temp_dir()).is_err());
            assert!(!rpc.calls.iter().any(|s| s == "thread/name/set"));
        }
        let (mut rpc, mut p) = fixture();
        p.ids.push(ID.to_uppercase());
        assert!(create_with(&mut rpc, &p, Path::new("relative")).is_err());
        assert!(create_with(&mut rpc, &p, &env::temp_dir()).is_err());
        assert_eq!(rpc.calls, ["thread/start"]);
    }

    #[test]
    fn ambiguous_writes_are_not_repeated() {
        for fail in [
            "thread/start",
            "thread/name/set",
            "thread/unsubscribe",
            "thread/loaded/list",
        ] {
            let (mut rpc, p) = fixture();
            rpc.fail = fail;
            assert!(create_with(&mut rpc, &p, &env::temp_dir()).is_err());
            assert_eq!(rpc.calls.iter().filter(|s| s.as_str() == fail).count(), 1);
            if fail == "thread/name/set" {
                assert!(rpc.calls.iter().any(|s| s == "thread/unsubscribe"));
            }
        }
    }

    #[test]
    #[ignore = "creates a persistent empty chat on the signed-in Codex test profile"]
    fn create_empty_test_chat() -> Result<()> {
        if env::var("KEEP_TEST_CREATE").as_deref() != Ok("1") {
            return Err("KEEP_TEST_CREATE=1");
        }
        let exe = env::var_os("KEEP_TEST_CODEX").ok_or("KEEP_TEST_CODEX")?;
        let missing = "Configura KEEP_TEST_HOME con un perfil de ensayo independiente";
        let home = env::var_os("KEEP_TEST_HOME")
            .map(std::path::PathBuf::from)
            .ok_or(missing)?;
        let default = env::var_os("USERPROFILE")
            .map(std::path::PathBuf::from)
            .ok_or(missing)?
            .join(".codex");
        let canonical = home.canonicalize().map_err(|_| missing)?;
        if !home.is_absolute()
            || !home.is_dir()
            || [Some(default), env::var_os("CODEX_HOME").map(Into::into)]
                .into_iter()
                .flatten()
                .filter_map(|p| p.canonicalize().ok())
                .any(|p| {
                    p.to_string_lossy()
                        .eq_ignore_ascii_case(&canonical.to_string_lossy())
                })
        {
            return Err(missing);
        }
        let mut reader = Reader::profile(Path::new(&exe), Some(&home))?;
        let profile = Profile {
            home: Some(home),
            owner: Some(reader.identity()?),
            ids: Vec::new(),
        };
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "clock")?
            .as_nanos();
        let folder =
            env::temp_dir().join(format!("CodexKeep-create-{}-{nonce}", std::process::id()));
        fs::create_dir(&folder).map_err(|_| "test directory")?;
        let chat = create(&mut reader, &profile, &folder)?;
        drop(reader);
        let mut reopened = Reader::profile(Path::new(&exe), profile.home.as_deref())?;
        let saved = crate::catalog::verify(&mut reopened, &profile, &chat.id)?;
        if saved.title != chat.title
            || !reopened.history(&chat.id)?.is_empty()
            || Some(reopened.identity()?) != profile.owner
        {
            return Err("No se confirmó el chat vacío");
        }
        Ok(())
    }
}
