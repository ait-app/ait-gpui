//! Capture a comment's location and surrounding source when it is written.
//! A later live diff update must not silently retarget a comment.
use super::{Attachment, Change, Comparison, DiffOptions, DiffRow, Edit};
use serde_json::{Value, json};

#[derive(Clone)]
pub struct ReviewComment {
    pub path: String,
    pub mode: Comparison,
    pub body: String,
    pub side: &'static str,
    pub number: u64,
    base_ref: Option<String>,
    ignore_whitespace: bool,
    context: Value,
}

fn line(row: &DiffRow) -> Value {
    let kind = match row.kind {
        Edit::Remove => "remove",
        Edit::Add => "add",
        Edit::Context => "context",
        Edit::Header => return Value::Null,
    };
    json!({"oldLineNumber":row.before, "newLineNumber":row.after,
           "type":kind, "content":row.source()})
}

impl ReviewComment {
    pub fn capture(change: &Change, index: usize, options: &DiffOptions) -> Option<Self> {
        let rows = &change.lines;
        let row = rows.get(index)?;
        let (side, number) = if let Some(after) = row.after {
            ("new", after)
        } else {
            ("old", row.before?)
        };
        if number == 0 {
            return None;
        }
        let first = rows.get(row.hunk_start)?;
        let header = if first.kind == Edit::Header {
            first.source()
        } else {
            ""
        };
        let start = index.saturating_sub(3).max(row.hunk_start);
        let lines = rows[start..=index.saturating_add(3).min(rows.len() - 1)]
            .iter()
            .filter(|r| r.hunk_start == row.hunk_start && r.kind != Edit::Header)
            .map(line)
            .collect::<Vec<_>>();
        let context = json!({"hunkHeader":header, "targetLine":line(row), "lines":lines});
        Some(Self {
            path: change.path.clone(),
            mode: options.mode,
            body: String::new(),
            side,
            number,
            base_ref: options
                .base_ref
                .clone()
                .filter(|_| options.mode != Comparison::Uncommitted),
            ignore_whitespace: options.ignore_whitespace,
            context,
        })
    }

    pub fn matches(&self, path: &str, row: &DiffRow, options: &DiffOptions) -> bool {
        self.path == path
            && self.mode == options.mode
            && self.ignore_whitespace == options.ignore_whitespace
            && (self.mode == Comparison::Uncommitted || self.base_ref == options.base_ref)
            && self.context["targetLine"]["content"] == row.source()
            && self.context["targetLine"]["oldLineNumber"].as_u64() == row.before
            && self.context["targetLine"]["newLineNumber"].as_u64() == row.after
    }

    pub fn location(&self) -> String {
        format!("{} · {} line {}", self.path, self.side, self.number)
    }

    pub fn source(&self) -> &str {
        self.context["targetLine"]["content"]
            .as_str()
            .unwrap_or_default()
    }

    fn wire(&self) -> Value {
        json!({"filePath":self.path, "side":self.side, "lineNumber":self.number,
               "body":self.body, "context":self.context})
    }
}

/// Each review attachment represents a single comparison on one checkout.
/// Ait accepts at most 256 comments per attachment.
pub fn reviews(cwd: &str, comments: &[ReviewComment]) -> Vec<Attachment> {
    let mut groups: Vec<(&ReviewComment, Vec<Value>)> = Vec::new();
    for comment in comments {
        let group = groups.iter_mut().find(|(key, lines)| {
            lines.len() < 256 && key.mode == comment.mode && key.base_ref == comment.base_ref
        });
        if let Some((_, lines)) = group {
            lines.push(comment.wire());
        } else {
            groups.push((comment, vec![comment.wire()]));
        }
    }
    groups
        .into_iter()
        .map(|(key, lines)| Attachment {
            name: format!("Review · {} ({})", key.mode.title(), lines.len()),
            image: false,
            file: None,
            payload: json!({"type":"review","mimeType":"application/paseo-review",
                        "cwd":cwd,"mode":key.mode,"baseRef":key.base_ref,"comments":lines}),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_keeps_old_and_new_coordinates_and_only_this_hunk() {
        let file = Change::from_wire(&json!({"path":"lib.rs","hunks":[
            {"oldStart":5,"newStart":6,"lines":[{"type":"header","content":"@@ -5 +6 @@"},
                {"type":"remove","content":"\tbefore"},{"type":"add","content":"\tafter"}]},
            {"oldStart":20,"newStart":22,"lines":[{"type":"context","content":"elsewhere"}]}]}));
        let mut options = DiffOptions::default();
        assert!(ReviewComment::capture(&file, 0, &options).is_none());
        let mut old = ReviewComment::capture(&file, 1, &options).unwrap();
        old.body = "Explain deletion".into();
        let new = ReviewComment::capture(&file, 2, &options).unwrap();
        assert!(old.matches(&file.path, &file.lines[1], &options));
        assert_eq!((old.side, old.number), ("old", 5));
        assert_eq!((new.side, new.number), ("new", 6));
        options.mode = Comparison::Base;
        options.base_ref = Some("main".into());
        assert!(!old.matches(&file.path, &file.lines[1], &options));
        let base = ReviewComment::capture(&file, 1, &options).unwrap();
        let grouped = reviews("/work", &[old, new, base]);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[1].payload["baseRef"], "main");
        let first = &grouped[0].payload["comments"][0];
        assert_eq!(first["body"], "Explain deletion");
        assert_eq!(first["context"]["lines"].as_array().unwrap().len(), 2);
        assert_eq!(first["context"]["targetLine"]["content"], "\tbefore");
        assert_eq!(first["context"]["hunkHeader"], "@@ -5 +6 @@");
        assert!(file.patch().contains("-\tbefore"));
    }
}
