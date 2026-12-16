//! App Server client. Only explicit user submissions may call enqueue.
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{sync_channel, Receiver},
    time::{Duration, Instant},
};

pub type Result<T> = std::result::Result<T, &'static str>;
// One small window per thread. Expand only on an explicit user request.
#[derive(Default, Clone)]
pub struct Windows {
    limits: std::collections::HashMap<String, usize>,
    pub more: std::collections::HashSet<String>,
}
impl Windows {
    fn limit(&self, id: &str) -> usize {
        self.limits.get(id).copied().unwrap_or(4)
    }
    fn record(&mut self, id: &str, page: &Value) {
        if self.limit(id) < 25 && page["nextCursor"].as_str().is_some_and(|s| !s.is_empty()) {
            self.more.insert(id.into());
        } else {
            self.more.remove(id);
        }
    }
    pub fn reset(&mut self, id: &str) {
        self.more.remove(id);
        self.limits.remove(id);
    }
    pub fn expand(&mut self, id: &str) {
        if self.more.remove(id) {
            self.limits.insert(id.into(), (self.limit(id) + 8).min(25));
        }
    }
}
#[test]
fn expand_only_selected_thread_and_profile() {
    let mut windows = Windows::default();
    let other = Windows::default();
    let page = json!({"nextCursor":"cursor"});
    for expected in [12, 20, 25, 25] {
        windows.record("a", &page);
        windows.expand("a");
        windows.expand("a");
        assert_eq!(windows.limit("a"), expected);
        assert_eq!(windows.limit("b"), 4);
        assert_eq!(other.limit("a"), 4);
    }
    windows.record("b", &page);
    windows.record("b", &json!({"nextCursor":null}));
    windows.expand("b");
    assert_eq!(windows.limit("b"), 4);
}
pub struct Reader {
    child: Child,
    stdin: ChildStdin,
    events: Receiver<Value>,
    id: u64,
    pub windows: Windows,
    pub recent: crate::outbox::History,
}
impl Drop for Reader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Reader {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }
    pub fn open(exe: &Path) -> Result<Self> {
        Self::profile(exe, None)
    }
    pub fn profile(exe: &Path, home: Option<&Path>) -> Result<Self> {
        if !exe.is_absolute() || exe.file_name().and_then(|v| v.to_str()) != Some("codex.exe") {
            return Err("ruta de Codex");
        }
        let mut cmd = Command::new(exe);
        if let Some(home) = home {
            if !home.is_absolute() || !home.is_dir() {
                return Err("perfil no disponible");
            }
            cmd.env("CODEX_HOME", home);
        }
        let mut child = cmd
            .args([
                "app-server",
                "--listen",
                "stdio://",
                "-c",
                "thread_unload_delay_secs=0",
            ])
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "inicio de Codex")?;
        let stdout = child.stdout.take().ok_or("stdout")?;
        let stdin = child.stdin.take().ok_or("stdin")?;
        let (tx, events) = sync_channel(8);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    break;
                };
                if v.get("id").is_some() && tx.send(v).is_err() {
                    break;
                }
            }
        });
        let mut r = Self {
            child,
            stdin,
            events,
            id: 0,
            windows: Windows::default(),
            recent: Default::default(),
        };
        r.call("initialize",json!({"clientInfo":{"name":"codex_matrix","title":"CodexKeep","version":"0.1.0"},"capabilities":{"experimentalApi":true}}))?;
        r.write(json!({"method":"initialized"}))?;
        Ok(r)
    }
    fn write(&mut self, v: Value) -> Result<()> {
        writeln!(self.stdin, "{v}")
            .and_then(|_| self.stdin.flush())
            .map_err(|_| "escritura de protocolo")
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        // Move potentially large inline images into the request without cloning them.
        let mut envelope = json!({"id":self.id,"method":method});
        envelope["params"] = params;
        self.write(envelope)?;
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let mut v = self
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| "sin respuesta de Codex")?;
            if v.get("method").is_some() {
                return Err("solicitud inesperada");
            }
            if v["id"].as_u64() != Some(self.id) {
                continue;
            }
            if let Some(error) = v.get("error") {
                return response_error(method, error);
            }
            return v
                .get_mut("result")
                .map(Value::take)
                .ok_or("respuesta incompleta");
        }
    }
    pub fn identity(&mut self) -> Result<(String, String)> {
        let a = self.call("account/read", json!({"refreshToken":false}))?;
        let required = |v: &Value| {
            v.as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or("sesión sin identificar")
        };
        Ok((
            required(&a["userId"])?,
            required(&a["workspaceRouting"]["chatgptAccountId"])?,
        ))
    }
    pub(crate) fn catalog_read(&mut self, method: &str, params: Value) -> Result<Value> {
        match method {
            "thread/list" | "thread/read" => self.call(method, params),
            // Older servers can reject this optional method. Keep title results,
            // but never mask a transport failure or missing identity.
            "project/list" => match self.call(method, params) {
                Err("catálogo de proyectos no disponible") => Ok(json!({"data": []})),
                result => result,
            },
            _ => Err("consulta no permitida"),
        }
    }
    pub(crate) fn withdrawal_call(&mut self, method: &str, params: Value) -> Result<Value> {
        match method {
            "thread/read" | "thread/queue/list" | "thread/queue/delete" | "thread/turns/list" => {
                self.call(method, params)
            }
            _ => Err("operación de cola no permitida"),
        }
    }
    pub(crate) fn creation_call(&mut self, method: &str, params: Value) -> Result<Value> {
        match method {
            "thread/start" | "thread/name/set" | "thread/unsubscribe" | "thread/loaded/list"
            | "thread/read" => self.call(method, params),
            _ => Err("operación de creación no permitida"),
        }
    }
    pub fn same_thread(&mut self, id: &str) -> bool {
        self.call("thread/read", json!({"threadId":id,"includeTurns":false}))
            .is_ok_and(|v| v["thread"]["id"] == id)
    }
    pub fn latest_completed(&mut self, thread: &str, expected: &str) -> bool {
        self.call(
            "thread/turns/list",
            json!({"threadId":thread,"limit":1,"sortDirection":"desc","itemsView":"full"}),
        )
        .is_ok_and(|v| same_completed_turn(&v, expected))
    }
    pub fn queue_empty(&mut self, thread: &str) -> bool {
        self.call("thread/queue/list", json!({"threadId":thread}))
            .is_ok_and(|v| queue_cleared(&v))
    }
    pub fn still_queued(&mut self, thread: &str, client: &str) -> bool {
        self.call("thread/queue/list", json!({"threadId":thread}))
            .is_ok_and(|v| {
                v["data"]
                    .as_array()
                    .is_some_and(|q| q.iter().any(|i| i["clientUserMessageId"] == client))
            })
    }
    pub fn enqueue(&mut self, params: Value) -> Result<Value> {
        self.call("thread/queue/add", params)
    }
    pub fn disconnect_test(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
    pub fn limits(&mut self) -> Result<Value> {
        self.call("account/rateLimits/read", json!({}))
    }
    pub fn history(&mut self, id: &str) -> Result<Vec<(bool, String)>> {
        let v = self.call(
            "thread/turns/list",
            json!({"threadId":id,"limit":self.windows.limit(id),"itemsView":"full","sortDirection":"desc"}),
        )?;
        self.windows.record(id, &v);
        let mut turns = crate::outbox::turns(&v);
        turns.truncate(4);
        self.recent.insert(id.to_owned(), turns);
        history(&v)
    }
}
fn same_completed_turn(v: &Value, expected: &str) -> bool {
    let turn = &v["data"][0];
    !expected.is_empty() && turn["id"] == expected && turn["status"] == "completed"
}

#[test]
fn intervening_desktop_turn_blocks_promotion() {
    let v = json!({"data":[{"id":"new","status":"completed"}]});
    assert!(same_completed_turn(&v, "new"));
    assert!(!same_completed_turn(&v, "old"));
    assert!(!same_completed_turn(
        &json!({"data":[{"id":"old","status":"inProgress"}]}),
        "old"
    ));
    assert!(!same_completed_turn(&json!({"data":[]}), "old"));
}

fn queue_cleared(v: &Value) -> bool {
    v["data"].as_array().is_some_and(Vec::is_empty) && v["nextCursor"].is_null()
}

#[test]
fn promotion_requires_a_confirmed_empty_desktop_queue() {
    assert!(queue_cleared(&json!({"data":[]})));
    assert!(!queue_cleared(&json!({"data":[{"id":"other"}]})));
    assert!(!queue_cleared(&json!({"data":[],"nextCursor":"next"})));
    assert!(!queue_cleared(&json!({"error":"offline"})));
}

fn response_error(method: &str, error: &Value) -> Result<Value> {
    if method == "thread/turns/list"
        && error["message"]
            .as_str()
            .is_some_and(|m| m.to_ascii_lowercase().contains("before first user message"))
    {
        return Ok(json!({"data": [], "nextCursor": null}));
    }
    Err(method_error(method))
}

#[test]
fn only_unstarted_turn_lists_may_be_empty_on_error() {
    let error = json!({"message":"Cannot list turns before first user message"});
    assert_eq!(
        response_error("thread/turns/list", &error).unwrap()["data"],
        json!([])
    );
    assert!(response_error("thread/read", &error).is_err());
    assert!(response_error("thread/turns/list", &json!({"message":"offline"})).is_err());
}

fn method_error(m: &str) -> &'static str {
    match m {
        "project/list" => "catálogo de proyectos no disponible",
        "initialize" => "inicialización",
        "account/read" => "sesión sin identificar",
        "account/rateLimits/read" => "cuota no disponible",
        _ => "lectura del hilo",
    }
}
fn history(v: &Value) -> Result<Vec<(bool, String)>> {
    let mut out = vec![];
    for turn in v["data"].as_array().ok_or("faltan turnos")?.iter().rev() {
        for item in turn["items"].as_array().ok_or("faltan mensajes")? {
            match item["type"].as_str() {
                Some("userMessage") => {
                    let parts = item["content"]
                        .as_array()
                        .ok_or("contenido")?
                        .iter()
                        .filter_map(|p| match p["type"].as_str() {
                            Some("text") => p["text"].as_str(),
                            Some("image" | "localImage") => Some("[Imagen]"),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    out.push((true, parts.join("\n")))
                }
                Some("agentMessage") => {
                    if let Some(t) = item["text"].as_str() {
                        out.push((false, t.into()))
                    }
                }
                _ => {}
            }
        }
    }
    Ok(out)
}
#[test]
fn roles_and_order() {
    let v = json!({"data":[{"items":[{"type":"agentMessage","text":"B"}]},{"items":[{"type":"functionCallOutput","text":"private"},{"type":"userMessage","content":[{"type":"text","text":"A"}]}]}]});
    assert_eq!(
        history(&v).unwrap(),
        [(true, "A".into()), (false, "B".into())]
    );
    assert!(history(&json!({})).is_err());
}
