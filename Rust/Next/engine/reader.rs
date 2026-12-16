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
// Each writer owns one child and a bounded FIFO, distinct from the polling stream.
static NEXT_CONNECTION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
const MAX_DEFERRED: usize = 32;
const MAX_EVENT: usize = 64 * 1024;
const DISCONNECTED: &str = "Conexión directa interrumpida";

#[derive(Default)]
struct Deferred {
    queue: std::collections::VecDeque<Value>,
    failed: bool,
}

impl Deferred {
    fn push(&mut self, frame: Value) -> Result<()> {
        if self.failed || self.queue.len() >= MAX_DEFERRED {
            self.failed = true;
            return Err(DISCONNECTED);
        }
        self.queue.push_back(frame);
        Ok(())
    }

    fn resolved(&mut self, events: &Receiver<Value>, thread: &str, turn: &str, id: &Value) -> bool {
        // Include events received just after account/read. Preserve the FIFO
        // for normal event handling. Fail closed on overflow or disconnect.
        loop {
            match events.try_recv() {
                Ok(frame) if frame.get("method").is_some() => {
                    if self.push(frame).is_err() {
                        return true;
                    }
                }
                Ok(_) => continue,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.failed = true;
                    return true;
                }
            }
        }
        self.failed
            || self.queue.iter().any(|v| {
                v.get("id").is_none()
                    && v["params"]["threadId"] == thread
                    && ((v["method"] == "serverRequest/resolved"
                        && &v["params"]["requestId"] == id)
                        || (v["method"] == "turn/completed" && v["params"]["turn"]["id"] == turn))
            })
    }
}

fn writer_frame(line: &[u8], stream: &crate::stream::Stream) -> Result<Option<Value>> {
    let v: Value = serde_json::from_slice(line).map_err(|_| DISCONNECTED)?;
    if v.get("id").is_some() {
        // Responses can contain full history. Only server requests are deferred.
        if v.get("method").is_some()
            && (line.len() > MAX_EVENT
                || !v["method"].is_string()
                || !(v["id"].is_string() || v["id"].is_i64()))
        {
            return Err(DISCONNECTED);
        }
        return Ok(Some(v));
    }
    stream.ingest(&v);
    let p = &v["params"];
    let method = &v["method"];
    let params = match method.as_str() {
        Some("turn/completed") => {
            let t = &p["turn"];
            json!({"threadId":p["threadId"],"turn":{
                "id":t["id"],"status":t["status"],"clientTurnId":t["clientTurnId"],"completedAt":t["completedAt"]
            }})
        }
        Some("serverRequest/resolved") => {
            json!({"threadId":p["threadId"],"requestId":p["requestId"]})
        }
        _ => return Ok(None),
    };
    if params.to_string().len() > MAX_EVENT {
        return Err(DISCONNECTED);
    }
    Ok(Some(json!({"method":method,"params":params})))
}

fn pump_writer(
    mut source: impl BufRead,
    tx: std::sync::mpsc::SyncSender<Value>,
    stream: crate::stream::Stream,
) {
    use std::io::Read;
    // One 64 MiB inline image plus base64 overhead. Do not keep a large line
    // buffer between messages or wait for an unbounded line.
    const LIMIT: u64 = 96 * 1024 * 1024;
    loop {
        let mut line = Vec::new();
        if (&mut source)
            .take(LIMIT + 1)
            .read_until(b'\n', &mut line)
            .is_err()
            || line.len() as u64 > LIMIT
            || !line.ends_with(b"\n")
        {
            break;
        }
        let Ok(frame) = writer_frame(&line, &stream) else {
            break;
        };
        drop(line);
        if let Some(v) = frame {
            if tx.send(v).is_err() {
                break;
            }
        }
    }
}

pub struct Reader {
    pub stream: Option<crate::stream::Stream>,
    connection: u64,
    deferred: Option<Deferred>,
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
        Self::connect(exe, home, false)
    }
    pub fn writer(exe: &Path, home: Option<&Path>) -> Result<Self> {
        Self::connect(exe, home, true)
    }
    fn connect(exe: &Path, home: Option<&Path>, writer: bool) -> Result<Self> {
        let valid = exe.file_name().and_then(|v| v.to_str()) == Some("codex.exe");
        #[cfg(test)]
        let valid = valid
            || (writer
                && exe
                    == Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("target/debug/examples/writer_peer.exe"));
        if !exe.is_absolute() || !valid {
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
        let stream = writer.then(crate::stream::Stream::default);
        let collector = stream.clone();
        let (tx, events) = sync_channel(8);
        std::thread::spawn(move || {
            if let Some(collector) = collector {
                return pump_writer(BufReader::new(stdout), tx, collector);
            }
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
            stream,
            connection: NEXT_CONNECTION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            deferred: writer.then(Deferred::default),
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
        if self.deferred.as_ref().is_some_and(|d| d.failed) {
            return Err(DISCONNECTED);
        }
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
                self.deferred
                    .as_mut()
                    .ok_or("solicitud inesperada")?
                    .push(v)?;
                continue;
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
    pub fn next_event(&mut self, timeout: Duration) -> Result<Option<Value>> {
        let pending = self.deferred.as_mut().ok_or(DISCONNECTED)?;
        if pending.failed {
            return Err(DISCONNECTED);
        }
        if let Some(v) = pending.queue.pop_front() {
            return Ok(Some(v));
        }
        let start = Instant::now();
        loop {
            match self
                .events
                .recv_timeout(timeout.saturating_sub(start.elapsed()))
            {
                Ok(v) if v.get("method").is_some() => return Ok(Some(v)),
                Ok(_) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return Ok(None),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(DISCONNECTED),
            }
        }
    }
    pub fn respond(&mut self, v: Value) -> Result<()> {
        if !self.deferred.as_ref().is_some_and(|d| !d.failed)
            || !(v["id"].is_i64() || v["id"].is_string())
            || v.get("method").is_some()
            || v.get("result").is_some() == v.get("error").is_some()
        {
            return Err("Respuesta de servidor no válida");
        }
        self.write(v)
    }
    pub fn has_resolution(&mut self, thread: &str, turn: &str, id: &Value) -> bool {
        match &mut self.deferred {
            Some(pending) => pending.resolved(&self.events, thread, turn, id),
            None => true,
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
                Some("agentMessage") if crate::stream::visible(item) => {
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
fn history_omits_hidden_agent_text() {
    let data = json!({"data":[{"items":[{"type":"agentMessage","text":"hidden","moderation":{"display":{"mode":"hide"}}}]}]});
    assert!(history(&data).unwrap().is_empty());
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

impl crate::direct::Rpc for Reader {
    fn connection_id(&self) -> u64 {
        self.connection
    }
    fn identity(&mut self) -> Result<crate::sync::Owner> {
        Reader::identity(self)
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        if self.deferred.is_none() {
            return Err("Se requiere una conexión directa");
        }
        match method {
            "thread/read" | "thread/queue/list" | "thread/turns/list" | "thread/resume"
            | "turn/start" | "turn/interrupt" | "thread/unsubscribe" | "thread/loaded/list" => {
                Reader::call(self, method, params)
            }
            _ => Err("Operación directa no permitida"),
        }
    }
}

#[cfg(test)]
mod direct_tests {
    use super::*;
    #[test]
    fn writer_retains_requests_and_completion_but_not_inline_content() {
        let frames = [
            json!({"method":"item/agentMessage/delta","params":{"delta":"ignored"}}),
            json!({"id":7,"method":"item/tool/requestUserInput","params":{"threadId":"t"}}),
            json!({"method":"turn/completed","params":{"threadId":"t","turn":{"id":"turn","status":"completed","items":[{"type":"image","url":"private"}]}}}),
            json!({"id":7,"result":{"ok":true}}),
        ];
        let wire = frames.iter().map(|v| format!("{v}\n")).collect::<String>();
        let (tx, rx) = sync_channel(8);
        pump_writer(wire.as_bytes(), tx, Default::default());
        let data: Vec<_> = rx.into_iter().collect();
        assert_eq!(data.len(), 3);
        assert_eq!(data[0], frames[1]);
        assert_eq!(data[1]["params"]["turn"]["id"], "turn");
        assert!(!data[1].to_string().contains("private"));
        assert_eq!(data[2], frames[3]);
    }
    #[test]
    fn resolution_matches_typed_id_and_thread_without_consuming_others() {
        let (tx, rx) = sync_channel(8);
        let mut inbox = Deferred::default();
        let req = json!({"id":"42","method":"item/commandExecution/requestApproval"});
        inbox.push(req.clone()).unwrap();
        let done =
            json!({"method":"serverRequest/resolved","params":{"threadId":"a","requestId":"42"}});
        tx.send(done.clone()).unwrap();
        assert!(!inbox.resolved(&rx, "b", "live", &json!("42")));
        assert!(!inbox.resolved(&rx, "a", "live", &json!(42)));
        assert!(inbox.resolved(&rx, "a", "live", &json!("42")));
        assert_eq!(inbox.queue.pop_front(), Some(req));
        assert_eq!(inbox.queue.pop_front(), Some(done));
        tx.send(
            json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"previous"}}}),
        )
        .unwrap();
        assert!(!inbox.resolved(&rx, "a", "live", &json!(42)));
        assert!(inbox.resolved(&rx, "a", "previous", &json!(42)));
        drop(tx);
        assert!(inbox.resolved(&rx, "b", "live", &json!(42)));
        assert!(inbox.failed);
    }
    #[test]
    fn writer_overflow_stops_the_connection_instead_of_dropping_requests() {
        let mut inbox = Deferred::default();
        for _ in 0..MAX_DEFERRED {
            inbox.push(json!({"id":9})).unwrap()
        }
        assert!(inbox.push(json!({})).is_err());
        assert!(inbox.failed);
        let big = json!({"id":1,"method":"tool","params":"x".repeat(MAX_EVENT)});
        assert!(writer_frame(big.to_string().as_bytes(), &Default::default()).is_err());
    }
}
