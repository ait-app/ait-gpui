use super::{Agent, Directory};
use std::collections::BTreeSet;

impl Directory {
    /// An observed child has no writer. Only its managed owner may
    /// guide it, and nested children need a complete, current ancestry.
    pub fn child_owner(&self, child: &Agent) -> Option<&Agent> {
        let obs = &child.observation;
        if child.archived_at.is_some() || obs["health"] != "current" || obs["status"] != "running" {
            return None;
        }
        let root = obs["rootAgentId"].as_str()?;
        let owner = self.agents.rows.get(root)?;
        if owner.archived_at.is_some()
            || owner.status == "closed"
            || !owner.writable()
            || child.provider != owner.provider
        {
            return None;
        }
        let mut current = child.parent_agent_id.as_deref()?;
        let mut seen = BTreeSet::from([child.id.as_str()]);
        while current != root {
            if !seen.insert(current) || owner.capabilities["supportsDescendantControls"] != true {
                return None;
            }
            let parent = self.agents.rows.get(current)?;
            let state = &parent.observation;
            if parent.archived_at.is_some()
                || parent.provider != owner.provider
                || state["rootAgentId"] != root
                || state["health"] != "current"
                || state["status"] == "unknown"
            {
                return None;
            }
            current = parent.parent_agent_id.as_deref()?;
        }
        Some(owner)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn controls_require_verified_ownership_and_fresh_ancestry() {
        let mut dir = Directory::default();
        let o = json!({"rootAgentId":"r","status":"running","health":"current"});
        dir.agents.put(&json!({"id":"r","provider":"codex","management":"managed","capabilities":{"supportsChildGuide":true}}));
        dir.agents
            .put(&json!({"id":"c","provider":"codex","observation":o,"parentAgentId":"r"}));
        dir.agents
            .put(&json!({"id":"d","provider":"codex","observation":o,"parentAgentId":"c"}));
        let child = dir.agents.rows["d"].clone();
        assert!(dir.child_owner(&dir.agents.rows["c"]).is_some());
        assert!(dir.child_owner(&child).is_none());
        dir.agents.rows.get_mut("r").unwrap().capabilities["supportsDescendantControls"] =
            true.into();
        assert_eq!(dir.child_owner(&child).unwrap().id, "r");
        dir.agents.rows.get_mut("c").unwrap().observation["health"] = "stale".into();
        assert!(dir.child_owner(&child).is_none());
        let c = dir.agents.rows.get_mut("c").unwrap();
        c.observation["health"] = "current".into();
        c.parent_agent_id = Some("d".into());
        assert!(dir.child_owner(&child).is_none());
    }
}
