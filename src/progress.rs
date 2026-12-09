//! Human-readable live progress, separate from durable evidence and stdout reports.

use crate::codex::{RuntimeEvent, TurnId, UsageBreakdown};
use serde_json::Value;
use std::{
    io::{self, Write},
    time::Instant,
};

pub(crate) struct Progress {
    enabled: bool,
    started: Instant,
    stream: Option<&'static str>,
    last_usage: Option<UsageBreakdown>,
    last_limits: Option<(Option<f64>, Option<f64>)>,
    agent_delta_seen: bool,
}

// Never emit provider-supplied terminal control sequences. Bound each fragment;
// this is terminal presentation, not a persisted transcript or secret filter.
fn safe_text(text: &str) -> String {
    text.chars()
        .take(2048)
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

fn write_progress(text: &str) {
    let mut stderr = io::stderr().lock();
    let _ = stderr.write_all(text.as_bytes());
    let _ = stderr.flush();
}

impl Progress {
    pub(crate) fn new(enabled: bool) -> Self {
        Self {
            enabled,
            started: Instant::now(),
            stream: None,
            last_usage: None,
            last_limits: None,
            agent_delta_seen: false,
        }
    }

    fn finish_line(&mut self) {
        if self.stream.take().is_some() {
            write_progress("\n");
        }
    }

    pub(crate) fn phase(&mut self, message: impl AsRef<str>) {
        self.line("host", message.as_ref());
    }

    fn line(&mut self, label: &str, message: &str) {
        if !self.enabled {
            return;
        }
        self.finish_line();
        write_progress(&format!(
            "[+{:>5.1}s] [{label}] {}\n",
            self.started.elapsed().as_secs_f64(),
            safe_text(message)
        ));
    }

    fn delta(&mut self, label: &'static str, text: &str) {
        if !self.enabled || text.is_empty() {
            return;
        }
        if self.stream != Some(label) {
            self.finish_line();
            write_progress(&format!(
                "[+{:>5.1}s] [{label}] ",
                self.started.elapsed().as_secs_f64()
            ));
            self.stream = Some(label);
        }
        write_progress(&safe_text(text));
    }

    fn item(&mut self, method: &str, raw: &Value) {
        let item = &raw["item"];
        let started = method == "item/started";
        let status = item["status"].as_str().unwrap_or("unknown");
        match item["type"].as_str() {
            Some("agentMessage") if started => self.agent_delta_seen = false,
            Some("agentMessage") if !self.agent_delta_seen => {
                if let Some(text) = item["text"].as_str() {
                    self.line("agent", text);
                }
            }
            Some("commandExecution") if started => {
                self.line("command", item["command"].as_str().unwrap_or("started"));
            }
            Some("commandExecution") => self.line(
                "command",
                &format!(
                    "{status}; exit={}; duration_ms={}",
                    item["exitCode"], item["durationMs"]
                ),
            ),
            Some("fileChange") => {
                let phase = if started { "started" } else { status };
                self.line("files", phase);
                if let Some(changes) = item["changes"].as_array() {
                    for change in changes.iter().take(32) {
                        if let Some(path) = change["path"].as_str() {
                            self.line("files", path);
                        }
                    }
                }
            }
            Some("mcpToolCall") => self.line(
                "tool",
                &format!(
                    "{}/{}: {}",
                    item["server"].as_str().unwrap_or("unknown"),
                    item["tool"].as_str().unwrap_or("unknown"),
                    if started { "started" } else { status }
                ),
            ),
            _ => {}
        }
    }

    pub(crate) fn event(
        &mut self,
        event: &RuntimeEvent,
        session: Option<&str>,
        active_turn: &TurnId,
    ) {
        if !self.enabled {
            return;
        }
        match event {
            RuntimeEvent::Message {
                thread_id,
                turn_id,
                raw,
            } if session == Some(thread_id.0.as_str())
                && turn_id.as_ref() == Some(active_turn) =>
            {
                if let Some(delta) = raw["delta"].as_str() {
                    self.agent_delta_seen = true;
                    self.delta("agent", delta);
                }
            }
            RuntimeEvent::CommandProgress {
                thread_id,
                turn_id,
                raw,
            } if session == Some(thread_id.0.as_str())
                && turn_id.as_ref() == Some(active_turn) =>
            {
                if let Some(delta) = raw["delta"].as_str() {
                    self.delta("output", delta);
                }
            }
            RuntimeEvent::Metadata { method, raw, .. }
                if method == "account/rateLimits/updated" =>
            {
                let limits = (
                    raw.pointer("/rateLimits/primary/usedPercent")
                        .and_then(Value::as_f64),
                    raw.pointer("/rateLimits/secondary/usedPercent")
                        .and_then(Value::as_f64),
                );
                if limits != (None, None) && self.last_limits != Some(limits) {
                    self.last_limits = Some(limits);
                    self.line(
                        "limits",
                        &format!("primary={:?}% secondary={:?}%", limits.0, limits.1),
                    );
                }
            }
            RuntimeEvent::Metadata {
                method,
                thread_id,
                turn_id,
                raw,
            } if thread_id.as_ref().map(|id| id.0.as_str()) == session
                && turn_id.as_ref() == Some(active_turn) =>
            {
                match method.as_str() {
                    "item/started" | "item/completed" => self.item(method, raw),
                    // Only the provider-exposed summary, never raw reasoning text.
                    "item/reasoning/summaryTextDelta" => {
                        if let Some(delta) = raw["delta"].as_str() {
                            self.delta("summary", delta);
                        }
                    }
                    "turn/plan/updated" => self.line("agent", "plan updated"),
                    _ => {}
                }
            }
            RuntimeEvent::Usage {
                thread_id,
                turn_id,
                usage,
            } if session == Some(thread_id.0.as_str()) && turn_id == active_turn => {
                if let Some(total) = usage.total.as_ref()
                    && self.last_usage.as_ref() != Some(total)
                {
                    self.last_usage = Some(total.clone());
                    self.line(
                        "usage",
                        &format!(
                            "thread cumulative: input={:?} cached={:?} output={:?} reasoning={:?} total={:?}",
                            total.input_tokens,
                            total.cached_input_tokens,
                            total.output_tokens,
                            total.reasoning_output_tokens,
                            total.total_tokens
                        ),
                    );
                }
            }
            RuntimeEvent::ServerRequest(_) => self.line("host", "provider requested input/approval"),
            RuntimeEvent::Completed(result) if &result.id == active_turn => {
                self.line("host", &format!("provider turn: {:?}", result.status));
            }
            _ => {}
        }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.finish_line();
    }
}

#[cfg(test)]
mod tests {
    use super::safe_text;

    #[test]
    fn terminal_text_is_bounded_and_control_sequences_are_removed() {
        assert_eq!(safe_text("a\u{1b}[2J\r\u{7}b\n"), "a[2Jb\n");
        assert_eq!(safe_text(&"é".repeat(3000)).chars().count(), 2048);
    }
}
