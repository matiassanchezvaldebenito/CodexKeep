//! A profile owns one reader and a pinned (user, workspace) identity.
//! Only a verified batch may update the UI. Never route by pane position.
use crate::{
    limits,
    reader::{Reader, Result},
    Messages,
};
use serde_json::Value;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
pub type Owner = (String, String);
pub struct Profile {
    pub home: Option<PathBuf>,
    pub ids: Vec<String>,
    pub owner: Option<Owner>,
}
pub const MAX_VISIBLE: usize = 6;
pub const MAX_HIDDEN: usize = 20;
pub fn validate(profiles: &[Profile]) -> Result<()> {
    validate_routes(profiles, false)
}
// Only the encrypted Desk may have empty profiles and hidden routes.
// Desk validates the visible/removed split against its ordered undo stack.
pub fn validate_desk(profiles: &[Profile]) -> Result<()> {
    validate_routes(profiles, true)
}
fn validate_routes(profiles: &[Profile], desk: bool) -> Result<()> {
    if !(1..=MAX_VISIBLE).contains(&profiles.len()) {
        return Err("cantidad de perfiles");
    }
    let mut homes = HashSet::new();
    let mut owners = HashSet::new();
    let mut n = 0;
    for p in profiles {
        if (desk || profiles.len() > 1) && p.owner.is_none() {
            return Err("perfiles sin identificar");
        }
        // An unavailable saved directory must not prevent opening the other
        // accounts. The worker checks live paths and aliases on every connect.
        let home = match &p.home {
            Some(h) if h.is_absolute() => {
                if desk {
                    Some(
                        h.components()
                            .collect::<PathBuf>()
                            .to_str()
                            .ok_or("directorio")?
                            .to_lowercase(),
                    )
                } else if h.is_dir() {
                    Some(
                        h.canonicalize()
                            .map_err(|_| "directorio")?
                            .to_string_lossy()
                            .to_lowercase(),
                    )
                } else {
                    return Err("directorio de cuenta no disponible");
                }
            }
            None if desk || profiles.len() == 1 => None,
            _ => return Err("directorio de cuenta no válido"),
        };
        if !homes.insert(home) {
            return Err("directorios de cuenta no aislados");
        }
        if let Some(o) = &p.owner {
            if o.0.trim().is_empty() || o.1.trim().is_empty() || !owners.insert(o) {
                return Err("cuenta no válida");
            }
        }
        let mut ids = HashSet::new();
        if !desk && p.ids.is_empty() {
            return Err("perfil sin hilos");
        }
        for id in &p.ids {
            if id.len() != 36
                || !id.bytes().enumerate().all(|(i, b)| {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit()
                    }
                })
                || !ids.insert(id.to_ascii_lowercase())
            {
                return Err("hilo inválido");
            }
            n += 1;
        }
    }
    let max = if desk {
        MAX_VISIBLE + MAX_HIDDEN
    } else {
        MAX_VISIBLE
    };
    if n > max {
        return Err("cantidad de cuadros");
    }
    Ok(())
}
pub fn profiles(path: &Path) -> Result<Vec<Profile>> {
    let data: Value = serde_json::from_slice(&std::fs::read(path).map_err(|_| "perfiles")?)
        .map_err(|_| "formato de perfiles")?;
    parse_profiles(&data)
}
pub fn parse_profiles(data: &Value) -> Result<Vec<Profile>> {
    parse(data, false)
}
pub fn desk_profiles(data: &Value) -> Result<Vec<Profile>> {
    parse(data, true)
}
fn parse(data: &Value, desk: bool) -> Result<Vec<Profile>> {
    let mut out = Vec::new();
    for item in data.as_array().ok_or("lista de perfiles")? {
        let string = |k: &str| {
            item[k]
                .as_str()
                .map(str::to_owned)
                .ok_or("perfil incompleto")
        };
        out.push(Profile {
            home: if item["home"].is_null() {
                None
            } else {
                Some(PathBuf::from(string("home")?))
            },
            owner: Some((string("userId")?, string("chatgptAccountId")?)),
            ids: serde_json::from_value(item["threads"].clone()).map_err(|_| "hilos")?,
        });
    }
    validate_routes(&out, desk)?;
    Ok(out)
}
pub trait Source {
    fn identity(&mut self) -> Result<Owner>;
    fn history(&mut self, id: &str) -> Result<Messages>;
    fn limits(&mut self) -> Result<Value>;
}
impl Source for Reader {
    fn identity(&mut self) -> Result<Owner> {
        Reader::identity(self)
    }
    fn history(&mut self, id: &str) -> Result<Messages> {
        Reader::history(self, id)
    }
    fn limits(&mut self) -> Result<Value> {
        Reader::limits(self)
    }
}
#[derive(Default)]
pub struct Guard {
    pub hidden: HashSet<String>,
    owner: Option<Owner>,
    quota: Option<(Instant, Value)>,
}
#[derive(PartialEq, Clone)]
pub struct Snapshot {
    pub quota: String,
    pub chats: Vec<(String, Messages)>,
}
impl Guard {
    pub fn new(p: &Profile) -> Self {
        Self {
            hidden: HashSet::new(),
            owner: p.owner.clone(),
            quota: None,
        }
    }
    pub fn poll(&mut self, p: &Profile, source: &mut impl Source) -> Result<Snapshot> {
        let before = source.identity()?;
        if self.owner.get_or_insert_with(|| before.clone()) != &before {
            return Err("cuenta distinta");
        }
        let mut chats = vec![];
        for id in &p.ids {
            // Preserve route indices without reading a dismissed conversation.
            let messages = if self.hidden.contains(id) {
                Vec::new()
            } else {
                source.history(id)?
            };
            chats.push((id.clone(), messages));
        }
        let now = Instant::now();
        let fresh = match &self.quota {
            Some((when, v)) if when.elapsed() < Duration::from_secs(60) => (*when, v.clone()),
            _ => (now, source.limits().unwrap_or(Value::Null)),
        };
        if source.identity()? != before {
            return Err("cuenta distinta");
        }
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "reloj")?
            .as_secs() as i64;
        let quota = limits::quota(&fresh.1, seconds);
        self.quota = Some(fresh);
        Ok(Snapshot { chats, quota })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    struct Fake {
        user: &'static str,
        workspace: &'static str,
        swap: bool,
        calls: usize,
    }
    impl Source for Fake {
        fn identity(&mut self) -> Result<Owner> {
            Ok((self.user.into(), self.workspace.into()))
        }
        fn history(&mut self, _: &str) -> Result<Messages> {
            self.calls += 1;
            if self.swap {
                self.workspace = "unexpected"
            }
            Ok(vec![(true, self.user.into())])
        }
        fn limits(&mut self) -> Result<Value> {
            Ok(
                json!({"rateLimits":{"primary":{"usedPercent":self.user.len(),"windowDurationMins":300}}}),
            )
        }
    }
    fn fixture(user: &'static str) -> (Profile, Fake) {
        (
            Profile {
                home: None,
                owner: Some((user.into(), "team".into())),
                ids: vec!["aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into()],
            },
            Fake {
                user,
                workspace: "team",
                swap: false,
                calls: 0,
            },
        )
    }
    #[test]
    fn hidden_threads_keep_their_slot_without_reading_history() {
        let (p, mut f) = fixture("first");
        let mut g = Guard::new(&p);
        g.hidden.insert(p.ids[0].clone());
        assert!(g.poll(&p, &mut f).unwrap().chats[0].1.is_empty());
        assert_eq!(f.calls, 0);
        g.hidden.clear();
        assert!(!g.poll(&p, &mut f).unwrap().chats[0].1.is_empty());
        assert_eq!(f.calls, 1);
    }
    #[test]
    fn isolated_same_thread() {
        let (a, mut aa) = fixture("first");
        let (b, mut bb) = fixture("second");
        let mut ga = Guard::new(&a);
        let mut gb = Guard::new(&b);
        let va = ga.poll(&a, &mut aa).unwrap();
        let vb = gb.poll(&b, &mut bb).unwrap();
        assert_ne!(va.quota, vb.quota);
        assert_ne!(va.chats, vb.chats);
        assert!(ga.poll(&a, &mut bb).is_err());
        assert_eq!(bb.calls, 1);
        assert!(ga.poll(&a, &mut aa).unwrap() == va)
    }
    #[test]
    fn changed_workspace_discards_batch() {
        let (p, mut f) = fixture("first");
        let mut g = Guard::new(&p);
        f.swap = true;
        assert!(g.poll(&p, &mut f).is_err());
        assert!(g.quota.is_none());
        assert!(g.poll(&p, &mut f).is_err());
        assert_eq!(f.calls, 1)
    }
    #[test]
    fn refuse_overlapping_profiles() {
        let (mut a, _) = fixture("first");
        let (mut b, _) = fixture("second");
        a.home = Some(std::env::current_dir().unwrap());
        b.home = a.home.clone();
        assert!(validate(&[a, b]).is_err());
    }
    #[test]
    fn encrypted_desk_limits_do_not_relax_import_or_watch() {
        let (mut p, _) = fixture("first");
        p.ids.clear();
        assert!(validate_desk(std::slice::from_ref(&p)).is_ok());
        assert!(validate(std::slice::from_ref(&p)).is_err());
        assert!(validate_desk(&[]).is_err());
        let config = json!([{"userId":"A","chatgptAccountId":"B","threads":[]}]);
        assert!(desk_profiles(&config).is_ok());
        assert!(parse_profiles(&config).is_err());
        for i in 0..27 {
            p.ids.push(format!("aaaaaaaa-aaaa-aaaa-aaaa-{i:012x}"));
            assert_eq!(validate(std::slice::from_ref(&p)).is_ok(), i < 6);
            assert_eq!(validate_desk(std::slice::from_ref(&p)).is_ok(), i < 26);
        }
        p.ids.clear();
        p.owner = None;
        assert!(validate_desk(&[p]).is_err());
    }
    #[test]
    fn only_saved_desks_allow_default_alongside_offline_profile() {
        let mut data = json!([
            {"userId":"A","chatgptAccountId":"team","threads":["aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"]},
            {"userId":"B","chatgptAccountId":"team","threads":["bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"]}
        ]);
        assert!(desk_profiles(&data).is_err());
        data[1]["home"] = json!(std::env::temp_dir());
        assert!(desk_profiles(&data).is_ok());
        assert!(parse_profiles(&data).is_err());
        data[1]["home"] = json!(std::env::temp_dir().join("CodexKeep-missing-test"));
        assert!(desk_profiles(&data).is_ok());
        data[1]["home"] = json!("relative");
        assert!(desk_profiles(&data).is_err());
    }
    #[test]
    fn duplicate_in_one_profile() {
        let (mut p, _) = fixture("first");
        p.ids.push(p.ids[0].to_uppercase());
        assert!(validate(&[p]).is_err())
    }
}
