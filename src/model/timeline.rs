use super::{Picture, array, label, text};
use serde_json::{Value, json};
use std::cell::OnceCell;

#[derive(Clone)]
pub struct Entry {
    pub start: u64,
    pub end: u64,
    pub item: Value,
    pub time: String,
    turn: String,
    // Tool calls and voice events can receive updates after unrelated rows.
    // Empty for the usual case of one contiguous interval.
    disjoint: Vec<(u64, u64)>,
    pictures: OnceCell<Vec<Picture>>,
    linked: OnceCell<Option<String>>,
}

impl Entry {
    pub fn projected(row: &Value) -> Self {
        let ranges = array(row, "sourceSeqRanges");
        Self {
            start: row["seqStart"].as_u64().unwrap_or(0),
            end: row["seqEnd"].as_u64().unwrap_or(0),
            item: row["item"].clone(),
            time: text(row, "timestamp"),
            turn: text(row, "turnId"),
            pictures: OnceCell::new(),
            linked: OnceCell::new(),
            disjoint: if ranges.len() > 1 {
                ranges
                    .iter()
                    .filter_map(|r| Some((r["startSeq"].as_u64()?, r["endSeq"].as_u64()?)))
                    .collect()
            } else {
                Vec::new()
            },
        }
    }

    pub fn linked_text<'a>(&'a self, body: &'a str) -> &'a str {
        self.linked
            .get_or_init(|| super::links::linked_code(body))
            .as_deref()
            .unwrap_or(body)
    }

    pub fn pictures(&self) -> &[Picture] {
        self.pictures.get_or_init(|| Picture::collect(&self.item))
    }

    #[cfg(all(unix, feature = "ui-smoke"))]
    pub fn rendered(&self) -> bool {
        self.pictures.get().is_some()
    }

    pub fn contains(&self, seq: u64) -> bool {
        (self.start..=self.end).contains(&seq)
            && (self.disjoint.is_empty()
                || self
                    .disjoint
                    .iter()
                    .any(|&(start, end)| (start..=end).contains(&seq)))
    }

    fn include(&mut self, seq: u64) {
        if seq <= self.end {
            return;
        }
        if seq > self.end + 1 {
            if self.disjoint.is_empty() {
                self.disjoint.push((self.start, self.end));
            }
            self.disjoint.push((seq, seq));
        } else if let Some(interval) = self.disjoint.last_mut() {
            interval.1 = seq;
        }
        self.end = seq;
    }

    pub fn kind(&self) -> &str {
        self.item["type"].as_str().unwrap_or("notification")
    }

    pub fn body(&self) -> &str {
        self.item["text"]
            .as_str()
            .or(self.item["message"].as_str())
            .unwrap_or_default()
    }

    pub fn is_user(&self) -> bool {
        self.kind() == "user_message" || (self.kind() == "voice" && self.item["role"] == "user")
    }

    pub fn is_message(&self) -> bool {
        matches!(self.kind(), "user_message" | "assistant_message")
            || (self.kind() == "voice" && self.item["kind"] == "transcript")
    }

    pub fn message_text(&self) -> String {
        let transcript = array(&self.item, "voiceTranscript");
        if transcript.is_empty() {
            return self.body().to_owned();
        }
        transcript
            .iter()
            .map(|line| {
                let speaker = match line["role"].as_str() {
                    Some("user") => "You",
                    Some("assistant") => "Assistant",
                    _ => "Speaker",
                };
                format!("{speaker} · {}", text(line, "text"))
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub fn origin(&self) -> Option<String> {
        if self.kind() == "voice" || !array(&self.item, "voiceTranscript").is_empty() {
            return Some("Voice transcript".into());
        }
        let origin = &self.item["origin"];
        let title = match origin["kind"].as_str()? {
            "schedule" => {
                let name = label(&text(origin, "name"), 68);
                if !name.is_empty() {
                    return Some(format!("Schedule · {name}"));
                }
                "Schedule"
            }
            "bot_instructions" => "Bot instructions",
            "bot_wake" => "Bot wake",
            "ticket_pull" => {
                if let Some(number) = origin["pull"].as_u64() {
                    return Some(format!("Pull request #{number}"));
                }
                "Pull request"
            }
            "ticket_answer" => "Ticket answer",
            "agent_notice" => "Agent update",
            _ => return None,
        };
        Some(title.to_owned())
    }

    fn same_lifecycle(&self, next: &Self) -> bool {
        let id_matches = |key: &str| self.item[key].is_string() && self.item[key] == next.item[key];
        self.kind() == next.kind()
            && match self.kind() {
                "tool_call" => self.turn == next.turn && id_matches("callId"),
                "voice" => id_matches("id") && id_matches("sessionId"),
                "plugin" => id_matches("id") && id_matches("pluginId"),
                _ => false,
            }
    }

    fn update(&mut self, next: Self) {
        self.include(next.end);
        if self.kind() == "voice"
            && self.item["status"] == "completed"
            && next.item["status"] == "streaming"
        {
            return;
        }
        self.pictures.take();
        self.linked.take();
        self.time = next.time;
        self.turn = next.turn;
        if self.kind() == "tool_call" {
            // Partial progress messages can omit the command and final output.
            let mut item = next.item;
            if item["detail"]["type"] == "unknown"
                && !self.item["detail"].is_null()
                && self.item["detail"]["type"] != "unknown"
                && !["path", "filePath", "file_path"].iter().any(|k| {
                    item["detail"]["input"][k]
                        .as_str()
                        .is_some_and(|v| v.starts_with("proc://"))
                })
            {
                item["detail"] = self.item["detail"].take();
            }
            if let (Some(old), Value::Object(new)) = (self.item.as_object_mut(), item) {
                old.extend(new);
                if matches!(
                    old.get("status").and_then(Value::as_str),
                    Some("completed" | "canceled")
                ) {
                    old.remove("error");
                }
            }
        } else {
            self.item = next.item;
        }
    }

    fn append_text(&mut self, next: &Self) -> bool {
        if self.turn != next.turn
            || self.kind() != next.kind()
            || self.end.checked_add(1) != Some(next.start)
            || !matches!(self.kind(), "assistant_message" | "reasoning")
            || (self.kind() == "assistant_message"
                && next.item["messageId"].is_string()
                && self.item["messageId"] != next.item["messageId"])
        {
            return false;
        }
        // Ait sends deltas. Even identical consecutive strings are meaningful.
        if let Value::String(body) = &mut self.item["text"] {
            body.push_str(next.body());
        } else {
            self.item["text"] = Value::String(next.body().to_owned());
        }
        self.pictures.take();
        self.linked.take();
        self.time.clone_from(&next.time);
        self.end = next.end;
        true
    }
}

#[derive(Default)]
pub struct Timeline {
    pub entries: Vec<Entry>,
    pub older: bool,
    pub loading: bool,
    pub refresh_pending: bool,
    pub epoch: String,
    pub highlighted: Option<(u64, std::time::Instant)>,
    pub error: Option<String>,
    latest: u64,
    pub tasks: Vec<Value>,
    task_seq: u64,
    deferred: Vec<Value>,
    deferred_size: usize,
}

fn frame_size(value: &Value) -> usize {
    size_of::<Value>()
        + match value {
            Value::String(s) => s.len(),
            Value::Array(a) => a.iter().map(frame_size).sum(),
            Value::Object(m) => m.iter().map(|(k, v)| k.len() + frame_size(v)).sum(),
            _ => 0,
        }
}

impl Timeline {
    /// Detach the live stream before the UI keeps a recent conversation.
    /// Loading state and deferred deltas belong to the old subscription.
    /// Drop derived media and link data. Visible rows rebuild them on demand.
    pub fn suspend(&mut self) -> usize {
        self.loading = false;
        self.refresh_pending = false;
        self.error = None;
        self.highlighted = None;
        self.deferred = Vec::new();
        self.deferred_size = 0;
        let mut weight = self.epoch.len()
            + self.entries.capacity() * size_of::<Entry>()
            + self.tasks.iter().map(frame_size).sum::<usize>();
        for row in &mut self.entries {
            row.pictures.take();
            row.linked.take();
            weight += row.time.len()
                + row.turn.len()
                + row.disjoint.capacity() * size_of::<(u64, u64)>()
                + frame_size(&row.item);
        }
        weight
    }

    pub fn cursor(&self) -> Option<Value> {
        self.entries
            .first()
            .filter(|e| e.start > 0)
            .map(|e| json!({"epoch":self.epoch,"seq":e.start}))
    }

    fn update_tasks(&mut self, seq: u64, items: &[Value]) {
        if seq >= self.task_seq {
            self.task_seq = seq;
            self.tasks = items.to_vec();
        }
    }

    fn page_tasks(&mut self, page: &Value, rows: &[Entry], prior: bool) {
        // The latest plan can precede the loaded window. Large lists are
        // sometimes sent as an exact row reference to avoid copying them.
        if let Some(snapshot) = page.get("taskSnapshot") {
            if snapshot.is_null() && !prior {
                self.tasks.clear();
                self.task_seq = 0;
                return;
            }
            if snapshot["epoch"] == self.epoch
                && let Some(seq) = snapshot["seq"].as_u64()
            {
                if let Some(items) = snapshot["items"].as_array() {
                    self.update_tasks(seq, items);
                    return;
                }
                if let Some(entry) = snapshot["entrySeq"].as_u64()
                    && let Some(row) = rows
                        .iter()
                        .find(|e| e.kind() == "todo" && e.contains(entry))
                {
                    self.update_tasks(seq, array(&row.item, "items"));
                    return;
                }
            }
        }
        if let Some(row) = rows.iter().rev().find(|e| e.kind() == "todo") {
            self.update_tasks(row.end, array(&row.item, "items"));
        }
    }

    pub fn merge(&mut self, page: &Value, prior: bool) {
        let epoch = text(page, "epoch");
        if prior && !self.epoch.is_empty() && epoch != self.epoch {
            self.refresh_pending = true;
            return;
        }
        let same = !self.epoch.is_empty() && self.epoch == epoch && page["reset"] != true;
        if !same {
            self.tasks.clear();
            self.task_seq = 0;
            self.highlighted = None;
        }
        self.epoch = epoch;
        self.error = None;
        let mut rows = array(page, "entries")
            .iter()
            .map(Entry::projected)
            .collect::<Vec<_>>();
        self.page_tasks(page, &rows, prior);
        let page_end = page["endCursor"]["seq"]
            .as_u64()
            .or_else(|| rows.iter().map(|e| e.end).max())
            .unwrap_or(0);
        if prior && same {
            let first = self.entries.first().map(|e| e.start).unwrap_or(u64::MAX);
            rows.retain(|entry| entry.start < first);
            rows.append(&mut self.entries);
            self.latest = self.latest.max(page_end);
        } else {
            let before = rows.first().map(|e| e.start).unwrap_or(0);
            let preserve = same
                && before > 0
                && self
                    .entries
                    .iter()
                    .any(|e| e.end.checked_add(1) == Some(before));
            if same {
                rows.extend(self.entries.iter().filter(|e| e.start > page_end).cloned());
            }
            self.latest = rows.iter().map(|e| e.end).max().unwrap_or(0).max(page_end);
            if preserve {
                self.entries.retain(|e| e.end < before && e.end > 0);
                self.entries.append(&mut rows);
                return;
            }
        }
        self.older = page["hasOlder"] == true;
        self.entries = rows;
    }

    /// Keep deltas separate until the host's page boundary is known. Otherwise
    /// an in-flight snapshot could overwrite a later update to an existing row.
    pub fn receive(&mut self, frame: Value) -> bool {
        if !self.loading {
            return self.stream(&frame);
        }
        self.deferred_size = self.deferred_size.saturating_add(frame_size(&frame));
        if self.deferred.len() < 256 && self.deferred_size <= 8 * 1024 * 1024 {
            self.deferred.push(frame);
        } else {
            self.refresh_pending = true;
        }
        false
    }

    pub fn finish_loading(&mut self) {
        self.loading = false;
        self.deferred_size = 0;
        for frame in std::mem::take(&mut self.deferred) {
            if self.stream(&frame) {
                self.refresh_pending = true;
                break;
            }
        }
    }

    /// A gap or replacement needs a new projected tail.
    pub(super) fn stream(&mut self, params: &Value) -> bool {
        let event = &params["event"];
        if event["type"] != "timeline" {
            return false;
        }
        if let Some(epoch) = params["epoch"].as_str().filter(|s| !s.is_empty()) {
            if !self.epoch.is_empty() && epoch != self.epoch {
                return true;
            }
            if self.epoch.is_empty() {
                self.epoch = epoch.to_owned();
            }
        }
        let seq = params["seq"].as_u64().unwrap_or(0);
        if seq > 0 && seq <= self.latest {
            return false;
        }
        if self.latest > 0 && seq > self.latest.saturating_add(1) {
            return true;
        }
        self.latest = self.latest.max(seq);
        let row = Entry {
            start: seq,
            end: seq,
            item: event["item"].clone(),
            time: text(params, "timestamp"),
            turn: text(event, "turnId"),
            disjoint: Vec::new(),
            pictures: OnceCell::new(),
            linked: OnceCell::new(),
        };
        if row.kind() == "todo" {
            self.update_tasks(seq, array(&row.item, "items"));
        }
        if matches!(row.kind(), "tool_call" | "voice" | "plugin") {
            if let Some(old) = self
                .entries
                .iter_mut()
                .rev()
                .find(|e| e.same_lifecycle(&row))
            {
                old.update(row);
                return false;
            }
        } else if let Some(tail) = self.entries.last_mut() {
            if tail.append_text(&row) {
                return false;
            }
            if tail.kind() == "user_message"
                && row.kind() == "user_message"
                && tail.turn == row.turn
                && row.item["messageId"].is_string()
                && tail.item["messageId"] == row.item["messageId"]
            {
                tail.update(row);
                return false;
            }
        }
        self.entries.push(row);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(seq: u64, item: Value) -> Value {
        json!({"epoch":"a","seq":seq,"event":{"type":"timeline","item":item}})
    }

    #[test]
    fn projected_ranges_exclude_interleaved_messages() {
        let item = Entry::projected(&json!({
            "seqStart":1, "seqEnd":7, "item":{"type":"tool_call"},
            "sourceSeqRanges":[{"startSeq":1,"endSeq":2},{"startSeq":6,"endSeq":7}]
        }));
        assert!(item.contains(1) && item.contains(2) && item.contains(6) && item.contains(7));
        assert!(!item.contains(3) && !item.contains(5) && !item.contains(8));
    }

    #[test]
    fn deltas_do_not_disappear_while_refreshing_a_tool_or_streaming_text() {
        let mut history = Timeline::default();
        let shell = json!({"type":"tool_call","status":"running","callId":"a",
            "detail":{"type":"shell","command":"cargo check"}});
        let message = json!({"type":"assistant_message","text":"go"});
        assert!(!history.receive(update(1, shell.clone())));
        assert!(!history.receive(update(2, message.clone())));
        history.loading = true;
        let completed = json!({"type":"tool_call","status":"completed",
            "callId":"a","detail":{"type":"unknown"}});
        assert!(!history.receive(update(2, message.clone())));
        assert!(!history.receive(update(3, message.clone())));
        assert!(!history.receive(update(4, completed)));
        history.merge(
            &json!({"epoch":"a","entries":[
                {"seqStart":1,"seqEnd":1,"item":shell},
                {"seqStart":2,"seqEnd":2,"item":message}
            ]}),
            false,
        );
        history.finish_loading();
        assert!(!history.refresh_pending);
        assert_eq!(history.entries.len(), 2);
        let tool = &history.entries[0];
        assert_eq!(tool.item["status"], "completed");
        assert_eq!(tool.item["detail"]["command"], "cargo check");
        assert!(tool.contains(4) && !tool.contains(3));
        assert_eq!(history.entries[1].body(), "gogo");
        assert!(!history.receive(update(5, message.clone())));
        assert_eq!(history.entries.len(), 3);
        assert!(history.receive(update(7, message)));
    }

    #[test]
    fn recovery_is_bounded_and_wrong_epoch_events_cannot_join_the_tail() {
        let mut history = Timeline {
            loading: true,
            ..Timeline::default()
        };
        for n in 1..=300 {
            history.receive(update(n, json!({"type":"reasoning","text":"."})));
        }
        assert!(history.refresh_pending);
        assert_eq!(history.deferred.len(), 256);
        history.merge(&json!({"epoch":"b","entries":[]}), false);
        history.finish_loading();
        assert!(history.entries.is_empty());
    }

    #[test]
    fn latest_task_plan_survives_pagination_and_explicit_clears() {
        let mut history = Timeline::default();
        history.merge(
            &json!({"epoch":"a","entries":[{"seqStart":6,"seqEnd":6,"item":{}}],
            "taskSnapshot":{"epoch":"a","seq":4,"items":[{"text":"Verify"}]}}),
            false,
        );
        assert_eq!(history.tasks[0]["text"], "Verify");
        let prior = json!({"epoch":"a","entries":[{"seqStart":2,"seqEnd":2,
            "item":{"type":"todo","items":[{"text":"Plan"}]}}],
            "taskSnapshot":{"epoch":"a","seq":2,"entrySeq":2}});
        history.merge(&prior, true);
        assert_eq!(history.tasks[0]["text"], "Verify");
        assert!(!history.receive(update(7, json!({"type":"todo","items":[]}))));
        assert!(history.tasks.is_empty());
        history.merge(&prior, true);
        assert!(history.tasks.is_empty());
        let mut second = Timeline::default();
        second.merge(&prior, false);
        assert_eq!(second.tasks[0]["text"], "Plan");
        second.merge(
            &json!({"epoch":"b","taskSnapshot":null,"entries":[]}),
            false,
        );
        assert!(second.tasks.is_empty());
    }

    #[test]
    fn voice_transcripts_preserve_speaker_and_final_state() {
        let mut history = Timeline::default();
        let line = |status: &str, body: &str| {
            json!({
                "type":"voice", "id":"1", "sessionId":"a", "role":"assistant",
                "kind":"transcript", "text":body, "status":status
            })
        };
        history.receive(update(1, line("streaming", "hel")));
        history.receive(update(2, line("completed", "hello")));
        history.receive(update(3, line("streaming", "he")));
        assert_eq!(history.entries.len(), 1);
        let voice = &history.entries[0];
        assert!(voice.is_message() && !voice.is_user() && voice.contains(3));
        assert_eq!(voice.message_text(), "hello");
        let conversation = Entry::projected(&json!({"item":{
            "type":"user_message","text":"internal fallback","voiceTranscript":[
                {"role":"user","text":"hello"},{"role":"assistant","text":"hi!"}
            ]
        }}));
        assert_eq!(
            conversation.message_text(),
            "You · hello\n\nAssistant · hi!"
        );
        let generated = Entry::projected(&json!({"item":{
            "type":"user_message","origin":{"kind":"schedule","name":"Nightly tests"}
        }}));
        assert_eq!(
            generated.origin().as_deref(),
            Some("Schedule · Nightly tests")
        );
    }
}
