use super::{Agent, Directory};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Copy, Clone, PartialOrd, Ord, PartialEq, Eq, Debug)]
pub enum Bucket {
    Input,
    Failed,
    Running,
    Review,
    Done,
}
impl Bucket {
    pub fn lane(self) -> usize {
        match self {
            Self::Input => 0,
            Self::Running => 1,
            Self::Failed | Self::Review => 2,
            Self::Done => 3,
        }
    }
    pub fn status(self) -> &'static str {
        match self {
            Self::Input => "needs_input",
            Self::Running => "running",
            Self::Review => "attention",
            Self::Failed => "failed",
            Self::Done => "done",
        }
    }
}

impl Agent {
    pub fn bucket(&self) -> Bucket {
        if let Some(s) = self.observation["status"].as_str() {
            return match s {
                "running" => Bucket::Running,
                "failed" => Bucket::Failed,
                "unknown" => Bucket::Review,
                _ => Bucket::Done,
            };
        }
        if self.status() == "needs_input" {
            Bucket::Input
        } else if self.status == "error"
            || self.status == "failed"
            || self.attention_reason.as_deref() == Some("error")
        {
            Bucket::Failed
        } else if self.running() {
            Bucket::Running
        } else if self.requires_attention {
            Bucket::Review
        } else {
            Bucket::Done
        }
    }
    pub fn writable(&self) -> bool {
        self.management != "observed"
            && !self.observation.is_object()
            && self.capabilities["supportsMessageSend"] != false
    }
}

pub struct BoardTask<'a> {
    pub agent: &'a Agent,
    pub children: Vec<&'a Agent>,
    pub activity: &'a str,
    pub bucket: Bucket,
}

impl Directory {
    fn root<'a>(&'a self, a: &'a Agent) -> &'a Agent {
        let mut candidate = a;
        let mut visited = BTreeSet::new();
        while let Some(parent) = candidate
            .parent_agent_id
            .as_ref()
            .and_then(|id| self.agents.rows.get(id))
            .filter(|p| p.archived_at.is_none())
        {
            if !visited.insert(&candidate.id) {
                return a;
            }
            candidate = parent;
        }
        candidate
    }
    pub fn board(&self, project: Option<&str>, query: &str, oldest: bool) -> Vec<BoardTask<'_>> {
        let mut families = BTreeMap::new();
        for agent in self
            .agents
            .rows
            .values()
            .filter(|a| a.archived_at.is_none())
        {
            let root = self.root(agent);
            let task = families
                .entry(root.id.as_str())
                .or_insert_with(|| BoardTask {
                    agent: root,
                    children: vec![],
                    bucket: root.bucket(),
                    activity: &root.updated_at,
                });
            if agent.id != root.id {
                task.children.push(agent);
                task.bucket = task.bucket.min(agent.bucket());
                task.activity = task.activity.max(agent.updated_at.as_str());
            }
        }
        let q = query.to_lowercase();
        let mut rows = families
            .into_values()
            .filter(|task| {
                if q.trim().is_empty() && project.is_none() {
                    return true;
                }
                let mut matches = project.is_none();
                let mut content = String::new();
                for a in std::iter::once(task.agent).chain(task.children.iter().copied()) {
                    if let Some(ws) = a
                        .workspace_id
                        .as_deref()
                        .and_then(|id| self.workspaces.rows.get(id))
                    {
                        matches |= Some(ws.project_id.as_str()) == project;
                        content.push_str(&format!(
                            "{} {} {} {} ",
                            ws.project_display_name,
                            ws.title(),
                            ws.branch(),
                            ws.labels.join(" ")
                        ));
                    }
                    content.push_str(&format!(
                        "{} {} {} {} ",
                        a.name(),
                        a.provider,
                        a.model(),
                        a.cwd
                    ));
                }
                let lower = content.to_lowercase();
                matches && q.split_whitespace().all(|word| lower.contains(word))
            })
            .collect::<Vec<_>>();
        for task in &mut rows {
            task.children.sort_by_key(|a| &a.created_at);
        }
        rows.sort_by(|a, b| {
            if oldest {
                a.activity.cmp(b.activity)
            } else {
                b.activity.cmp(a.activity)
            }
        });
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn board_promotes_nested_requests_and_preserves_cycles() {
        let mut d = Directory::default();
        d.agents
            .put(&json!({"id":"a","title":"parent","status":"running"}));
        d.agents
            .put(&json!({"id":"b","parentAgentId":"a","title":"child"}));
        d.agents.put(
            &json!({"id":"c","parentAgentId":"b","provider":"Claude","pendingPermissions":[{}]}),
        );
        d.agents.put(&json!({"id":"d","parentAgentId":"e"}));
        d.agents.put(&json!({"id":"e","parentAgentId":"d"}));
        let result = d.board(None, "child claude", false);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].bucket, Bucket::Input);
        assert_eq!(result[0].children.len(), 2);
        assert_eq!(d.board(None, "", false).len(), 3);
    }
}
