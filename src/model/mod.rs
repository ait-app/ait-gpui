//! UI-independent projections of the host's authoritative data.
mod board;
mod bot;
pub use bot::*;
mod bot_access;
pub use bot_access::*;
mod children;
pub use board::*;
mod commands;
pub use commands::*;
mod composer;
mod context;
pub use context::*;
mod configuration;
pub use configuration::*;
mod diff;
mod language;
pub use language::Language;
pub mod forge;
mod launch;
pub use launch::*;
mod links;
mod media;
pub use diff::*;
pub use links::*;
pub use media::*;
mod preferences;
mod project;
mod review;
mod sidebar;
pub use project::*;
pub use review::*;
pub use sidebar::*;
mod timeline;
mod usage;
pub use composer::*;
pub use preferences::*;
pub use timeline::*;
pub use usage::{Group as UsageGroup, Ledger, UsageRow};

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}
pub fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map(Vec::as_slice).unwrap_or_default()
}

pub fn label(s: &str, limit: usize) -> String {
    let mut chars = s.trim().chars();
    let mut result = chars
        .by_ref()
        .take(limit)
        .collect::<String>()
        .replace(['\n', '\r', '\t'], " ");
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

pub fn ago(date: &str) -> String {
    let Ok(time) = chrono::DateTime::parse_from_rfc3339(date) else {
        return String::new();
    };
    let span = chrono::Utc::now().signed_duration_since(time);
    match span.num_seconds() {
        ..=59 => "now".into(),
        60..=3599 => format!("{}m", span.num_minutes()),
        3600..=86399 => format!("{}h", span.num_hours()),
        86400..=604799 => format!("{}d", span.num_days()),
        _ => time
            .with_timezone(&chrono::Local)
            .format("%b %-d")
            .to_string(),
    }
}

pub fn timestamp(date: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(date)
        .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_default()
}

#[derive(Default, Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Project {
    #[serde(rename = "projectId")]
    pub id: String,
    pub project_display_name: String,
    pub project_root_path: String,
    pub project_kind: String,
    pub project_custom_name: Option<String>,
    pub project_custom_icon_revision: Option<String>,
}

impl Project {
    pub fn name(&self) -> &str {
        self.project_custom_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.project_display_name)
    }
}

#[derive(Default, Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Workspace {
    pub id: String,
    pub project_id: String,
    pub project_display_name: String,
    pub project_kind: String,
    pub project_root_path: String,
    pub name: String,
    pub title: Option<String>,
    #[serde(rename = "workspaceDirectory")]
    pub cwd: String,
    pub workspace_kind: String,
    pub read_only: bool,
    pub sandbox: Option<String>,
    pub status: String,
    pub status_entered_at: Option<String>,
    pub activity_at: Option<String>,
    pub pinned_at: Option<String>,
    pub labels: Vec<String>,
    pub git_runtime: Value,
    pub github_runtime: Value,
    pub diff_stat: Value,
    pub scripts: Vec<Value>,
}
impl Workspace {
    pub fn title(&self) -> &str {
        self.title
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.name)
    }
    pub fn branch(&self) -> &str {
        self.git_runtime["currentBranch"]
            .as_str()
            .unwrap_or_default()
    }
}

#[derive(Default, Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Agent {
    pub id: String,
    pub title: Option<String>,
    pub workspace_id: Option<String>,
    pub provider: String,
    pub model: Option<String>,
    pub current_mode_id: Option<String>,
    pub thinking_option_id: Option<String>,
    pub has_selected_model_preset: bool,
    pub effective_thinking_option_id: Option<String>,
    pub status: String,
    pub management: String,
    pub parent_agent_id: Option<String>,
    pub updated_at: String,
    pub created_at: String,
    pub cwd: String,
    pub requires_attention: bool,
    pub attention_reason: Option<String>,
    pub observation: Value,
    pub capabilities: Value,
    pub active_turn: Value,
    pub last_error: Option<String>,
    pub archived_at: Option<String>,
    pub pending_permissions: Vec<Value>,
    pub available_modes: Vec<Value>,
    pub runtime_info: Value,
    pub last_usage: Value,
    pub persistence: Value,
    pub features: Vec<Value>,
}

impl Agent {
    pub fn name(&self) -> String {
        self.title
            .as_ref()
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| format!("{} session", provider_label(&self.provider)))
    }
    pub fn running(&self) -> bool {
        matches!(self.status.as_str(), "running" | "initializing") || self.active_turn.is_object()
    }
    pub fn model(&self) -> &str {
        self.model
            .as_deref()
            .or(self.runtime_info["model"].as_str())
            .unwrap_or_default()
    }
    pub fn thinking(&self) -> &str {
        self.thinking_option_id
            .as_deref()
            .or(self.effective_thinking_option_id.as_deref())
            .or(self.runtime_info["thinkingOptionId"].as_str())
            .unwrap_or_default()
    }
    pub fn status(&self) -> &str {
        if !self.pending_permissions.is_empty()
            || self.attention_reason.as_deref() == Some("permission")
        {
            "needs_input"
        } else if self.requires_attention && self.status == "idle" {
            "attention"
        } else {
            &self.status
        }
    }
}

#[derive(Default, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Terminal {
    pub id: String,
    pub name: String,
    pub title: Option<String>,
    pub activity: Value,
}
impl Terminal {
    pub fn name(&self) -> &str {
        self.title
            .as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or(&self.name)
    }
}

pub trait Record: DeserializeOwned {
    const NAME: &'static str;
    const REMOVAL: &'static str;
    fn id(&self) -> &str;
}

impl Record for Project {
    const NAME: &'static str = "project";
    const REMOVAL: &'static str = "projectId";
    fn id(&self) -> &str {
        &self.id
    }
}
impl Record for Workspace {
    const NAME: &'static str = "workspace";
    const REMOVAL: &'static str = "id";
    fn id(&self) -> &str {
        &self.id
    }
}
impl Record for Agent {
    const NAME: &'static str = "agent";
    const REMOVAL: &'static str = "agentId";
    fn id(&self) -> &str {
        &self.id
    }
}

/// A snapshot replaces the table. Deltas and pushed updates patch it. The
/// sequence is meaningful only within a single daemon generation.
#[derive(Default)]
pub struct Table<T> {
    pub rows: BTreeMap<String, T>,
    generation: String,
    seq: u64,
}

impl<T: Record> Table<T> {
    pub fn cursor(&self) -> Value {
        if self.generation.is_empty() {
            json!({})
        } else {
            json!({"generation":self.generation,"afterSeq":self.seq})
        }
    }
    pub fn put(&mut self, value: &Value) -> Option<String> {
        let row = serde_json::from_value::<T>(value.clone()).ok()?;
        let id = row.id().to_owned();
        if id.is_empty() {
            return None;
        }
        self.rows.insert(id.clone(), row);
        Some(id)
    }
    pub fn sync(&mut self, data: &Value) -> anyhow::Result<()> {
        let meta = &data["sync"];
        let generation = text(meta, "generation");
        let changes = meta["mode"] == "changes";
        let head = meta["headSeq"].as_u64().unwrap_or(0);
        anyhow::ensure!(
            !changes || generation == self.generation,
            "Directory changed generation. Refresh the host."
        );
        if !generation.is_empty() && generation == self.generation && head < self.seq {
            return Ok(());
        }
        let key = if T::NAME == "project" {
            "projects"
        } else {
            "entries"
        };
        let mut fresh = BTreeMap::new();
        let entries = data[key]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Missing {key}"))?;
        for entry in entries {
            let record = if T::NAME == "agent" {
                &entry["agent"]
            } else {
                entry
            };
            let row: T = serde_json::from_value(record.clone())?;
            anyhow::ensure!(!row.id().is_empty(), "Missing {} identity", T::NAME);
            fresh.insert(row.id().to_owned(), row);
        }
        if changes {
            self.rows.append(&mut fresh);
        } else {
            self.rows = fresh;
        }
        for removal in array(meta, "removals") {
            self.rows.remove(&text(removal, "id"));
        }
        self.generation = generation;
        self.seq = head;
        Ok(())
    }

    pub fn apply(&mut self, event: &Value) {
        if let (Some(generation), Some(seq)) = (event["generation"].as_str(), event["seq"].as_u64())
        {
            if !self.generation.is_empty() && (generation != self.generation || seq <= self.seq) {
                return;
            }
            if !self.generation.is_empty() {
                self.seq = seq;
            }
        }
        match event["kind"].as_str() {
            Some("remove") => {
                self.rows.remove(&text(event, T::REMOVAL));
            }
            Some("upsert") => {
                self.put(&event[T::NAME]);
            }
            _ => {}
        }
    }
}

#[derive(Default)]
pub struct Directory {
    pub projects: Table<Project>,
    pub workspaces: Table<Workspace>,
    pub agents: Table<Agent>,
    pub labels: BTreeMap<String, String>,
}

impl Directory {
    pub fn for_workspace(&self, id: &str) -> Vec<&Agent> {
        let mut list = self
            .agents
            .rows
            .values()
            .filter(|a| a.workspace_id.as_deref() == Some(id) && a.archived_at.is_none())
            .collect::<Vec<_>>();
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        list
    }
    pub fn sorted(&self) -> Vec<&Workspace> {
        let mut list = self.workspaces.rows.values().collect::<Vec<_>>();
        list.sort_by_key(|w| {
            std::cmp::Reverse((
                w.pinned_at.as_deref(),
                w.activity_at.as_deref().or(w.status_entered_at.as_deref()),
            ))
        });
        list
    }
}

#[cfg(test)]
mod tests;
