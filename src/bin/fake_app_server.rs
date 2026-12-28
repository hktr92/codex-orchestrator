use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn emit(value: Value) {
    println!("{}", value);
    io::stdout().flush().unwrap();
}

fn main() {
    if std::env::args().any(|arg| arg == "--version") {
        println!("codex-cli 0.173.0");
        return;
    }
    let mode = std::env::args()
        .find_map(|arg| arg.strip_prefix("--mode=").map(str::to_owned))
        .or_else(|| std::env::var("FAKE_APP_SERVER_MODE").ok())
        .unwrap_or_default();
    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    let mut held = Vec::new();
    let mut adapter_turn_count = 0_u64;
    let mut cli_thread_loaded = false;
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
            if matches!(mode.as_str(), "cli-requests" | "cli-input") && message.get("id").is_some()
            {
                emit(
                    json!({"method":"turn/completed","params":{"threadId":"thr_cli","turn":{"id":"turn_cli","status":"completed","items":[]}}}),
                );
            }
            if message.get("id").is_some() && mode == "server-request" {
                break;
            }
            if mode == "requests" && message.get("id").is_some() {
                emit(json!({"method":"fixture/decision-observed","params":{"response":message}}));
            }
            if mode == "adapter-requests" && message.get("id").is_some() {
                emit(json!({"method":"fixture/decision-observed","params":{"response":message}}));
                match message["id"].as_str() {
                    Some("cmd-1") => emit(
                        json!({"id":"input-1","method":"item/tool/requestUserInput","params":{"itemId":"item-2","threadId":"thr_fixture","turnId":"turn_fixture","questions":[{"id":"q1","header":"Choice","question":"Choose","options":[{"label":"A","description":"A"}]}]}}),
                    ),
                    Some("input-1") => emit(
                        json!({"id":"wrong-1","method":"item/fileChange/requestApproval","params":{"itemId":"item-3","threadId":"thr_wrong","turnId":"turn_fixture"}}),
                    ),
                    Some("wrong-1") => emit(
                        json!({"id":"unknown-1","method":"fixture/unknownRequest","params":{"threadId":"thr_fixture","turnId":"turn_fixture"}}),
                    ),
                    _ => {}
                }
            }
            continue;
        };
        if method == "initialized" {
            if mode == "server-request" {
                emit(json!({"id":"approval-pending","method":"fixture/approval","params":{}}));
            } else if mode == "overload-requests" {
                emit(json!({"id":"request-1","method":"fixture/request","params":{}}));
                emit(json!({"id":"request-2","method":"fixture/request","params":{}}));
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
        if mode.starts_with("cli-") {
            let id = message["id"].clone();
            match method {
                "thread/read" => {
                    let thread_status = if mode == "cli-reconcile-active" {
                        "active"
                    } else if mode == "cli-recovery-unloaded" && !cli_thread_loaded {
                        "notLoaded"
                    } else {
                        "idle"
                    };
                    let turns = if mode == "cli-reconcile-missing" {
                        json!([])
                    } else {
                        let status = if mode == "cli-reconcile-failed" {
                            "failed"
                        } else if mode == "cli-reconcile-interrupted" {
                            "interrupted"
                        } else {
                            "completed"
                        };
                        json!([{"id":"turn_cli","status":status,"items":[]}])
                    };
                    emit(
                        json!({"id":id,"result":{"thread":{"id":message["params"]["threadId"],"cwd":std::env::current_dir().unwrap(),"status":{"type":thread_status},"turns":turns}}}),
                    );
                }
                "model/list" => emit(
                    json!({"id":id,"result":{"data":[{"id":"fixture-model","model":"fixture-model","displayName":"Fixture","supportedReasoningEfforts":[{"reasoningEffort":"medium","description":"Medium"},{"reasoningEffort":"high","description":"High"}]}]}}),
                ),
                "account/read" | "account/rateLimits/read" => {
                    emit(json!({"id":id,"error":{"code":-32601,"message":"unavailable"}}))
                }
                "thread/start" => emit(
                    json!({"id":id,"result":{"thread":{"id":if mode=="cli-recovery-continue"{"thr_continued"}else{"thr_cli"}},"cwd":message["params"]["cwd"],"approvalPolicy":message["params"]["approvalPolicy"],"sandbox":{"type":"workspaceWrite","networkAccess":false,"writableRoots":[message["params"]["cwd"]]}}}),
                ),
                "thread/resume"
                    if matches!(
                        mode.as_str(),
                        "cli-recovery-resume" | "cli-recovery-unloaded"
                    ) =>
                {
                    cli_thread_loaded = true;
                    emit(
                        json!({"id":id,"result":{"thread":{"id":message["params"]["threadId"],"cwd":message["params"]["cwd"],"status":{"type":"idle"},"turns":[{"id":"turn_cli","status":"completed","items":[]}]},"cwd":message["params"]["cwd"],"approvalPolicy":message["params"]["approvalPolicy"],"sandbox":{"type":"workspaceWrite","networkAccess":false,"writableRoots":[message["params"]["cwd"]]}}}),
                    );
                }
                "turn/start" => {
                    let turn_id = if matches!(
                        mode.as_str(),
                        "cli-recovery-resume" | "cli-recovery-continue" | "cli-recovery-unloaded"
                    ) {
                        "turn_next"
                    } else {
                        "turn_cli"
                    };
                    emit(
                        json!({"id":id,"result":{"turn":{"id":turn_id,"status":"inProgress","items":[]}}}),
                    );
                    if matches!(mode.as_str(), "cli-requests" | "cli-input") {
                        if mode == "cli-input" {
                            emit(
                                json!({"id":"server-input","method":"item/tool/requestUserInput","params":{"itemId":"input-item","isBlocking":true,"questions":[{"id":"q1","header":"Answer","question":"Provide input","options":[]}],"threadId":"thr_cli","turnId":"turn_cli"}}),
                            );
                        } else {
                            emit(
                                json!({"id":"server-approval","method":"item/commandExecution/requestApproval","params":{"itemId":"safe-item","command":"echo safe","threadId":"thr_cli","turnId":"turn_cli"}}),
                            );
                        }
                        continue;
                    }
                    if mode == "cli-completed-change" || mode.starts_with("cli-queue") {
                        let cwd = std::path::Path::new(message["params"]["cwd"].as_str().unwrap());
                        std::fs::create_dir_all(cwd.join("src")).unwrap();
                        let file = cwd.join("src/generated.rs");
                        let body = if file.exists() {
                            "pub fn second() {}\n"
                        } else {
                            "pub fn fixture() {}\n"
                        };
                        std::fs::write(file, body).unwrap();
                    }
                    if mode == "cli-progress" {
                        let thread_id = &message["params"]["threadId"];
                        emit(
                            json!({"method":"item/agentMessage/delta","params":{"threadId":thread_id,"turnId":turn_id,"delta":"fixture live message"}}),
                        );
                        emit(
                            json!({"method":"item/reasoning/summaryTextDelta","params":{"threadId":thread_id,"turnId":turn_id,"delta":"fixture summary"}}),
                        );
                        emit(
                            json!({"method":"item/reasoning/textDelta","params":{"threadId":thread_id,"turnId":turn_id,"delta":"hidden reasoning fixture"}}),
                        );
                        emit(
                            json!({"method":"item/started","params":{"threadId":thread_id,"turnId":turn_id,"item":{"type":"commandExecution","command":"echo fixture","status":"inProgress"}}}),
                        );
                        emit(
                            json!({"method":"item/commandExecution/outputDelta","params":{"threadId":thread_id,"turnId":turn_id,"delta":"fixture command output"}}),
                        );
                        emit(
                            json!({"method":"item/completed","params":{"threadId":thread_id,"turnId":turn_id,"item":{"type":"commandExecution","status":"completed","exitCode":0,"durationMs":1}}}),
                        );
                        emit(
                            json!({"method":"item/completed","params":{"threadId":thread_id,"turnId":turn_id,"item":{"type":"fileChange","status":"completed","changes":[{"path":"src/fixture.rs"}]}}}),
                        );
                        emit(
                            json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread_id,"turnId":turn_id,"tokenUsage":{"total":{"inputTokens":10,"outputTokens":3,"totalTokens":13}}}}),
                        );
                        emit(
                            json!({"method":"account/rateLimits/updated","params":{"rateLimits":{"primary":{"usedPercent":1},"secondary":{"usedPercent":7}}}}),
                        );
                    }
                    let mut params = json!({"threadId":message["params"]["threadId"],"turn":{"id":turn_id,"status":"completed","items":[]}});
                    if message["params"]["outputSchema"]["type"] == "object" {
                        let incomplete =
                            mode == "cli-queue-adaptive" && message["params"]["effort"] == "medium";
                        let claim = if incomplete {
                            "incomplete"
                        } else {
                            "implemented"
                        };
                        let remaining = if incomplete { vec!["finish"] } else { vec![] };
                        let report = json!({"version":1,"status":claim,"summary":"fixture","remaining":remaining,"checks":[]});
                        params["turn"]["items"] = json!([{"type":"agentMessage","phase":"final_answer","text":report.to_string()}]);
                        if mode == "cli-queue-item" {
                            emit(
                                json!({"method":"item/completed","params":{"threadId":message["params"]["threadId"],"turnId":turn_id,"item":params["turn"]["items"][0]}}),
                            );
                            params["turn"]["items"] = json!([]);
                        }
                        if mode == "cli-queue-wait" {
                            emit(
                                json!({"method":"item/agentMessage/delta","params":{"threadId":message["params"]["threadId"],"turnId":turn_id,"delta":"waiting"}}),
                            );
                            continue;
                        }
                        let usage = json!({"inputTokens":10,"cachedInputTokens":2,"outputTokens":3,"reasoningOutputTokens":1,"totalTokens":13});
                        emit(
                            json!({"method":"thread/tokenUsage/updated","params":{"threadId":message["params"]["threadId"],"turnId":turn_id,"tokenUsage":{"last":usage,"total":usage}}}),
                        );
                    }
                    if mode == "cli-interrupted" {
                        params["turn"]["status"] = json!("interrupted");
                    }
                    if mode == "cli-failed" {
                        params["turn"]["status"] = json!("failed");
                    }
                    if mode == "cli-unknown" {
                        params.as_object_mut().unwrap().remove("threadId");
                    }
                    if mode == "cli-invalid" {
                        params["turn"]["status"] = json!("inProgress");
                    }
                    emit(json!({"method":"turn/completed","params":params}));
                }
                _ => emit(json!({"id":id,"result":{}})),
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
                    json!({"id":id,"result":{"thread":{"id":"thr_fixture"},"cwd":message["params"]["cwd"],"approvalPolicy":"on-request","sandbox":{"type":"workspaceWrite","networkAccess":false,"writableRoots":[message["params"]["cwd"]]}}}),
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
                    } else if mode == "adapter-policy-missing" {
                        Value::Null
                    } else {
                        message["params"]["approvalPolicy"].clone()
                    };
                    let network = if mode == "adapter-policy-mismatch" {
                        json!(true)
                    } else if mode == "adapter-policy-missing" {
                        Value::Null
                    } else {
                        message["params"]["config"]["sandbox_workspace_write"]["network_access"]
                            .clone()
                    };
                    let cwd = if mode == "adapter-cwd-mismatch" {
                        "/tmp".to_owned()
                    } else {
                        message["params"]["cwd"].as_str().unwrap_or("/").to_owned()
                    };
                    let roots = if mode == "adapter-policy-missing" {
                        Value::Null
                    } else if mode == "adapter-roots-mismatch" {
                        json!([cwd, "/"])
                    } else {
                        json!([cwd])
                    };
                    let thread_status = if mode == "adapter-resume-active" {
                        json!({"type":"active","activeFlags":[]})
                    } else {
                        json!({"type":"idle"})
                    };
                    let history = if matches!(
                        mode.as_str(),
                        "adapter-resume-history" | "adapter-resume-foreign"
                    ) {
                        json!([{"id":"turn_old","status":"completed","items":[]}])
                    } else {
                        json!([])
                    };
                    let mut result = json!({"thread":{"id":thread_id,"status":thread_status,"turns":history},"cwd":cwd,"approvalPolicy":approval,"sandbox":{"type":"workspaceWrite","networkAccess":network,"writableRoots":roots}});
                    if mode.starts_with("adapter-scoped") {
                        let cfg = &message["params"]["config"]["sandbox_workspace_write"];
                        let sandbox = &mut result["sandbox"];
                        sandbox["writableRoots"] = cfg["writable_roots"].clone();
                        sandbox["excludeSlashTmp"] = cfg["exclude_slash_tmp"].clone();
                        sandbox["excludeTmpdirEnvVar"] = cfg["exclude_tmpdir_env_var"].clone();
                        match mode.as_str() {
                            "adapter-scoped-extra" => sandbox["writableRoots"]
                                .as_array_mut()
                                .unwrap()
                                .push(json!(std::env::current_dir().unwrap().parent().unwrap())),
                            "adapter-scoped-missing" => {
                                sandbox["writableRoots"].as_array_mut().unwrap().pop();
                            }
                            "adapter-scoped-tmp" => sandbox["excludeSlashTmp"] = json!(false),
                            "adapter-scoped-duplicate" => {
                                sandbox["writableRoots"][1] = sandbox["writableRoots"][0].clone();
                            }
                            _ => {}
                        }
                    }
                    if mode == "adapter-policy-missing" {
                        result.as_object_mut().unwrap().remove("cwd");
                    }
                    emit(json!({"id":id,"result":result}));
                }
                "thread/read" => emit(
                    json!({"id":id,"result":{"thread":{"id":message["params"]["threadId"]},"turns":[]}}),
                ),
                "turn/start" => {
                    if mode == "adapter-scoped" {
                        let cwd = std::env::current_dir().unwrap();
                        let sandbox = &message["params"]["sandboxPolicy"];
                        assert_eq!(
                            sandbox["writableRoots"],
                            json!([cwd, cwd.parent().unwrap().join("api")])
                        );
                        assert_eq!(sandbox["excludeSlashTmp"], true);
                        assert_eq!(sandbox["excludeTmpdirEnvVar"], true);
                    }
                    adapter_turn_count += 1;
                    let turn_id = if adapter_turn_count == 1 {
                        "turn_fixture".to_owned()
                    } else {
                        format!("turn_fixture_{adapter_turn_count}")
                    };
                    if mode == "adapter-cancel-start" {
                        // Signal receipt through the disposable fixture, then withhold the reply.
                        let cwd = message["params"]["cwd"].as_str().unwrap();
                        std::fs::write(std::path::Path::new(cwd).join("turn-received"), b"1")
                            .unwrap();
                        continue;
                    }
                    if mode == "adapter-disconnect" {
                        emit(json!({"method":"fixture/turn-start-count","params":{"count":1}}));
                        break;
                    }
                    let thread_id = message["params"]["threadId"].clone();
                    if mode == "adapter-requests" {
                        emit(
                            json!({"id":id,"result":{"turn":{"id":turn_id,"status":"inProgress","items":[]}}}),
                        );
                        emit(
                            json!({"id":"cmd-1","method":"item/commandExecution/requestApproval","params":{"itemId":"item-1","command":"echo safe","threadId":"thr_fixture","turnId":turn_id}}),
                        );
                        continue;
                    }
                    emit(
                        json!({"id":id,"result":{"turn":{"id":turn_id,"status":"inProgress","items":[]}}}),
                    );
                    if matches!(
                        mode.as_str(),
                        "adapter-resume-history" | "adapter-resume-foreign"
                    ) {
                        let historical_id = if mode == "adapter-resume-foreign" {
                            "turn_unknown"
                        } else {
                            "turn_old"
                        };
                        emit(
                            json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread_id,"turnId":historical_id,"tokenUsage":{"last":{"inputTokens":100},"total":{"inputTokens":100}}}}),
                        );
                        emit(
                            json!({"method":"turn/completed","params":{"threadId":thread_id,"turn":{"id":historical_id,"status":"completed","items":[]}}}),
                        );
                        emit(
                            json!({"method":"thread/goal/cleared","params":{"threadId":thread_id}}),
                        );
                    }
                    emit(
                        json!({"method":"item/agentMessage/delta","params":{"threadId":thread_id,"turnId":turn_id,"delta":"synthetic"}}),
                    );
                    let usage = json!({"last":{"inputTokens":10,"outputTokens":3},"total":{"inputTokens":10,"cachedInputTokens":0,"outputTokens":3,"reasoningOutputTokens":0,"totalTokens":13}});
                    emit(
                        json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread_id,"turnId":turn_id,"tokenUsage":usage}}),
                    );
                    emit(
                        json!({"method":"thread/tokenUsage/updated","params":{"threadId":thread_id,"turnId":turn_id,"tokenUsage":usage}}),
                    );
                    let status = if mode == "adapter-failed" {
                        "failed"
                    } else if mode == "adapter-interrupted" {
                        "interrupted"
                    } else {
                        "completed"
                    };
                    if mode == "adapter-normal-events" {
                        emit(
                            json!({"method":"thread/status/changed","params":{"threadId":thread_id,"status":{"type":"active","activeFlags":[]}}}),
                        );
                        emit(
                            json!({"method":"thread/settings/updated","params":{"threadId":thread_id,"threadSettings":{"approvalPolicy":message["params"]["approvalPolicy"],"cwd":message["params"]["cwd"],"sandboxPolicy":message["params"]["sandboxPolicy"]}}}),
                        );
                        emit(
                            json!({"method":"account/rateLimits/updated","params":{"limit":{"remaining":5}}}),
                        );
                        for method in [
                            "turn/diff/updated",
                            "turn/plan/updated",
                            "item/reasoning/summaryTextDelta",
                            "item/reasoning/summaryPartAdded",
                            "item/reasoning/textDelta",
                            "item/fileChange/outputDelta",
                            "item/mcpToolCall/progress",
                        ] {
                            emit(
                                json!({"method":method,"params":{"threadId":thread_id,"turnId":turn_id}}),
                            );
                        }
                    }
                    if mode == "adapter-settings-conflict" {
                        emit(
                            json!({"method":"thread/settings/updated","params":{"threadId":thread_id,"threadSettings":{"approvalPolicy":"never","cwd":message["params"]["cwd"],"sandboxPolicy":{"type":"dangerFullAccess"}}}}),
                        );
                    }
                    if mode == "adapter-lifecycle" {
                        emit(
                            json!({"method":"thread/started","params":{"thread":{"id":thread_id}}}),
                        );
                        emit(
                            json!({"method":"turn/started","params":{"threadId":thread_id,"turn":{"id":turn_id,"status":"inProgress","items":[]}}}),
                        );
                        emit(
                            json!({"method":"item/started","params":{"threadId":thread_id,"turnId":turn_id,"item":{"id":"item_fixture","type":"commandExecution"},"startedAtMs":1}}),
                        );
                        emit(
                            json!({"method":"item/completed","params":{"threadId":thread_id,"turnId":turn_id,"item":{"id":"item_fixture","type":"commandExecution"},"completedAtMs":2}}),
                        );
                    }
                    let mut terminal = json!({"threadId":thread_id,"turn":{"id":turn_id,"status":status,"items":[]}});
                    if mode == "adapter-terminal-missing-thread" {
                        terminal.as_object_mut().unwrap().remove("threadId");
                    }
                    if mode == "adapter-terminal-missing-turn" {
                        terminal["turn"].as_object_mut().unwrap().remove("id");
                    }
                    if mode == "adapter-terminal-invalid-status" {
                        terminal["turn"]["status"] = json!("inProgress");
                    }
                    if mode == "adapter-terminal-wrong-thread" {
                        terminal["threadId"] = json!("thr_wrong");
                    }
                    emit(json!({"method":"turn/completed","params":terminal}));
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
                println!("{}", "x".repeat(1024));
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
