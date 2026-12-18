//! Public activity is separate from the model transcript and the chat stream.
//! Keep recent calls together with their children, without retaining recordings or provider payloads.
use std::collections::VecDeque;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value};

use super::{clip, Agent};

const MAX_ENTRIES: usize = 160;
const MAX_DETAIL_BYTES: usize = 20_000;

#[derive(Default)]
pub(super) struct Log {
    pub version: u64,
    pub total: usize,
    pub message_id: Option<u64>,
    pub entries: VecDeque<Entry>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Entry {
    id: u64,
    parent_id: Option<u64>,
    message_id: Option<u64>,
    kind: &'static str,
    name: String,
    status: &'static str,
    at_ms: u64,
    duration_ms: Option<u64>,
    summary: Option<String>,
    input: Value,
    output: Value,
    brief: Option<String>,
}

fn bounded(value: &Value) -> Value {
    if value.to_string().len() <= MAX_DETAIL_BYTES {
        value.clone()
    } else {
        json!({"truncated": true, "note": "Oversized activity detail omitted"})
    }
}

impl Agent {
    pub(crate) fn activity(&self) -> Vec<Entry> {
        self.inner.lock().activity.entries.iter().cloned().collect()
    }

    fn record(&self, parent_id: Option<u64>, name: &str, input: Value, summary: Option<String>, note: bool) -> u64 {
        let mut i = self.inner.lock();
        let message_id = if let Some(parent) = parent_id {
            i.activity.entries.iter().rev().find(|e| e.id == parent).and_then(|e| e.message_id)
        } else {
            i.activity.message_id
        };
        let log = &mut i.activity;
        if log.entries.len() >= MAX_ENTRIES {
            if let Some(first) = log.entries.pop_front() {
                // One specialist runs at a time, so children immediately follow their parent.
                while log.entries.front().is_some_and(|e| e.parent_id == Some(first.id)) {
                    log.entries.pop_front();
                }
            }
        }
        log.version += 1;
        log.total += 1;
        let id = log.version;
        let specialist = parent_id.is_none() && super::turn::commissions(name);
        let brief = specialist.then(|| super::turn::brief(input["request"].as_str()));
        log.entries.push_back(Entry {
            id,
            parent_id,
            message_id,
            kind: if note { "summary" } else if specialist { "specialist" } else { "tool" },
            name: clip(name, 80),
            status: if note { "done" } else { "running" },
            at_ms: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64,
            duration_ms: None,
            summary,
            input: bounded(&input),
            output: Value::Null,
            brief,
        });
        self.publish(&mut i);
        id
    }

    pub(super) fn note(&self, parent: Option<u64>, summary: &str) {
        if !summary.trim().is_empty() {
            self.record(parent, "summary", Value::Null, Some(clip(summary.trim(), 1200)), true);
        }
    }

    pub(super) fn begin(&self, parent: Option<u64>, name: &str, args: &str, summary: Option<String>) -> Active<'_> {
        let input = serde_json::from_str(args).unwrap_or(Value::Null);
        let id = self.record(parent, name, input, summary, false);
        Active { agent: self, id, start: Instant::now(), finished: false }
    }
}

/// A cancelled future drops this guard, including during a slow specialist call.
pub(super) struct Active<'a> {
    agent: &'a Agent,
    pub id: u64,
    start: Instant,
    finished: bool,
}

impl Active<'_> {
    pub fn finish(mut self, result: &Value) {
        let failed = !result["error"].is_null();
        let output = if failed { result } else { &result["result"] };
        self.settle(if failed { "error" } else { "done" }, bounded(output));
    }

    fn settle(&mut self, status: &'static str, output: Value) {
        self.finished = true;
        let mut i = self.agent.inner.lock();
        if let Some(e) = i.activity.entries.iter_mut().rev().find(|e| e.id == self.id) {
            e.status = status;
            e.duration_ms = Some(self.start.elapsed().as_millis() as u64);
            e.output = output;
            i.activity.version += 1;
            self.agent.publish(&mut i);
        }
    }
}

impl Drop for Active<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.settle("interrupted", Value::Null);
        }
    }
}
