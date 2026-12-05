//! Shared bounded terminal interaction for live probes and task execution.
use crate::codex::{RequestDecision, UserInputAnswer, UserInputResponse};
#[cfg(test)]
use std::future::Future;
use std::{
    io::{self, IsTerminal, Write},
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

struct CancelInput(std::sync::Arc<std::sync::atomic::AtomicBool>);
impl Drop for CancelInput {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Release);
    }
}

async fn prompt_line(prompt: &'static str) -> Option<String> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    eprint!("{prompt}");
    let _ = io::stderr().flush();
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel_on_drop = CancelInput(Arc::clone(&cancelled));
    let worker_cancelled = Arc::clone(&cancelled);
    let worker = tokio::task::spawn_blocking(move || prompt_line_bounded(&worker_cancelled));
    match tokio::time::timeout(Duration::from_secs(60), worker).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(_)) => None,
        Err(_) => {
            cancelled.store(true, Ordering::Release);
            None
        }
    }
}

#[cfg(test)]
async fn wait_for_input<F>(wait: Duration, input: F) -> Option<String>
where
    F: Future<Output = Option<String>>,
{
    tokio::time::timeout(wait, input).await.ok().flatten()
}

#[cfg(unix)]
fn prompt_line_bounded(cancelled: &std::sync::atomic::AtomicBool) -> Option<String> {
    use std::os::fd::AsRawFd;
    let stdin = io::stdin();
    prompt_line_from_fd(stdin.as_raw_fd(), cancelled, Duration::from_secs(60))
}

#[cfg(unix)]
fn prompt_line_from_fd(
    fd: i32,
    cancelled: &std::sync::atomic::AtomicBool,
    timeout: Duration,
) -> Option<String> {
    use std::{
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
        fn read(fd: c_int, buffer: *mut std::ffi::c_void, count: usize) -> isize;
    }
    const POLLIN: c_short = 1;
    const MAX_LINE: usize = 64 * 1024;
    let deadline = Instant::now() + timeout;
    let mut line = Vec::new();
    loop {
        if cancelled.load(std::sync::atomic::Ordering::Acquire) || Instant::now() >= deadline {
            // Drop bytes queued for this prompt so a later question cannot inherit a partial line.
            let _ = unsafe { libc::tcflush(fd, libc::TCIFLUSH) };
            return None;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        let millis = remaining.as_millis().clamp(1, 100) as c_int;
        let mut descriptor = PollFd {
            fd,
            events: POLLIN,
            revents: 0,
        };
        let ready = unsafe { poll(&mut descriptor, 1, millis) };
        if ready < 0 {
            return None;
        }
        if ready == 0 {
            continue;
        }
        if cancelled.load(std::sync::atomic::Ordering::Acquire) {
            let _ = unsafe { libc::tcflush(fd, libc::TCIFLUSH) };
            return None;
        }
        let mut byte = [0u8; 1];
        let count = unsafe { read(fd, byte.as_mut_ptr().cast(), 1) };
        if count != 1 {
            return None;
        }
        if byte[0] == b'\n' {
            break;
        }
        if byte[0] != b'\r' {
            line.push(byte[0]);
        }
        if line.len() > MAX_LINE {
            return None;
        }
    }
    String::from_utf8(line)
        .ok()
        .map(|line| line.trim().to_owned())
}

#[cfg(not(unix))]
fn prompt_line_bounded(_cancelled: &std::sync::atomic::AtomicBool) -> Option<String> {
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

    #[cfg(unix)]
    #[test]
    fn pty_reads_one_line_without_buffering_the_next_prompt() {
        use std::{ffi::c_char, os::fd::FromRawFd, sync::atomic::AtomicBool};
        let (mut master, mut slave) = (-1, -1);
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut::<c_char>(),
                    std::ptr::null(),
                    std::ptr::null(),
                )
            },
            0
        );
        let master = unsafe { std::fs::File::from_raw_fd(master) };
        let slave = unsafe { std::fs::File::from_raw_fd(slave) };
        let bytes = b"yes\nlater\n";
        assert_eq!(
            unsafe {
                libc::write(
                    std::os::fd::AsRawFd::as_raw_fd(&master),
                    bytes.as_ptr().cast(),
                    bytes.len(),
                )
            },
            bytes.len() as isize
        );
        let cancelled = AtomicBool::new(false);
        let fd = std::os::fd::AsRawFd::as_raw_fd(&slave);
        assert_eq!(
            super::prompt_line_from_fd(fd, &cancelled, Duration::from_secs(1)).as_deref(),
            Some("yes")
        );
        assert_eq!(
            super::prompt_line_from_fd(fd, &cancelled, Duration::from_secs(1)).as_deref(),
            Some("later")
        );
    }

    #[cfg(unix)]
    #[test]
    fn pty_partial_line_times_out_and_next_prompt_has_no_lingering_reader() {
        use std::{ffi::c_char, os::fd::FromRawFd, sync::atomic::AtomicBool};
        let (mut master, mut slave) = (-1, -1);
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut::<c_char>(),
                    std::ptr::null(),
                    std::ptr::null(),
                )
            },
            0
        );
        let master = unsafe { std::fs::File::from_raw_fd(master) };
        let slave = unsafe { std::fs::File::from_raw_fd(slave) };
        let partial = b"partial";
        assert_eq!(
            unsafe {
                libc::write(
                    std::os::fd::AsRawFd::as_raw_fd(&master),
                    partial.as_ptr().cast(),
                    partial.len(),
                )
            },
            partial.len() as isize
        );
        let cancelled = AtomicBool::new(false);
        let fd = std::os::fd::AsRawFd::as_raw_fd(&slave);
        assert_eq!(
            super::prompt_line_from_fd(fd, &cancelled, Duration::from_millis(30)),
            None
        );
        let next = b"next\n";
        assert_eq!(
            unsafe {
                libc::write(
                    std::os::fd::AsRawFd::as_raw_fd(&master),
                    next.as_ptr().cast(),
                    next.len(),
                )
            },
            next.len() as isize
        );
        assert_eq!(
            super::prompt_line_from_fd(fd, &cancelled, Duration::from_secs(1)).as_deref(),
            Some("next")
        );
    }
}
