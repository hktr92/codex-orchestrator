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
            continue;
        };
        if method == "initialized" {
            if mode == "server-request" {
                emit(json!({"id":"approval-pending","method":"fixture/approval","params":{}}));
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
