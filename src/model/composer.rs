use super::{Agent, DraftPreset, array, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicUsize};
use uuid::Uuid;

pub fn provider_label(name: &str) -> &str {
    match name {
        "codex" => "Codex",
        "claude" => "Claude",
        "opencode" => "OpenCode",
        "ait-agent" => "AIT Agent",
        "copilot" => "Copilot",
        "minimax-code" => "MiniMax Code",
        "pi" => "Pi",
        "minimax" => "MiniMax",
        "deepseek-harness" => "DeepSeek Harness",
        "omp" => "Oh My Pi",
        "antigravity" => "Antigravity",
        "" => "Provider",
        _ => name,
    }
}

impl Agent {
    /// The host attaches a predicted follow-up to the last completed turn.
    pub fn suggestion(&self, config: &Value) -> Option<&str> {
        if self.running()
            || !self.writable()
            || !self.pending_permissions.is_empty()
            || config["promptSuggestions"] == false
            || config["providers"][&self.provider]["promptSuggestions"] == false
        {
            return None;
        }
        let text = self.runtime_info["extra"]["promptSuggestion"]
            .as_str()?
            .trim();
        (!text.is_empty() && text.chars().take(2001).count() <= 2000).then_some(text)
    }
}

#[derive(Default, Clone)]
pub struct Catalog {
    pub entries: Vec<Value>,
}
impl Catalog {
    pub fn get(&self, provider: &str) -> Option<&Value> {
        self.entries.iter().find(|e| e["provider"] == provider)
    }
    pub fn preferred(&self, provider: &str) -> Option<&Value> {
        self.entries
            .iter()
            .filter(|entry| entry["enabled"] != false)
            .max_by_key(|entry| {
                (
                    entry["status"] == "ready",
                    entry["provider"] == provider,
                    entry["provider"] == "codex",
                )
            })
    }
}

#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Selection {
    pub provider: String,
    pub model: String,
    pub mode: String,
    pub thinking: String,
    pub features: std::collections::BTreeMap<String, Value>,
    pub preset: Option<Box<DraftPreset>>,
}

impl Selection {
    pub fn from_agent(agent: &Agent) -> Self {
        Self {
            provider: agent.provider.clone(),
            model: agent.model().into(),
            mode: agent.current_mode_id.clone().unwrap_or_default(),
            thinking: agent.thinking().into(),
            features: agent
                .features
                .iter()
                .filter_map(|feature| {
                    let value = feature.get("value")?.clone();
                    if value.is_null() {
                        return None;
                    }
                    Some((feature["id"].as_str()?.to_owned(), value))
                })
                .collect(),
            preset: None,
        }
    }
    pub fn for_provider(provider: &Value) -> Self {
        let mut selection = Self {
            provider: text(provider, "provider"),
            mode: text(provider, "defaultModeId"),
            ..Default::default()
        };
        let selectable = || {
            array(provider, "models")
                .iter()
                .filter(|model| model["isSelectable"] != false)
        };
        if let Some(model) = selectable()
            .find(|model| model["isDefault"] == true)
            .or_else(|| selectable().next())
        {
            selection.choose_model(model);
        }
        selection
    }
    pub fn choose_model(&mut self, model: &Value) {
        self.clear_preset();
        self.model = text(model, "id");
        self.thinking = text(model, "defaultThinkingOptionId");
    }
    pub fn model_info<'a>(&self, catalog: &'a Catalog) -> Option<&'a Value> {
        array(catalog.get(&self.provider)?, "models")
            .iter()
            .find(|m| m["id"] == self.model)
    }
    pub fn config(&self, cwd: &str) -> Value {
        let mut config = json!({"cwd":cwd,"provider":self.provider});
        for (key, value) in [
            ("model", &self.model),
            ("modeId", &self.mode),
            ("thinkingOptionId", &self.thinking),
        ] {
            if !value.is_empty() {
                config[key] = Value::String(value.clone());
            }
        }
        if !self.features.is_empty() {
            config["featureValues"] = json!(self.features);
        }
        config
    }
}

#[derive(Clone, Default)]
pub struct Draft {
    pub text: String,
    /// Optional, in-memory instructions only for the next new agent.
    pub system_prompt: String,
    pub attachments: Vec<Attachment>,
    pub key: Option<String>,
    pub sending: bool,
}
impl Draft {
    pub fn has_transient_work(&self) -> bool {
        self.sending || !self.system_prompt.is_empty() || !self.attachments.is_empty()
    }
}

#[derive(Clone)]
pub struct Attachment {
    pub name: String,
    pub payload: Value,
    pub image: bool,
    pub file: Option<LocalFile>,
}

impl Attachment {
    /// Ait represents a file already available on the host as a small text
    /// reference. Never open the similarly named path on the client machine.
    pub fn workspace(path: &str, lines: Option<(u32, u32)>) -> Option<Self> {
        let path = path.strip_prefix("./").unwrap_or(path);
        if path.chars().any(char::is_control)
            || path
                .split(['/', '\\'])
                .any(|part| matches!(part, "" | "." | ".."))
            || path.as_bytes().get(1) == Some(&b':')
        {
            return None;
        }
        let file = path.rsplit(['/', '\\']).next()?;
        let mut text = format!("Workspace file: {path}");
        let mut name = path.to_string();
        if let Some((start, end)) = lines {
            if start == 0 || end < start {
                return None;
            }
            text.push_str(&format!("\nLines: {start}-{end}"));
            name.push_str(&format!(" · {start}–{end}"));
        }
        Some(Self {
            name,
            image: false,
            file: None,
            payload: json!({
                "type":"text","mimeType":"text/plain","title":file,"text":text
            }),
        })
    }
}

/// Keep a snapshot, never a path that could point to different contents by
/// the time a message is sent. Only the host's completed attachment goes on
/// the agent request. The bytes never enter saved drafts or logs.
#[derive(Clone)]
pub struct LocalFile {
    pub name: String,
    pub mime: String,
    pub bytes: Arc<Vec<u8>>,
    pub acknowledged: Arc<AtomicUsize>,
}

impl LocalFile {
    pub const MAX_SIZE: usize = 256 * 1024 * 1024;

    pub fn new(name: String, mime: &str, bytes: Vec<u8>) -> Result<Self, String> {
        if name.is_empty() || name.len() > 255 || name.contains(['/', '\0']) {
            return Err("File names must be between 1 and 255 bytes.".into());
        }
        if bytes.len() > Self::MAX_SIZE {
            return Err(format!("{name} exceeds the host’s 256 MiB file limit."));
        }
        Ok(Self {
            name,
            mime: mime.into(),
            bytes: Arc::new(bytes),
            acknowledged: Default::default(),
        })
    }

    pub fn attachment(self) -> Attachment {
        Attachment {
            name: self.name.clone(),
            image: false,
            payload: Value::Null,
            file: Some(self),
        }
    }

    pub fn completed(&self, value: &Value) -> Result<Value, String> {
        let file = &value["file"];
        if file["type"] != "uploaded_file"
            || file["size"] != self.bytes.len()
            || file["path"].as_str().is_none_or(str::is_empty)
            || file["id"].as_str().is_none_or(str::is_empty)
            || !file["mimeType"].is_string()
            || !file["fileName"].is_string()
        {
            return Err(format!("The host did not finish storing {}.", self.name));
        }
        Ok(file.clone())
    }
}

impl Draft {
    /// Report common rich-input limits before handing a prompt to Ait. The
    /// host also validates rendered text from reviews and other attachments.
    pub fn validate(&self, can_review_all: bool) -> Result<(), String> {
        let images = self.attachments.iter().filter(|a| a.image).count();
        if images > 50 || self.attachments.len() - images > 32 {
            return Err("A message can include up to 50 images and 32 other attachments.".into());
        }
        let mut text_bytes = self.text.len();
        let mut wire_bytes = 0;
        for a in &self.attachments {
            if a.image {
                wire_bytes += a.payload["data"].as_str().map_or(0, str::len);
                continue;
            }
            if !can_review_all && a.payload["type"] == "review" && a.payload["mode"] == "all" {
                return Err("The current host cannot accept reviews of All changes.".into());
            }
            let bytes = serde_json::to_vec(&a.payload)
                .map_err(|e| e.to_string())?
                .len();
            if bytes > 128 * 1024 {
                return Err(format!(
                    "{} exceeds Ait’s 128 KiB inline attachment limit.",
                    a.name
                ));
            }
            wire_bytes += bytes;
            text_bytes += a.payload["text"].as_str().map_or(0, str::len);
        }
        if self.text.contains('\0') {
            return Err("Remove null characters from this message.".into());
        }
        if text_bytes > 192 * 1024 {
            return Err("Ait accepts up to 192 KiB of message and inline text.".into());
        }
        if wire_bytes > 63 * 1024 * 1024 {
            return Err(
                "Send fewer images together. The encoded attachments exceed 63 MiB.".into(),
            );
        }
        Ok(())
    }

    pub fn changed(&mut self) {
        self.key = None;
    }

    /// Keep both receipt keys stable when delivery is uncertain. A changed
    /// draft is a new operation, even if it is sent to the same agent.
    pub fn message(
        &mut self,
        workspace: &super::Workspace,
        selection: &Selection,
        agent: Option<&str>,
        behavior: Option<&str>,
    ) -> (&'static str, Value) {
        let key = self.key.get_or_insert_with(|| Uuid::new_v4().to_string());
        let (method, mut params) = if let Some(id) = agent {
            let mut params = json!({"agentId":id,"messageId":key,"text":self.text});
            if let Some(mode) = behavior {
                params["activeTurnBehavior"] = json!(mode);
            }
            ("agent.message.send", params)
        } else {
            (
                "agent.create",
                json!({"workspaceId":workspace.id,"idempotencyKey":key,"clientMessageId":key,
                "config":selection.config(&workspace.cwd),"initialPrompt":self.text}),
            )
        };
        if agent.is_none() && !self.system_prompt.trim().is_empty() {
            params["config"]["systemPrompt"] = json!(self.system_prompt);
        }
        if agent.is_none()
            && let Some(preset) = &selection.preset
            && preset.cwd == workspace.cwd
        {
            params["modelPreset"] = json!({
                "name":preset.name,"source":preset.source,
                "baseThinkingOptionId":preset.base_thinking_option_id,
                "baseFeatureValues":preset.base_feature_values,
            });
        }
        for (field, image) in [("images", true), ("attachments", false)] {
            let list = self
                .attachments
                .iter()
                .filter(|a| a.image == image)
                .map(|a| a.payload.clone())
                .collect::<Vec<_>>();
            if !list.is_empty() {
                params[field] = Value::Array(list);
            }
        }
        (method, params)
    }
}
