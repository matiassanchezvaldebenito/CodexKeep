//! One writer per confirmed direct turn. The read-only account worker remains
//! available while this connection handles user decisions and cancellation.
use crate::{
    direct::{self, Active, Start},
    outbox::{Request, State},
    reader::{Reader, Result},
    requests,
    sync::Profile,
};
use serde_json::Value;
use std::{
    path::Path,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

pub enum Event {
    Started(String, Sender<()>, crate::stream::Stream),
    Ask(String, Sender<bool>, std::time::Instant),
    InterruptFailed(bool),
    Ended(bool),
}

fn terminal(frame: &Value, thread: &str, turn: &str) -> bool {
    let p = &frame["params"];
    let t = &p["turn"];
    frame["method"] == "turn/completed"
        && frame.get("id").is_none()
        && p["threadId"] == thread
        && t["id"] == turn
        && (matches!(t["status"].as_str(), Some("completed" | "failed"))
            || (t["status"] == "interrupted" && !t["completedAt"].is_null()))
}

pub fn launch(
    exe: &Path,
    profile: &Profile,
    req: &Request,
    emit: impl Fn(Event) -> bool + Send + 'static,
) -> Option<State> {
    if !req.direct {
        return Some(State::NotSent);
    }
    let Ok(mut rpc) = Reader::writer(exe, profile.home.as_deref()) else {
        return Some(State::NotSent);
    };
    let active = match direct::start(&mut rpc, profile, req) {
        Start::Started(active) => active,
        Start::NotSent => return Some(State::NotSent),
        Start::WrongOwner => return Some(State::WrongOwner),
        Start::Uncertain => return Some(State::Uncertain),
    };
    let pinned = Profile {
        home: profile.home.clone(),
        ids: vec![active.thread().into()],
        owner: profile.owner.clone(),
    };
    let (stop, rx) = mpsc::channel();
    if active.client() != req.client
        || !emit(Event::Started(
            active.turn().to_owned(),
            stop,
            rpc.stream.take().unwrap_or_default(),
        ))
    {
        return Some(State::Uncertain);
    }
    thread::spawn(move || {
        let confirmed = serve(&mut rpc, &pinned, active, rx, &emit).is_ok();
        drop(rpc);
        emit(Event::Ended(confirmed));
    });
    None
}

fn serve(
    rpc: &mut Reader,
    profile: &Profile,
    mut active: Active,
    stop: Receiver<()>,
    emit: &impl Fn(Event) -> bool,
) -> Result<()> {
    let lost = "Se perdió el control del turno directo.";
    if active.initially_finished() {
        return direct::release(rpc, active);
    }
    let mut checked = std::time::Instant::now();
    let mut misses = 0;
    loop {
        if checked.elapsed() >= Duration::from_secs(15) {
            match direct::finished(rpc, &active) {
                Ok(true) => return direct::release(rpc, active),
                Ok(false) => misses = 0,
                Err(_) => {
                    misses += 1;
                    if misses >= 3 {
                        return Err(lost);
                    }
                }
            }
            checked = std::time::Instant::now();
        }
        match stop.try_recv() {
            Ok(()) => {
                if direct::interrupt(rpc, profile, &mut active).is_err() {
                    emit(Event::InterruptFailed(active.interrupt_attempted()));
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => return Err(lost),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        let Some(frame) = rpc.next_event(Duration::from_millis(250))? else {
            continue;
        };
        if terminal(&frame, active.thread(), active.turn()) {
            return direct::release(rpc, active);
        }
        let Some(id) = frame.get("id") else {
            continue;
        };
        let prompt = requests::prepare(&frame, active.thread(), active.turn());
        let mut consent = false;
        if let Some(question) = &prompt.question {
            if rpc.identity().ok() != profile.owner {
                return Err(lost);
            }
            if rpc.has_resolution(active.thread(), active.turn(), id) {
                continue;
            }
            let (reply, rx) = mpsc::channel();
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            if emit(Event::Ask(question.clone(), reply, deadline)) {
                consent = rx
                    .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                    .unwrap_or(false)
                    && std::time::Instant::now() < deadline;
            }
            if rpc.identity().ok() != profile.owner {
                return Err(lost);
            }
            if rpc.has_resolution(active.thread(), active.turn(), id) {
                continue;
            }
        }
        rpc.respond(prompt.answer(consent))?;
    }
}

#[test]
fn only_terminal_notifications_on_this_turn_release_the_writer() {
    let mut frame = serde_json::json!({"method":"turn/completed","params":{"threadId":"a","turn":{"id":"t","status":"completed"}}});
    assert!(terminal(&frame, "a", "t"));
    assert!(!terminal(&frame, "b", "t"));
    assert!(!terminal(&frame, "a", "other"));
    frame["params"]["turn"]["status"] = "interrupted".into();
    assert!(!terminal(&frame, "a", "t"));
    frame["params"]["turn"]["completedAt"] = 42.into();
    assert!(terminal(&frame, "a", "t"));
    frame["id"] = 1.into();
    assert!(!terminal(&frame, "a", "t"));
}

#[test]
#[ignore = "build the synthetic writer_peer example first"]
fn direct_writer_over_stdio() {
    let exe = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/debug/examples/writer_peer.exe");
    let profile = Profile {
        home: None,
        ids: vec!["synthetic".into()],
        owner: Some(("local".into(), "fixture".into())),
    };
    for mode in ["lost", "decline", "stop"] {
        let request = Request {
            thread: "synthetic".into(),
            owner: profile.owner.clone().unwrap(),
            text: "synthetic".into(),
            client: mode.into(),
            files: vec![],
            direct: true,
            follow_up_to: None,
        };
        let (tx, rx) = mpsc::channel();
        let status = launch(&exe, &profile, &request, move |v| tx.send(v).is_ok());
        if mode == "lost" {
            assert!(matches!(status, Some(State::Uncertain)));
            assert!(rx.try_recv().is_err());
            continue;
        }
        assert!(status.is_none());
        let receive = || {
            rx.recv_timeout(Duration::from_secs(8))
                .expect("writer event")
        };
        let Event::Started(turn, stop, stream) = receive() else {
            panic!("missing direct turn")
        };
        assert_eq!(turn, "one");
        assert!(stream.take("other", "one").is_none());
        assert_eq!(
            stream.take("synthetic", "one"),
            Some(("a".into(), "respuesta".into()))
        );
        assert!(stream.take("synthetic", "one").is_none());
        if mode == "stop" {
            stop.send(()).unwrap();
        } else {
            let Event::Ask(question, reply, _) = receive() else {
                panic!("missing question")
            };
            assert!(question.contains("synthetic"));
            reply.send(false).unwrap();
        }
        assert!(matches!(receive(), Event::Ended(true)));
    }
}
