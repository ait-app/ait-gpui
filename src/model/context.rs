//! A fork can contain 512 KiB of history. Ait accepts 128 KiB of encoded
//! data per attachment and up to 96 KiB per context summary request.
use super::{Attachment, Selection, text};
use serde_json::{Value, json};
use std::collections::VecDeque;

const RECENT: usize = 32 * 1024;
const CHUNK: usize = 92 * 1024;
const END: &str = "</chat-history-summary>";

#[derive(Clone)]
pub struct Fork {
    pub raw: Value,
    header: String,
    recent: String,
    earlier: String,
}

impl Fork {
    pub fn from_payload(payload: Value) -> Option<Self> {
        let body = payload["text"].as_str()?;
        if payload["type"] != "text" || body.trim().is_empty() {
            return None;
        }
        let (header, body) = body
            .strip_suffix(END)
            .and_then(|body| body.split_once("\n\n"))
            .filter(|(header, _)| {
                header.starts_with("<chat-history-summary>") && header.len() <= 12 * 1024
            })
            .unwrap_or(("<chat-history-summary>", body));
        let mut cut = body.ceil_char_boundary(body.len().saturating_sub(RECENT));
        if cut > 0
            && let Some(pos) = body[cut..].find('\n')
            && pos < RECENT / 2
        {
            cut += pos + 1;
        }
        Some(Self {
            header: header.to_owned(),
            recent: body[cut..].to_owned(),
            earlier: body[..cut].to_owned(),
            raw: payload,
        })
    }

    pub fn size(&self) -> usize {
        self.raw["text"].as_str().map_or(0, str::len)
    }

    pub fn full(&self) -> Option<Attachment> {
        self.attachment("Conversation context", self.raw.clone())
    }

    fn attachment(&self, name: &str, payload: Value) -> Option<Attachment> {
        if serde_json::to_vec(&payload).ok()?.len() > 128 * 1024 {
            return None;
        }
        Some(Attachment {
            name: name.into(),
            payload,
            image: false,
            file: None,
        })
    }

    pub fn short(&self, summary: Option<&str>) -> Option<Attachment> {
        let (name, preface) = if let Some(summary) = summary {
            (
                "Summarized conversation",
                format!("[Summary of earlier messages]\n{summary}"),
            )
        } else {
            ("Recent messages", "[Earlier messages omitted]".to_owned())
        };
        let mut recent = &self.recent[..];
        loop {
            let mut payload = self.raw.clone();
            payload["text"] = Value::String(format!(
                "{}\n\n{preface}\n\n[Most recent original messages]\n{recent}{END}",
                self.header
            ));
            if let Some(attached) = self.attachment(name, payload) {
                return Some(attached);
            }
            // JSON escaping can expand control characters by a factor of six.
            // Never discard original material to make a generated summary fit.
            if summary.is_some() || recent.len() < 1024 {
                return None;
            }
            recent = &recent[recent.ceil_char_boundary(recent.len() / 3)..];
        }
    }

    pub fn summaries(&self) -> ContextSummaries {
        let mut remaining = &self.earlier[..];
        let mut segments = VecDeque::new();
        while !remaining.is_empty() {
            let mut cut = remaining.floor_char_boundary(CHUNK);
            if cut < remaining.len()
                && let Some(pos) = remaining[..cut].rfind('\n')
                && pos > CHUNK / 2
            {
                cut = pos + 1;
            }
            segments.push_back(remaining[..cut].to_owned());
            remaining = &remaining[cut..];
        }
        ContextSummaries {
            segments,
            results: vec![],
        }
    }
}

pub struct ContextSummaries {
    segments: VecDeque<String>,
    results: Vec<String>,
}

impl ContextSummaries {
    pub fn requests(&self) -> usize {
        self.segments.len() + usize::from(self.segments.len() > 1)
    }

    pub fn next(&mut self, cwd: &str, model: &Selection) -> Option<Value> {
        Some(json!({
            "cwd":cwd, "provider":model.provider,
            "model": (!model.model.is_empty()).then_some(&model.model),
            "thinkingOptionId":(!model.thinking.is_empty()).then_some(&model.thinking),
            "context":self.segments.pop_front()?
        }))
    }

    pub fn accept(&mut self, reply: &Value) -> Result<Option<String>, String> {
        let summary = text(reply, "summary");
        if summary.trim().is_empty() || summary.len() > CHUNK {
            return Err("The host returned an empty or oversized summary.".into());
        }
        self.results.push(summary);
        if !self.segments.is_empty() {
            return Ok(None);
        }
        if self.results.len() == 1 {
            return Ok(self.results.pop());
        }
        let combined = self.results.join("\n\n");
        if combined.len() > CHUNK {
            return Err("The summaries are too large to combine.".into());
        }
        self.results.clear();
        self.segments.push_back(combined);
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(body: &str) -> Fork {
        Fork::from_payload(json!({
            "type":"text","title":"Chat history","mimeType":"text/plain","contextKind":"chat_history",
            "text": format!("<chat-history-summary>\nSource agent: Guide\n\n{body}{END}")
        })).unwrap()
    }

    #[test]
    fn conversation_context_preserves_utf8_and_never_silently_deletes_recent_messages() {
        let original = "🪶日a\n".repeat(60_000) + "Last task";
        let fork = context(&original);
        assert!(fork.full().is_none());
        let mut parts = fork.summaries();
        let n = parts.requests();
        let model = Selection {
            provider: "codex".into(),
            ..Default::default()
        };
        let mut sent = String::new();
        for i in 0..n {
            let params = parts.next("/app", &model).unwrap();
            let text = params["context"].as_str().unwrap();
            assert_eq!(params["provider"], "codex");
            assert_eq!(params["thinkingOptionId"], Value::Null);
            assert!(text.len() <= CHUNK);
            if i < n - 1 {
                sent.push_str(text);
                assert!(parts.accept(&json!({"summary":"短い"})).unwrap().is_none());
            } else {
                assert_eq!(text.matches("短い").count(), n - 1);
                assert_eq!(
                    parts.accept(&json!({"summary":"Done"})).unwrap().unwrap(),
                    "Done"
                );
            }
        }
        assert_eq!(sent + &fork.recent, original);
        let short = fork.short(Some("Done")).unwrap();
        let body = text(&short.payload, "text");
        assert!(body.starts_with("<chat-history-summary>\nSource agent: Guide\n\n"));
        assert!(body.contains("Done"));
        assert!(body.ends_with(&format!("Last task{END}")));
        assert_eq!(short.payload["contextKind"], "chat_history");
        assert!(
            fork.short(None).unwrap().payload["text"]
                .as_str()
                .unwrap()
                .contains("omitted")
        );
    }

    #[test]
    fn small_transfers_and_json_expansion_obey_the_host_budget() {
        let small = context("Original");
        assert_eq!(small.full().unwrap().payload, small.raw);
        let large = context(&"\u{1}".repeat(50_000));
        assert!(large.full().is_none());
        let recent = large.short(None).unwrap();
        assert!(serde_json::to_vec(&recent.payload).unwrap().len() <= 128 * 1024);
        assert!(large.summaries().accept(&json!({})).is_err());
    }
}
