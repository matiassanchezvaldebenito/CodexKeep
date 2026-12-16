//! Synthetic stdio peer for the direct writer integration test. No Codex access.
use serde_json::{json, Value};
use std::io::{self, BufRead};

fn main() {
    assert_eq!(std::env::args().nth(1).as_deref(), Some("app-server"));
    let mut started = false;
    let mut completed = false;
    let mut mode = String::new();
    for line in io::stdin().lock().lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let id = &v["id"];
        let params = &v["params"];
        let result = match v["method"].as_str() {
            Some("initialize") => json!({}),
            Some("initialized") => continue,
            Some("account/read") => {
                json!({"userId":"local","workspaceRouting":{"chatgptAccountId":"fixture"}})
            }
            Some("thread/read" | "thread/resume") => {
                assert_eq!(params["threadId"], "synthetic");
                json!({"thread":{"id":"synthetic","ephemeral":false,"status":{"type":if started{"active"}else{"idle"}}},
                    "approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false}})
            }
            Some("thread/queue/list" | "thread/turns/list") => json!({"data":[],"nextCursor":null}),
            Some("turn/start") => {
                assert!(!started);
                started = true;
                assert_eq!(params["threadId"], "synthetic");
                mode = params["clientUserMessageId"].as_str().unwrap().to_string();
                if mode == "lost" {
                    return;
                }
                for part in ["res", "puesta"] {
                    println!(
                        "{}",
                        json!({"method":"item/agentMessage/delta","params":{"threadId":"synthetic","turnId":"one","itemId":"a","delta":part}})
                    );
                }
                if mode == "decline" {
                    // This request precedes the turn/start response.
                    println!(
                        "{}",
                        json!({"id":"server","method":"item/commandExecution/requestApproval",
                        "params":{"threadId":"synthetic","turnId":"one","itemId":"item","startedAtMs":1,
                        "cwd":"C:\\fixture","command":"synthetic"}})
                    );
                }
                json!({"turn":{"id":"one","items":[],"status":"inProgress","clientTurnId":mode}})
            }
            None if id == "server" => {
                assert_eq!(mode, "decline");
                assert_eq!(v["result"]["decision"], "decline");
                finished("completed");
                completed = true;
                continue;
            }
            Some("turn/interrupt") => {
                assert_eq!(mode, "stop");
                assert_eq!(params, &json!({"threadId":"synthetic","turnId":"one"}));
                finished("interrupted");
                completed = true;
                json!({})
            }
            Some("thread/unsubscribe") => {
                assert!(started && completed);
                json!({"status":"unsubscribed"})
            }
            _ => panic!("unexpected method"),
        };
        println!("{}", json!({"id":id,"result":result}));
    }
}
fn finished(status: &str) {
    println!(
        "{}",
        json!({"method":"turn/completed","params":{"threadId":"synthetic","turn":{"id":"one","status":status,"completedAt":2}}})
    );
}
