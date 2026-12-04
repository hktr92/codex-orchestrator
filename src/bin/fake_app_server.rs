use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn emit(value: Value) {
    println!("{}", value);
    io::stdout().flush().unwrap();
}

fn main() {
    let mode = std::env::args()
        .find_map(|arg| arg.strip_prefix("--mode=").map(str::to_owned))
        .unwrap_or_default();
    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    let mut held = Vec::new();
    while let Some(Ok(line)) = lines.next() {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if message.get("method").and_then(Value::as_str) == Some("initialize") {
            if mode == "stderr" {
                eprint!("{}", "diagnostic ".repeat(9000));
            }
            emit(json!({"id":message["id"],"result":{"userAgent":"fake"}}));
            continue;
        }
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            if message.get("id").is_some() && mode == "server-request" {
                break;
            }
            if mode == "requests" && message.get("id").is_some() {
                emit(json!({"method":"fixture/decision-observed","params":{"response":message}}));
            }
            continue;
        };
        if method == "initialized" {
            if mode == "server-request" {
                emit(json!({"id":"approval-pending","method":"fixture/approval","params":{}}));
            } else if mode == "requests" {
                emit(
                    json!({"id":"command-1","method":"item/commandExecution/requestApproval","params":{"itemId":"item-c","command":"echo safe","cwd":"/tmp","threadId":"thr_fixture","turnId":"turn_fixture","startedAtMs":1}}),
                );
                emit(
                    json!({"id":"file-1","method":"item/fileChange/requestApproval","params":{"itemId":"item-f","threadId":"thr_fixture","turnId":"turn_fixture","startedAtMs":2}}),
                );
                emit(
                    json!({"id":"input-1","method":"item/tool/requestUserInput","params":{"itemId":"item-i","threadId":"thr_fixture","turnId":"turn_fixture","isBlocking":true,"questions":[{"id":"q1","header":"Choice","question":"Choose","options":[{"label":"A","description":"A"}]}]}}),
                );
                emit(
                    json!({"id":"unknown-1","method":"fixture/unknownRequest","params":{"safe":false}}),
                );
            } else if mode == "capabilities" {
                emit(
                    json!({"method":"account/rateLimits/updated","params":{"ordinaryUsageAllowed":true,"rateLimits":null}}),
                );
            }
            continue;
        }
        if mode == "capabilities" || mode == "incompatible" {
            let id = message["id"].clone();
            match method {
                "model/list" if mode == "incompatible" => {
                    emit(json!({"id":id,"error":{"code":-32601,"message":"method unavailable"}}))
                }
                "model/list" => {
                    let second = message["params"]["cursor"].as_str() == Some("next");
                    let model = if second { "model-b" } else { "model-a" };
                    let next = if second { Value::Null } else { json!("next") };
                    emit(
                        json!({"id":id,"result":{"data":[{"id":model,"model":model,"displayName":model,"supportedReasoningEfforts":[{"reasoningEffort":"medium","description":"Medium"}]}],"nextCursor":next}}),
                    );
                }
                "account/rateLimits/read" | "account/read" => emit(
                    json!({"id":id,"error":{"code":-32601,"message":"unsupported in fixture"}}),
                ),
                _ => emit(json!({"id":id,"result":{}})),
            }
            continue;
        }
        if mode == "turn-controls" || mode == "turn-controls-no-terminal" {
            let id = message["id"].clone();
            match method {
                "thread/start" => emit(
                    json!({"id":id,"result":{"thread":{"id":"thr_fixture"},"approvalPolicy":"on-request","sandbox":{"type":"workspaceWrite","networkAccess":false}}}),
                ),
                "turn/start" => emit(
                    json!({"id":id,"result":{"turn":{"id":"turn_fixture","status":"inProgress","items":[]}}}),
                ),
                "turn/steer" => emit(
                    json!({"id":id,"result":{"accepted":true,"expectedTurnId":message["params"]["expectedTurnId"]}}),
                ),
                "turn/interrupt" => {
                    let thread = message["params"]["threadId"].clone();
                    let turn = message["params"]["turnId"].clone();
                    emit(json!({"id":id,"result":{}}));
                    if mode == "turn-controls" {
                        emit(
                            json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":turn,"status":"interrupted","items":[]}}}),
                        );
                    }
                }
                _ => emit(json!({"id":id,"result":{}})),
            }
            continue;
        }
        if mode.starts_with("adapter") {
            let id = message["id"].clone();
            match method {
                "thread/start" | "thread/resume" => {
                    let thread_id = if mode == "adapter-mismatch" {
                        "thr_wrong"
                    } else {
                        message["params"]["threadId"]
                            .as_str()
                            .unwrap_or("thr_fixture")
                    };
                    let approval = if mode == "adapter-policy-mismatch" {
                        json!("never")
                    } else {
                        message["params"]["approvalPolicy"].clone()
                    };
                    let network = if mode == "adapter-policy-mismatch" {
                        json!(true)
                    } else {
                        message["params"]["config"]["sandbox_workspace_write"]["network_access"]
                            .clone()
                    };
                    emit(
                        json!({"id":id,"result":{"thread":{"id":thread_id},"approvalPolicy":approval,"sandbox":{"type":"workspaceWrite","networkAccess":network}}}),
                    );
                }
                "thread/read" => emit(
                    json!({"id":id,"result":{"thread":{"id":message["params"]["threadId"]},"turns":[]}}),
                ),
                "turn/start" => {
                    if mode == "adapter-disconnect" {
                        break;
                    }
                    let thread_id = message["params"]["threadId"].clone();
                    emit(
                        json!({"id":id,"result":{"turn":{"id":"turn_fixture","status":"inProgress","items":[]}}}),
                    );
                    emit(
                        json!({"method":"item/agentMessage/delta","params":{"threadId":thread_id,"turnId":"turn_fixture","delta":"synthetic"}}),
                    );
                    let usage = json!({"last":{"inputTokens":10,"outputTokens":3},"total":{"inputTokens":10,"cachedInputTokens":0,"outputTokens":3,"reasoningOutputTokens":0,"totalTokens":13}});
                    emit(
                        json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread_id,"turnId":"turn_fixture","tokenUsage":usage}}),
                    );
                    emit(
                        json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread_id,"turnId":"turn_fixture","tokenUsage":usage}}),
                    );
                    let status = if mode == "adapter-failed" {
                        "failed"
                    } else if mode == "adapter-interrupted" {
                        "interrupted"
                    } else {
                        "completed"
                    };
                    emit(
                        json!({"method":"turn/completed","params":{"threadId":thread_id,"turn":{"id":"turn_fixture","status":status,"items":[]}}}),
                    );
                }
                _ => emit(json!({"id":id,"result":{}})),
            }
            continue;
        }
        if mode == "frames" {
            let mut stdout = io::stdout().lock();
            let response =
                serde_json::to_vec(&json!({"id":message["id"],"result":{"ok":true}})).unwrap();
            stdout.write_all(&response[..response.len() / 2]).unwrap();
            stdout.flush().unwrap();
            stdout.write_all(&response[response.len() / 2..]).unwrap();
            stdout
                .write_all(b"\n{\"method\":\"fixture/batched\",\"params\":{}}\n")
                .unwrap();
            stdout.flush().unwrap();
            continue;
        }
        match mode.as_str() {
            "malformed" => {
                println!("{{bad json");
                break;
            }
            "oversized" => {
                println!("{}", "x".repeat(128));
                break;
            }
            "unknown" => {
                emit(json!({"wat":true}));
                break;
            }
            "eof" => break,
            "late" => {
                std::thread::sleep(std::time::Duration::from_millis(150));
                emit(json!({"id":message["id"],"result":{"late":true}}));
                emit(json!({"method":"fixture/late-reply-drained","params":{}}));
            }
            "error" => {
                emit(json!({"id":message["id"],"error":{"code":-1,"message":"synthetic failure"}}))
            }
            "multiplex" => {
                held.push(message);
                if held.len() == 2 {
                    emit(json!({"id":held[1]["id"],"result":{"which":2}}));
                    emit(json!({"method":"fixture/event","params":{"n":1}}));
                    emit(
                        json!({"id":"approval-1","method":"fixture/approval","params":{"prompt":"synthetic"}}),
                    );
                    emit(json!({"id":held[0]["id"],"result":{"which":1}}));
                }
            }
            "overload" => {
                emit(json!({"method":"fixture/event","params":{"n":1}}));
                emit(json!({"method":"fixture/event","params":{"n":2}}));
                emit(json!({"id":message["id"],"result":{}}));
            }
            "server-request" => {
                emit(json!({"id":"approval-pending","method":"fixture/approval","params":{}}));
                // Continue reading until shutdown closes stdin or client responds.
            }
            _ => emit(json!({"id":message["id"],"result":{"ok":true}})),
        }
    }
}
