//! Shared bounded terminal interaction for live probes and task execution.
use crate::codex::{RequestDecision, UserInputAnswer, UserInputResponse};
use std::{
    future::Future,
    io::{self, IsTerminal, Read, Write},
    time::Duration,
};

pub async fn interactive_decision(request: &crate::ServerRequest) -> RequestDecision {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        eprintln!("interactive request cancelled: a terminal is unavailable");
        return RequestDecision::Cancel;
    }
    match request.method.as_str() {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            eprintln!(
                "approval request: method={} item_id={}",
                request.method,
                request
                    .params
                    .get("itemId")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown")
            );
            if request.method == "item/commandExecution/requestApproval" {
                let Some(command) = request
                    .params
                    .get("command")
                    .and_then(serde_json::Value::as_str)
                else {
                    eprintln!("approval cancelled: command details unavailable");
                    return RequestDecision::Cancel;
                };
                eprintln!("command: {command:?}");
            } else {
                // A file approval may grant access outside the workspace; never
                // approve without a complete, explicitly reviewable change scope.
                eprintln!("file-change approval not supported; request cancelled");
                return RequestDecision::Cancel;
            }
            let Some(cwd) = request
                .params
                .get("cwd")
                .and_then(serde_json::Value::as_str)
            else {
                eprintln!("approval cancelled: working directory unavailable");
                return RequestDecision::Cancel;
            };
            eprintln!("working directory: {cwd:?}");
            match prompt_line("Accept this request? [y]es/[n]o/[c]ancel: ")
                .await
                .as_deref()
            {
                Some("y" | "yes") => RequestDecision::Accept,
                Some("n" | "no") => RequestDecision::Decline,
                _ => RequestDecision::Cancel,
            }
        }
        "item/tool/requestUserInput" => {
            let Some(questions) = request
                .params
                .get("questions")
                .and_then(serde_json::Value::as_array)
            else {
                return RequestDecision::Cancel;
            };
            let mut answers = std::collections::BTreeMap::new();
            for question in questions {
                let Some(id) = question.get("id").and_then(serde_json::Value::as_str) else {
                    return RequestDecision::Cancel;
                };
                eprintln!(
                    "{:?}: {:?}",
                    question
                        .get("header")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or(id),
                    question
                        .get("question")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                );
                if let Some(options) = question
                    .get("options")
                    .and_then(serde_json::Value::as_array)
                {
                    for option in options {
                        if let Some(label) = option.get("label").and_then(serde_json::Value::as_str)
                        {
                            eprintln!("  {label:?}");
                        }
                    }
                }
                let Some(answer) = prompt_line("Answer (empty cancels): ")
                    .await
                    .filter(|answer| !answer.trim().is_empty())
                else {
                    return RequestDecision::Cancel;
                };
                answers.insert(
                    id.to_owned(),
                    UserInputAnswer {
                        answers: vec![answer],
                    },
                );
            }
            RequestDecision::UserInput(UserInputResponse { answers })
        }
        _ => {
            eprintln!("unsupported server request cancelled: {}", request.method);
            RequestDecision::Cancel
        }
    }
}

async fn prompt_line(prompt: &'static str) -> Option<String> {
    wait_for_input(Duration::from_secs(60), async move {
        tokio::task::spawn_blocking(move || prompt_line_bounded(prompt))
            .await
            .ok()?
    })
    .await
}

async fn wait_for_input<F>(wait: Duration, input: F) -> Option<String>
where
    F: Future<Output = Option<String>>,
{
    tokio::time::timeout(wait, input).await.ok().flatten()
}

#[cfg(unix)]
fn prompt_line_bounded(prompt: &str) -> Option<String> {
    use std::{
        os::fd::AsRawFd,
        os::raw::{c_int, c_short},
        time::Instant,
    };
    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: c_short,
        revents: c_short,
    }
    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
    }
    const POLLIN: c_short = 1;

    eprint!("{prompt}");
    let _ = io::stderr().flush();
    let stdin = io::stdin();
    let fd = stdin.as_raw_fd();
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut line = Vec::new();
    loop {
        if Instant::now() >= deadline {
            return None;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        let millis = remaining.as_millis().clamp(1, 1000) as c_int;
        let mut descriptor = PollFd {
            fd,
            events: POLLIN,
            revents: 0,
        };
        // poll only waits for input readiness; reading happens only after the descriptor is ready.
        let ready = unsafe { poll(&mut descriptor, 1, millis) };
        if ready < 0 {
            return None;
        }
        if ready == 0 {
            continue;
        }
        let mut byte = [0u8; 1];
        if io::stdin().read_exact(&mut byte).is_err() {
            return None;
        }
        if byte[0] == b'\n' {
            break;
        }
        if byte[0] != b'\r' {
            line.push(byte[0]);
        }
        if line.len() > 64 * 1024 {
            return None;
        }
    }
    String::from_utf8(line)
        .ok()
        .map(|line| line.trim().to_owned())
}

#[cfg(not(unix))]
fn prompt_line_bounded(_prompt: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::wait_for_input;
    use std::{future, time::Duration};

    #[tokio::test]
    async fn timed_out_interactive_input_resolves_to_cancel() {
        let answer = wait_for_input(Duration::from_millis(5), future::pending()).await;
        assert_eq!(answer, None);
    }
}
