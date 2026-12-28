//! Worker statements are untrusted. Only the matched terminal turn may supply a report.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Claim {
    Implemented,
    NeedsInput,
    Blocked,
    Failed,
    Incomplete,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerReport {
    pub version: u8,
    pub status: Claim,
    pub summary: String,
    pub remaining: Vec<String>,
    pub checks: Vec<String>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "report", rename_all = "snake_case")]
pub enum Report {
    Unsupported,
    Missing,
    Malformed,
    Contradictory,
    Oversized,
    Structured(WorkerReport),
}
pub fn schema() -> Value {
    let list = json!({"type":"array","items":{"type":"string"}});
    json!({"type":"object","additionalProperties":false,
 "required":["version","status","summary","remaining","checks"],
 "properties":{"version":{"type":"integer","enum":[1]},"status":{"type":"string","enum":["implemented","needs_input","blocked","failed","incomplete"]},
 "summary":{"type":"string"},"remaining":list,"checks":list}})
}
/// Some servers omit items from turn/completed. Retain one completed final item,
/// never deltas. Only promote it after the adapter confirms the same terminal turn.
#[derive(Default)]
pub(crate) struct FinalItem {
    item: Option<Value>,
    conflict: bool,
}
impl FinalItem {
    pub fn observe(&mut self, item: &Value) {
        if self.item.is_some() {
            self.conflict = true;
            return;
        }
        if item["type"] == "agentMessage" && item["phase"] == "final_answer" {
            self.item = Some(item.clone());
        }
    }
    pub fn finish(self, turn: &Value, id: &str) -> Report {
        if turn["id"] != id || turn["status"] != "completed" {
            return Report::Missing;
        }
        if self.conflict {
            return Report::Contradictory;
        }
        let Some(item) = self.item else {
            return Report::terminal(turn, id);
        };
        if turn["items"].as_array().is_some_and(|a| a.is_empty()) || turn["items"].is_null() {
            return Report::terminal(&json!({"id":id,"status":"completed","items":[item]}), id);
        }
        let Some(last) = turn["items"].as_array().and_then(|a| a.last()) else {
            return Report::Malformed;
        };
        if item["text"] != last["text"] || item["id"] != last["id"] {
            return Report::Contradictory;
        }
        Report::terminal(turn, id)
    }
}
impl Report {
    pub fn terminal(turn: &Value, id: &str) -> Self {
        if turn["id"] != id || turn["status"] != "completed" {
            return Self::Missing;
        }
        let Some(items) = turn["items"].as_array() else {
            return Self::Missing;
        };
        let mut messages = items
            .iter()
            .filter(|v| v["type"] == "agentMessage" && v["phase"] != "commentary");
        let Some(item) = messages.next() else {
            return Self::Missing;
        };
        if messages.next().is_some() || items.last() != Some(item) {
            return Self::Contradictory;
        }
        if !item["phase"].is_null() && item["phase"] != "final_answer" {
            return Self::Malformed;
        }
        let Some(text) = item["text"].as_str() else {
            return Self::Malformed;
        };
        if text.len() > 8192 {
            return Self::Oversized;
        }
        let Ok(r) = serde_json::from_str::<WorkerReport>(text) else {
            return Self::Malformed;
        };
        if r.version != 1
            || r.summary.trim().is_empty()
            || r.summary.len() > 1500
            || r.remaining.len() > 16
            || r.checks.len() > 16
            || r.remaining
                .iter()
                .chain(&r.checks)
                .any(|s| s.trim().is_empty() || s.len() > 512)
        {
            return Self::Malformed;
        }
        if (r.status == Claim::Implemented && !r.remaining.is_empty())
            || (r.status == Claim::Incomplete && r.remaining.is_empty())
        {
            return Self::Contradictory;
        }
        Self::Structured(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unbound_or_invalid_reports() {
        let msg = |text: &str| json!({"id":"t","status":"completed","items":[{"type":"agentMessage","text":text}]});
        let valid =
            r#"{"version":1,"status":"implemented","checks":[],"summary":"ok","remaining":[]}"#;
        assert!(matches!(
            Report::terminal(&msg(valid), "t"),
            Report::Structured(_)
        ));
        assert!(matches!(
            Report::terminal(&msg(valid), "other"),
            Report::Missing
        ));
        assert!(matches!(
            Report::terminal(&msg("no"), "t"),
            Report::Malformed
        ));
        assert!(matches!(
            Report::terminal(&msg(&"a".repeat(8193)), "t"),
            Report::Oversized
        ));
        assert!(matches!(
            Report::terminal(&msg(&valid.replace("implemented", "incomplete")), "t"),
            Report::Contradictory
        ));
        let mut wrong = msg(valid);
        wrong["status"] = json!("failed");
        assert!(matches!(Report::terminal(&wrong, "t"), Report::Missing));
    }
}
