//! A new workspace and its initial message have a single durable host receipt.
use super::{Draft, Selection};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Clone)]
pub struct WorkspacePlan {
    pub params: Value,
    pub cwd: String,
    pub name: String,
    pub terminal: bool,
}

impl WorkspacePlan {
    pub fn new(source: Value, title: &str, project_root: &str, project_name: &str) -> Self {
        let title = title.trim();
        let cwd = source["path"].as_str().unwrap_or(project_root).to_owned();
        let mut params = json!({"source":source,"idempotencyKey":Uuid::new_v4().to_string()});
        if !title.is_empty() {
            params["title"] = json!(title);
        }
        Self {
            params,
            cwd,
            name: if title.is_empty() {
                project_name
            } else {
                title
            }
            .to_owned(),
            terminal: false,
        }
    }
    pub fn key(&self) -> &str {
        self.params["idempotencyKey"]
            .as_str()
            .expect("WorkspacePlan has a key")
    }
    pub fn prompt(&self) -> Option<&str> {
        self.params["agent"]["initialPrompt"].as_str()
    }
    pub fn with_prompt(mut self, selection: &Selection, text: &str) -> Result<Self, String> {
        if text.trim().is_empty() {
            return Err("Enter a first message.".into());
        }
        Draft {
            text: text.into(),
            ..Draft::default()
        }
        .validate(false)?;
        self.terminal = false;
        // The host relocates the source cwd into the worktree. Nested workspace
        // or idempotency fields would change placement and are rejected.
        self.params["agent"] = json!({
            "config":selection.config(&self.cwd),
            "initialPrompt":text,
            "clientMessageId":format!("{}:initial-message",self.key()),
        });
        self.params["firstAgentContext"] = json!({"prompt":text,"attachments":[]});
        Ok(self)
    }
    pub fn lookup(&self) -> Value {
        json!({"kind":"workspace","idempotencyKey":self.key(),"subscribe":false})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_launch_reserves_only_one_identity_and_preserves_the_first_prompt() {
        let plan = WorkspacePlan::new(
            json!({"kind":"worktree","projectId":"p","action":"branch-off"}),
            "  QA  ",
            "/repo",
            "Demo",
        );
        let selection = Selection {
            provider: "codex".into(),
            model: "m".into(),
            thinking: "high".into(),
            mode: "ask".into(),
            ..Default::default()
        };
        let request = plan
            .clone()
            .with_prompt(&selection, "  Indent\n    this")
            .unwrap();
        assert_eq!(request.lookup()["idempotencyKey"], plan.key());
        assert_eq!(request.params["title"], "QA");
        assert_eq!(
            request.params["agent"]["config"],
            json!({"provider":"codex","model":"m","thinkingOptionId":"high","modeId":"ask","cwd":"/repo"})
        );
        assert_eq!(
            request.params["firstAgentContext"]["prompt"],
            request.prompt().unwrap()
        );
        assert_eq!(
            request.params["agent"]["clientMessageId"],
            format!("{}:initial-message", plan.key())
        );
        assert!(request.params["agent"].get("workspaceId").is_none());
        assert!(request.params["agent"].get("idempotencyKey").is_none());
        assert!(plan.clone().with_prompt(&selection, "   ").is_err());
        assert!(plan.with_prompt(&selection, "bad\0message").is_err());
    }
    #[test]
    fn directory_launch_uses_the_selected_path_and_never_starts_a_turn_by_default() {
        let plan = WorkspacePlan::new(
            json!({"kind":"directory","projectId":"p","path":"/repo/sub dir"}),
            "  ",
            "/repo",
            "Demo",
        );
        assert_eq!(plan.cwd, "/repo/sub dir");
        assert_eq!(plan.name, "Demo");
        assert!(plan.params.get("agent").is_none());
        assert!(plan.params.get("title").is_none());
        assert!(plan.prompt().is_none());
        assert!(!plan.terminal);
    }
}
