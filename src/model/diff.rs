use super::{array, text};
use serde_json::{Value, json};
use std::{ops::Range, sync::Arc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Comparison {
    #[default]
    Uncommitted,
    Base,
    All,
}

impl Comparison {
    pub fn title(self) -> &'static str {
        match self {
            Self::Uncommitted => "Uncommitted",
            Self::Base => "Committed",
            Self::All => "All changes",
        }
    }
}

#[derive(Default)]
pub struct DiffOptions {
    pub mode: Comparison,
    pub base_ref: Option<String>,
    pub ignore_whitespace: bool,
    dirty: Option<bool>,
}

impl DiffOptions {
    // A manual comparison belongs to one dirty/clean interval. A commit
    // should reveal the committed work and the first edit should reveal
    // the working tree, even if the user previously selected another mode.
    pub fn observe(&mut self, dirty: Option<bool>, all_supported: bool) {
        if dirty.is_some() && dirty != self.dirty || self.mode == Comparison::All && !all_supported
        {
            self.dirty = dirty.or(self.dirty);
            self.mode = match self.dirty {
                Some(false) => Comparison::Base,
                _ => Comparison::Uncommitted,
            };
        }
    }

    pub fn comparison(&self) -> Value {
        let mut value = json!({"mode":self.mode,"ignoreWhitespace":self.ignore_whitespace});
        if self.mode != Comparison::Uncommitted
            && let Some(base) = &self.base_ref
        {
            value["baseRef"] = json!(base);
        }
        value
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Edit {
    Header,
    Context,
    Add,
    Remove,
}
pub struct DiffRow {
    pub before: Option<u64>,
    pub after: Option<u64>,
    pub kind: Edit,
    pub content: String,
    // Rendering expands tabs. Reviews and copied patches must preserve them.
    original: Option<String>,
    pub(super) hunk_start: usize,
    pub tokens: Vec<(Range<usize>, String)>,
}
impl DiffRow {
    pub fn source(&self) -> &str {
        self.original.as_deref().unwrap_or(&self.content)
    }
    pub fn prefix(&self) -> &'static str {
        match self.kind {
            Edit::Add => "+",
            Edit::Remove => "-",
            Edit::Context => " ",
            Edit::Header => "",
        }
    }
}
pub struct Change {
    pub path: String,
    pub previous: Option<String>,
    pub deleted: bool,
    pub added: bool,
    pub additions: u64,
    pub deletions: u64,
    pub status: String,
    pub lines: Arc<Vec<DiffRow>>,
    pub hunk_rows: Vec<usize>,
    pub widest: Option<usize>,
}

impl Change {
    pub fn from_wire(file: &Value) -> Self {
        let mut rows = vec![];
        for hunk in array(file, "hunks") {
            let hunk_start = rows.len();
            let mut before = hunk["oldStart"].as_u64().unwrap_or(1);
            let mut after = hunk["newStart"].as_u64().unwrap_or(1);
            for entry in array(hunk, "lines") {
                let kind = match entry["type"].as_str() {
                    Some("header") => Edit::Header,
                    Some("add") => Edit::Add,
                    Some("remove") => Edit::Remove,
                    _ => Edit::Context,
                };
                let left = matches!(kind, Edit::Remove | Edit::Context).then_some(before);
                let right = matches!(kind, Edit::Add | Edit::Context).then_some(after);
                if left.is_some() {
                    before = before.saturating_add(1);
                }
                if right.is_some() {
                    after = after.saturating_add(1);
                }
                let source = text(entry, "content");
                let mut content = String::new();
                let mut tokens = vec![];
                for token in array(entry, "tokens") {
                    let offset = content.len();
                    content.push_str(&text(token, "text").replace('\t', "    "));
                    if let Some(style) = token["style"].as_str()
                        && offset < content.len()
                    {
                        tokens.push((offset..content.len(), style.to_string()));
                    }
                }
                let plain = source.replace('\t', "    ");
                if content != plain {
                    tokens.clear();
                    content = plain;
                }
                rows.push(DiffRow {
                    before: left,
                    after: right,
                    kind,
                    hunk_start,
                    original: (source != content).then_some(source),
                    content,
                    tokens,
                });
            }
        }
        Self {
            path: text(file, "path"),
            previous: file["oldPath"].as_str().map(str::to_owned),
            deleted: file["isDeleted"] == true,
            added: file["isNew"] == true,
            additions: file["additions"].as_u64().unwrap_or(0),
            deletions: file["deletions"].as_u64().unwrap_or(0),
            status: text(file, "status"),
            hunk_rows: rows
                .iter()
                .enumerate()
                .filter_map(|(i, r)| (i == r.hunk_start).then_some(i))
                .collect(),
            widest: rows
                .iter()
                .enumerate()
                .max_by_key(|(_, row)| row.content.len())
                .map(|(i, _)| i),
            lines: Arc::new(rows),
        }
    }
    pub fn patch(&self) -> String {
        let mut text = String::new();
        for row in self.lines.iter() {
            text.push_str(row.prefix());
            text.push_str(row.source());
            text.push('\n');
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn manual_comparison_expires_on_commit_edit_or_host_downgrade() {
        let mut options = DiffOptions {
            base_ref: Some("main".into()),
            ..Default::default()
        };
        options.observe(Some(false), true);
        assert_eq!(options.mode, Comparison::Base);
        options.mode = Comparison::All;
        options.observe(Some(false), true);
        assert_eq!(
            options.comparison(),
            json!({"mode":"all","baseRef":"main","ignoreWhitespace":false})
        );
        options.observe(Some(false), false);
        assert_eq!(options.mode, Comparison::Base);
        options.observe(Some(true), true);
        assert_eq!(
            options.comparison(),
            json!({"mode":"uncommitted","ignoreWhitespace":false})
        );
        options.mode = Comparison::All;
        options.observe(None, true);
        assert_eq!(options.mode, Comparison::All);
        options.observe(Some(false), true);
        assert_eq!(options.mode, Comparison::Base);
    }

    #[test]
    fn line_numbers_reset_each_hunk_and_tokens_use_utf8_boundaries() {
        let change = Change::from_wire(&json!({"hunks":[{"oldStart":5,"newStart":4,"lines":[
            {"type":"header"},{"type":"remove"},{"type":"add","content":"猫","tokens":[{"text":"猫","style":"name"}]},{"type":"context"}]},
            {"oldStart":60,"newStart":63,"lines":[{"type":"context","content":"line","tokens":[{"text":"longer","style":"comment"}]}]}]}));
        let rows = &change.lines;
        assert_eq!(rows[1].before, Some(5));
        assert_eq!(rows[2].after, Some(4));
        assert_eq!(rows[2].tokens[0].0, 0..3);
        assert_eq!((rows[3].before, rows[3].after), (Some(6), Some(5)));
        assert_eq!(rows[4].after, Some(63));
        assert!(rows[4].tokens.is_empty());
    }
}
