//! The bot itself and the agents it starts have separate permissions.
//! Host features determine the wire format, including the meaning of a missing scope.
use super::{Catalog, array, text};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default)]
pub struct BotCapabilities {
    pub split_groups: bool,
    pub manage_scope: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotLevel {
    Observe,
    Assistant,
    Manager,
}

impl BotLevel {
    pub const ALL: [Self; 3] = [Self::Observe, Self::Assistant, Self::Manager];

    fn groups(self, host: BotCapabilities) -> BTreeSet<String> {
        let mut groups = vec!["observe"];
        if self != Self::Observe {
            groups.extend(["stop", "schedules"]);
            if host.split_groups {
                groups.extend(["create_agents", "manage_agents"]);
            } else {
                groups.push("agents");
            }
        }
        if self == Self::Manager {
            groups.push("scripts");
            if host.split_groups {
                groups.push("create_workspaces");
            }
        }
        groups.into_iter().map(String::from).collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ManagedAgents {
    Bot,
    All,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAccess {
    pub groups: BTreeSet<String>,
    pub modes: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manage_scope: Option<ManagedAgents>,
    // Keep extensions from newer hosts on individual edits.
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

impl BotAccess {
    pub fn read(value: &Value, host: BotCapabilities) -> Option<Self> {
        let mut access: Self = serde_json::from_value(value.clone()).ok()?;
        access.groups.insert("observe".into());
        access.groups.remove("workspaces");
        if host.split_groups && access.groups.remove("agents") {
            access.groups.insert("create_agents".into());
            access.groups.insert("manage_agents".into());
        }
        // Never silently downgrade a restricted profile on an incompatible host.
        if !host.manage_scope && access.manage_scope == Some(ManagedAgents::Bot) {
            return None;
        }
        if !host.manage_scope {
            access.manage_scope = None;
        }
        Some(access)
    }

    pub fn managed(&self) -> Option<ManagedAgents> {
        (self.groups.contains("manage_agents") || self.groups.contains("agents"))
            .then_some(self.manage_scope.unwrap_or(ManagedAgents::All))
    }

    pub fn set_managed(&mut self, scope: Option<ManagedAgents>) {
        if let Some(scope) = scope {
            self.groups.insert("manage_agents".into());
            self.manage_scope = Some(scope);
        } else {
            self.groups.remove("manage_agents");
        }
    }

    pub fn level(&self, host: BotCapabilities) -> Option<BotLevel> {
        BotLevel::ALL.into_iter().find(|level| {
            self.groups == level.groups(host)
                && (!host.manage_scope
                    || match level {
                        BotLevel::Observe => true,
                        BotLevel::Assistant => self.managed() == Some(ManagedAgents::Bot),
                        BotLevel::Manager => self.managed() == Some(ManagedAgents::All),
                    })
        })
    }

    pub fn apply(&mut self, level: BotLevel, host: BotCapabilities, catalog: &Catalog) {
        self.groups = level.groups(host);
        self.manage_scope = if host.manage_scope {
            match level {
                BotLevel::Observe => self.manage_scope,
                BotLevel::Assistant => Some(ManagedAgents::Bot),
                BotLevel::Manager => Some(ManagedAgents::All),
            }
        } else {
            None
        };
        if level == BotLevel::Observe || !self.modes.is_empty() {
            return;
        }
        for provider in &catalog.entries {
            if provider["status"] != "ready" || provider["enabled"] == false {
                continue;
            }
            let name = text(provider, "provider");
            if !valid_id(&name) || self.modes.len() >= 32 {
                continue;
            }
            let mode = array(provider, "modes")
                .iter()
                .filter(|mode| {
                    mode["isSelectable"] != false
                        && mode["enabled"] != false
                        && !unattended_mode(mode)
                        && mode["id"].as_str().is_some_and(valid_id)
                })
                .min_by_key(|mode| mode["id"] != provider["defaultModeId"]);
            if let Some(mode) = mode {
                self.modes.insert(name, vec![text(mode, "id")]);
            }
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 128 && !id.chars().any(char::is_control)
}

/// Older snapshots omit the provider manifest's isUnattended flag.
pub fn unattended_mode(mode: &Value) -> bool {
    mode["isUnattended"] == true
        || mode["colorTier"] == "dangerous"
        || matches!(
            mode["id"].as_str(),
            Some("bypassPermissions" | "allow-all" | "full-access" | "full")
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const CURRENT: BotCapabilities = BotCapabilities {
        split_groups: true,
        manage_scope: true,
    };
    const PREVIOUS: BotCapabilities = BotCapabilities {
        split_groups: true,
        manage_scope: false,
    };

    #[test]
    fn capability_gates_scope_and_normalizes_pre_split_profiles() {
        let record = json!({"groups":["agents","stop","schedules","workspaces"],"modes":{}});
        let restored = BotAccess::read(&record, CURRENT).unwrap();
        assert_eq!(restored.managed(), Some(ManagedAgents::All));
        assert_eq!(restored.level(CURRENT), None);
        assert_eq!(restored.level(PREVIOUS), Some(BotLevel::Assistant));
        assert!(!restored.groups.contains("agents"));
        assert!(restored.groups.contains("create_agents"));
        assert!(!restored.groups.contains("workspaces"));
        let legacy = BotCapabilities::default();
        let mut access = BotAccess::read(&record, legacy).unwrap();
        access.apply(BotLevel::Manager, legacy, &Catalog::default());
        assert!(access.groups.contains("agents"));
        assert!(!access.groups.contains("create_workspaces"));
        assert!(
            serde_json::to_value(&access)
                .unwrap()
                .get("manageScope")
                .is_none()
        );
        assert_eq!(access.level(legacy), Some(BotLevel::Manager));
    }

    #[test]
    fn assistant_and_manager_differ_in_reach_and_neither_grants_terminals() {
        let mut access = BotAccess::default();
        for level in BotLevel::ALL {
            access.apply(level, CURRENT, &Catalog::default());
            assert_eq!(access.level(CURRENT), Some(level));
            assert!(!access.groups.contains("terminals"));
            assert_eq!(
                access.groups.contains("scripts"),
                level == BotLevel::Manager
            );
            match level {
                BotLevel::Observe => assert_eq!(access.managed(), None),
                BotLevel::Assistant => assert_eq!(access.managed(), Some(ManagedAgents::Bot)),
                BotLevel::Manager => assert_eq!(access.managed(), Some(ManagedAgents::All)),
            }
        }
        access.set_managed(None);
        assert_eq!(access.managed(), None);
        assert!(access.groups.contains("create_agents"));
        assert_eq!(access.level(CURRENT), None);
        access.set_managed(Some(ManagedAgents::Bot));
        assert_eq!(json!(access)["manageScope"], "bot");
        assert!(BotAccess::read(&json!(access), PREVIOUS).is_none());
    }

    #[test]
    fn presets_choose_the_default_attended_mode_or_first_safe_fallback() {
        let catalog = Catalog {
            entries: vec![
                json!({"provider":"ait-agent","status":"ready","enabled":true,"modes":[{"id":"read-only"},{"id":"review"}],"defaultModeId":"review"}),
                json!({"provider":"codex","status":"ready","enabled":true,"modes":[{"id":"full-access"},{"id":"ask"},{"id":"sandbox"}],"defaultModeId":"full-access"}),
                json!({"provider":"missing","status":"error","enabled":true,"modes":[{"id":"ask"}]}),
                json!({"provider":"disabled","status":"ready","enabled":false,"modes":[{"id":"ask"}]}),
                json!({"provider":"unattended","status":"ready","modes":[{"id":"full"},{"id":"bypassPermissions"},{"id":"skip","isUnattended":true},{"id":"other","colorTier":"dangerous"}]}),
            ],
        };
        let mut access = BotAccess::default();
        access.apply(BotLevel::Assistant, CURRENT, &catalog);
        assert_eq!(
            json!(access.modes),
            json!({"ait-agent":["review"],"codex":["ask"]})
        );
        access.modes.remove("codex");
        access.apply(BotLevel::Manager, CURRENT, &catalog);
        assert_eq!(json!(access.modes), json!({"ait-agent":["review"]}));
        access.apply(BotLevel::Observe, CURRENT, &catalog);
        assert_eq!(json!(access.modes), json!({"ait-agent":["review"]}));
    }

    #[test]
    fn individual_edits_preserve_unknown_permissions_and_reject_unknown_scope() {
        let mut record =
            json!({"groups":["observe","future"],"modes":{"offline":["ask"]},"futureField":true});
        let mut access = BotAccess::read(&record, CURRENT).unwrap();
        access.set_managed(Some(ManagedAgents::Bot));
        assert!(access.groups.contains("future"));
        assert_eq!(json!(access)["futureField"], true);
        assert_eq!(json!(access)["modes"], record["modes"]);
        record["manageScope"] = json!("unknown");
        assert!(BotAccess::read(&record, CURRENT).is_none());
    }
}
