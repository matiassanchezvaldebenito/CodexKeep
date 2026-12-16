//! Pure server-request decisions. The caller owns session, liveness and
//! correlation checks, including serverRequest/resolved before replying.
use serde_json::{json, Value};
use std::path::{Component, Path, Prefix};

const COMMAND: &str = "item/commandExecution/requestApproval";

#[must_use]
pub struct Prompt {
    pub question: Option<String>,
    // An untrusted request that was not eligible cannot become eligible by
    // passing true, even if a caller has replaced the displayed question.
    eligible: bool,
    refusal: Value,
}

impl Prompt {
    pub fn answer(mut self, approved: bool) -> Value {
        if approved && self.eligible {
            self.refusal["result"]["decision"] = json!("accept");
        }
        self.refusal
    }
}

fn visible(value: &str) -> bool {
    // Fail closed for hidden controls, direction changes and multiline text.
    // The complete command and path must fit a small confirmation dialog.
    !value.is_empty()
        && value.trim() == value
        && value.chars().all(|c| {
            c == ' '
                || c.is_ascii_graphic()
                || matches!(
                    c,
                    'á' | 'é'
                        | 'í'
                        | 'ó'
                        | 'ú'
                        | 'ü'
                        | 'ñ'
                        | 'Á'
                        | 'É'
                        | 'Í'
                        | 'Ó'
                        | 'Ú'
                        | 'Ü'
                        | 'Ñ'
                )
        })
}

fn question(frame: &Value, thread: &str, turn: &str) -> Option<String> {
    let p = &frame["params"];
    if thread.is_empty()
        || turn.is_empty()
        || p["threadId"] != thread
        || p["turnId"] != turn
        || p["itemId"].as_str()?.trim().is_empty()
        || p["startedAtMs"].as_i64()? < 0
        || p.get("kind").is_some_and(|kind| kind != "command")
        || frame.get("error").is_some()
        || frame.get("result").is_some()
    {
        return None;
    }
    // commandActions is only an approximation. Never substitute it for the
    // actual command or treat policy suggestions as part of an acceptance.
    for (key, value) in p.as_object()? {
        match key.as_str() {
            "threadId" | "turnId" | "itemId" | "startedAtMs" | "command" | "cwd" | "kind" => {}
            "reason" if value.is_null() || value.is_string() => {}
            "commandActions" if value.is_null() || value.is_array() => {}
            "approvalId"
            | "environmentId"
            | "networkApprovalContext"
            | "proposedExecpolicyAmendment"
            | "proposedNetworkPolicyAmendments"
                if value.is_null() => {}
            _ => return None,
        }
    }
    let cwd = p["cwd"].as_str()?;
    let command = p["command"].as_str()?;
    let path = Path::new(cwd);
    if !path.is_absolute()
        || !matches!(path.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
        || !visible(cwd)
        || !visible(command)
        || cwd.encode_utf16().count() + command.encode_utf16().count() > 600
    {
        return None;
    }
    Some(format!(
        "¿Permitir esta ejecución una sola vez?\r\nNo se concederán permisos para la sesión.\r\n\r\nCarpeta\r\n{cwd}\r\n\r\nComando exacto\r\n{command}"
    ))
}

pub fn prepare(frame: &Value, thread: &str, turn: &str) -> Prompt {
    let id = &frame["id"];
    let method = frame["method"].as_str().unwrap_or_default();
    let valid_id = id.is_i64() || id.as_str().is_some_and(|s| !s.trim().is_empty());
    let question = if method == COMMAND && valid_id {
        question(frame, thread, turn)
    } else {
        None
    };
    let result = match method {
        COMMAND | "item/fileChange/requestApproval" => json!({"decision":"decline"}),
        "item/permissions/requestApproval" => json!({"permissions":{},"scope":"turn"}),
        "item/tool/requestUserInput" => json!({"answers":{}}),
        "mcpServer/elicitation/request" => json!({"action":"decline"}),
        "item/tool/call" => {
            json!({"success":false,"contentItems":[{"type":"inputText","text":"La herramienta requiere Codex Desktop."}]})
        }
        "applyPatchApproval" | "execCommandApproval" => json!({"decision":"abort"}),
        _ => Value::Null,
    };
    let refusal = if result.is_null() {
        json!({"id":id,"error":{"code":-32601,"message":"Solicitud no admitida"}})
    } else {
        json!({"id":id,"result":result})
    };
    Prompt {
        eligible: question.is_some(),
        question,
        refusal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame() -> Value {
        json!({"id":"request-7","method":COMMAND,"params":{
            "threadId":"t","turnId":"u","itemId":"i","startedAtMs":100,
            "command":"git status --short -- \"diseño & fotos\"","cwd":r"C:\Mis proyectos",
            "approvalId":null,"networkApprovalContext":null,
            "commandActions":[],"reason":"untrusted text"
        }})
    }

    #[test]
    fn only_explicit_consent_returns_one_time_acceptance() {
        let mut f = frame();
        for id in [json!("request-7"), json!(-2), json!(0)] {
            f["id"] = id.clone();
            let prompt = prepare(&f, "t", "u");
            let display = prompt.question.as_deref().unwrap();
            assert!(display.contains("una sola vez"));
            assert!(display.contains(f["params"]["cwd"].as_str().unwrap()));
            assert!(display.ends_with(f["params"]["command"].as_str().unwrap()));
            assert!(!display.contains("untrusted text"));
            assert_eq!(
                prompt.answer(true),
                json!({"id":id,"result":{"decision":"accept"}})
            );
            assert_eq!(
                prepare(&f, "t", "u").answer(false),
                json!({"id":id,"result":{"decision":"decline"}})
            );
        }
    }

    #[test]
    fn mismatches_hidden_commands_and_additional_scope_cannot_be_approved() {
        for (key, value) in [
            ("threadId", json!("other")),
            ("turnId", json!("other")),
            ("itemId", Value::Null),
            ("startedAtMs", Value::Null),
            ("cwd", json!("relative")),
            ("command", Value::Null),
            ("command", json!("x\0hidden")),
            ("command", json!("a\nb")),
            ("command", json!("a\u{202e}b")),
            ("command", json!("x".repeat(1000))),
            ("kind", json!("writeStdin")),
            ("kind", json!("humanCommand")),
            ("approvalId", json!("subcommand")),
            ("environmentId", json!("other")),
            ("networkApprovalContext", json!({"host":"host"})),
            ("proposedExecpolicyAmendment", json!(["git"])),
            ("additionalPermissions", json!({})),
            ("futureScope", json!(true)),
        ] {
            let mut f = frame();
            f["params"][key] = value;
            let mut prompt = prepare(&f, "t", "u");
            assert!(prompt.question.is_none(), "{key}");
            prompt.question = Some("replacement".into());
            assert_eq!(prompt.answer(true)["result"]["decision"], "decline");
        }
        for id in [Value::Null, json!(""), json!(false), json!(1.5)] {
            let mut f = frame();
            f["id"] = id;
            assert!(prepare(&f, "t", "u").question.is_none());
        }
    }

    #[test]
    fn all_other_requests_are_non_granting_and_preserve_request_ids() {
        for (method, result) in [
            (
                "item/fileChange/requestApproval",
                json!({"decision":"decline"}),
            ),
            (
                "item/permissions/requestApproval",
                json!({"permissions":{},"scope":"turn"}),
            ),
            ("mcpServer/elicitation/request", json!({"action":"decline"})),
            ("item/tool/requestUserInput", json!({"answers":{}})),
            ("execCommandApproval", json!({"decision":"abort"})),
            ("applyPatchApproval", json!({"decision":"abort"})),
        ] {
            let mut f = frame();
            f["method"] = json!(method);
            let prompt = prepare(&f, "t", "u");
            assert!(prompt.question.is_none());
            assert_eq!(
                prompt.answer(true),
                json!({"id":"request-7","result":result})
            );
        }
        for method in [
            "account/chatgptAuthTokens/refresh",
            "attestation/generate",
            "future/request",
            "item/tool/call",
        ] {
            let f = json!({"id":42,"method":method,"params":{"secret":"do not echo"}});
            let r = prepare(&f, "t", "u").answer(true);
            assert_eq!(r["id"], 42);
            assert!(!r.to_string().contains("do not echo"));
            if method == "item/tool/call" {
                assert_eq!(r["result"]["success"], false);
            } else {
                assert_eq!(r["error"]["code"], -32601);
            }
        }
    }
}
