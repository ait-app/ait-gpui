//! The same editor configures an uncreated bot or stages changes to a saved profile.
use super::*;

#[derive(Clone)]
pub(super) struct AccessEditor {
    host: BotCapabilities,
    access: BotAccess,
    target: Rc<TargetBot>,
}

enum TargetBot {
    Setup(Setup),
    Saved { channel: String, original: Value },
}

fn level_label(level: BotLevel) -> &'static str {
    match level {
        BotLevel::Observe => tr("Observe"),
        BotLevel::Assistant => tr("Assistant"),
        BotLevel::Manager => tr("Manager"),
    }
}

fn scope_label(scope: Option<ManagedAgents>) -> &'static str {
    match scope {
        None => tr("Off"),
        Some(ManagedAgents::Bot) => tr("Only agents the Bot started"),
        Some(ManagedAgents::All) => tr("All agents"),
    }
}

impl AccessEditor {
    pub(super) fn new_setup(s: &Desktop, setup: Setup, access: BotAccess) -> Self {
        Self {
            host: s.bot_capabilities(),
            access,
            target: Rc::new(TargetBot::Setup(setup)),
        }
    }

    pub(super) fn existing(s: &Desktop, original: &Value) -> Option<Self> {
        let host = s.bot_capabilities();
        Some(Self {
            host,
            access: BotAccess::read(original, host)?,
            target: Rc::new(TargetBot::Saved {
                channel: s.bot.data.channel().to_owned(),
                original: original.clone(),
            }),
        })
    }

    pub(super) fn level_label(&self) -> &'static str {
        self.access
            .level(self.host)
            .map(level_label)
            .unwrap_or(tr("Custom"))
    }

    fn changed(&self) -> bool {
        match &*self.target {
            TargetBot::Setup(_) => true,
            TargetBot::Saved { original, .. } => {
                BotAccess::read(original, self.host).as_ref() != Some(&self.access)
            }
        }
    }
}

impl Desktop {
    pub(super) fn bot_capabilities(&self) -> BotCapabilities {
        let split_groups = self.feature("workspace-bot-permission-groups-v1");
        BotCapabilities {
            split_groups,
            manage_scope: split_groups && self.feature("workspace-bot-manage-scope-v1"),
        }
    }

    pub(super) fn bot_access_summary(&self, access: &BotAccess) -> String {
        let mut lines = vec![String::new(), String::new()];
        let grants = access
            .groups
            .iter()
            .map(|group| group.replace('_', " "))
            .collect::<Vec<_>>();
        lines.push(grants.join(", "));
        if let Some(managed) = access.managed() {
            lines.push(format!(
                "{} · {}",
                tr("Prompt and configure agents"),
                scope_label(Some(managed))
            ));
            if managed == ManagedAgents::All {
                lines.push(
                    "This includes agents you started. They retain their own permissions.".into(),
                );
            }
        }
        if access.groups.contains("create_agents") || access.groups.contains("agents") {
            let modes = access
                .modes
                .iter()
                .filter_map(|(name, v)| Some(format!("{} · {}", provider_label(name), v.first()?)))
                .collect::<Vec<_>>();
            if modes.is_empty() {
                lines.push("No provider is allowed to start agents.".into());
            } else {
                lines.push(modes.join(", "));
            }
            if access.modes.iter().any(|(provider, modes)| {
                modes.iter().any(|id| {
                    self.catalog
                        .get(provider)
                        .and_then(|entry| {
                            array(entry, "modes").iter().find(|mode| mode["id"] == *id)
                        })
                        .is_none_or(unattended_mode)
                })
            }) {
                lines.push("Review the selected modes. Some are unavailable or permit commands without approval.".into());
            }
        }
        if access.groups.contains("scripts") || access.groups.contains("terminals") {
            lines.push("Commands can read host credentials and bypass bot limits.".into());
        }
        lines.join("\n")
    }

    pub(super) fn bot_tools(&mut self, draft: AccessEditor, w: &mut Window, cx: &mut Cx) {
        let editable = self.supports("bot.permissions.update");
        let presets = draft.clone();
        let mut rows = Vec::new();
        if editable && draft.changed() {
            let pending = draft.clone();
            let setup = matches!(draft.target.as_ref(), TargetBot::Setup(_));
            rows.push(Choice::new(
                "check",
                if setup {
                    tr("Apply to setup")
                } else {
                    tr("Save permissions")
                },
                draft.level_label(),
                move |s, w, cx| {
                    if let TargetBot::Setup(setup) = &*pending.target {
                        let mut next = setup.clone();
                        next.access = Some(pending.access.clone());
                        s.bot_setup(next, w, cx);
                    } else {
                        s.confirm_bot_access(pending.clone(), w, cx);
                    }
                },
            ));
        }
        rows.push(Choice::new(
            "sliders-horizontal",
            tr("What the Bot can do"),
            draft.level_label(),
            move |s, w, cx| {
                if editable {
                    s.bot_presets(presets.clone(), w, cx)
                } else {
                    s.bot_tools(presets.clone(), w, cx)
                }
            },
        ));
        let inspect = draft.clone();
        rows.push(
            Choice::new(
                "eye",
                tr("View agents, schedules and providers, and edit the notepad"),
                tr("Always on"),
                move |s, w, cx| s.bot_tools(inspect.clone(), w, cx),
            )
            .selected(true),
        );
        let mut grants = if draft.host.split_groups {
            vec![
                ("create_agents", tr("Create agents")),
                ("manage_agents", tr("Prompt and configure agents")),
                ("create_workspaces", tr("Create worktrees in this project")),
            ]
        } else {
            vec![("agents", tr("Create, prompt and configure agents"))]
        };
        grants.extend([
            ("stop", tr("Cancel and stop agents")),
            ("schedules", tr("Create and manage schedules")),
            ("scripts", tr("Run workspace scripts")),
            ("terminals", tr("Create and type into terminals")),
        ]);
        for (key, name) in grants {
            let next = draft.clone();
            let enabled = draft.access.groups.contains(key);
            let high_risk = matches!(key, "terminals" | "scripts");
            let scoped = draft.host.manage_scope && key == "manage_agents";
            let detail = if scoped {
                scope_label(draft.access.managed())
            } else if !enabled {
                tr("Off")
            } else if high_risk {
                tr("High risk")
            } else {
                tr("On")
            };
            let row = Choice::new("shield", name, detail, move |s, w, cx| {
                if editable && scoped {
                    return s.bot_manage_scope(next.clone(), w, cx);
                }
                let mut update = next.clone();
                if editable {
                    if enabled {
                        update.access.groups.remove(key);
                    } else {
                        update.access.groups.insert(key.into());
                    }
                }
                s.bot_tools(update, w, cx);
            })
            .selected(enabled);
            rows.push(if high_risk && enabled {
                row.danger()
            } else {
                row
            });
        }
        let count = draft.access.modes.len();
        rows.push(Choice::new(
            "cpu",
            tr("Agent permission modes"),
            format!("{count} providers configured"),
            move |s, w, cx| s.bot_limits(draft.clone(), w, cx),
        ));
        self.picker(tr("Tool access"), rows, w, cx);
    }

    fn bot_presets(&mut self, draft: AccessEditor, w: &mut Window, cx: &mut Cx) {
        let rows = BotLevel::ALL
            .into_iter()
            .map(|level| {
                let mut next = draft.clone();
                next.access.apply(level, next.host, &self.catalog);
                let detail = match level {
                    BotLevel::Observe => "Inspect work and use the notepad",
                    BotLevel::Assistant if draft.host.manage_scope => {
                        "Start and stop agents, manage own agents and schedules"
                    }
                    BotLevel::Assistant => "Start, stop and manage all agents and schedules",
                    BotLevel::Manager if draft.host.split_groups => {
                        "Manage all agents, create worktrees and run scripts"
                    }
                    BotLevel::Manager => "Manage all agents and run scripts",
                };
                Choice::new("shield", level_label(level), detail, move |s, w, cx| {
                    s.bot_tools(next.clone(), w, cx)
                })
                .selected(draft.access.level(draft.host) == Some(level))
            })
            .collect();
        self.picker(tr("What the Bot can do"), rows, w, cx);
    }

    fn bot_manage_scope(&mut self, draft: AccessEditor, w: &mut Window, cx: &mut Cx) {
        let rows = [None, Some(ManagedAgents::Bot), Some(ManagedAgents::All)]
            .into_iter()
            .map(|scope| {
                let mut next = draft.clone();
                next.access.set_managed(scope);
                Choice::new(
                    "shield",
                    scope_label(scope),
                    if scope == Some(ManagedAgents::All) {
                        "Includes agents you started"
                    } else {
                        ""
                    },
                    move |s, w, cx| s.bot_tools(next.clone(), w, cx),
                )
                .selected(scope == draft.access.managed())
            })
            .collect();
        self.picker(tr("Prompt and configure agents"), rows, w, cx);
    }

    fn confirm_bot_access(&mut self, draft: AccessEditor, w: &mut Window, cx: &mut Cx) {
        let summary = self.bot_access_summary(&draft.access);
        self.form(tr("Save permissions"),format!("Changes take effect on the next bot turn.{summary}"),tr("Save"),vec![],w,cx,move |s,_,_,_|{
            let draft=draft.clone();
            // Ait does not offer compare-and-set for permission profiles. Fetch
            // just before saving to detect edits made while the picker was open.
            s.bot_query("bot.get",json!({"workspaceId":s.workspace}),move |s,reply,_,_|{
                let TargetBot::Saved{channel,original}=&*draft.target else { return };
                let bot=&reply["bot"];
                if bot["workspaceId"]!=s.workspace || bot["builtinChannelId"]!=*channel || bot["permissions"]!=*original {
                    s.fail("The bot or its permissions changed. Review the latest settings before saving.");
                    s.refresh_bot();
                    return;
                }
                s.bot_change("bot.permissions.update",json!({"permissions":draft.access}),"Bot permissions saved");
            });
            Ok(())
        });
    }

    fn bot_limits(&mut self, draft: AccessEditor, w: &mut Window, cx: &mut Cx) {
        let mut rows = Vec::new();
        let editable = self.supports("bot.permissions.update");
        let names = self
            .catalog
            .entries
            .iter()
            .map(|entry| text(entry, "provider"))
            .filter(|v| !v.is_empty())
            .chain(draft.access.modes.keys().cloned())
            .collect::<BTreeSet<_>>();
        let back = draft.clone();
        rows.push(Choice::new(
            "arrow-left",
            tr("Tool access"),
            "",
            move |s, w, cx| s.bot_tools(back.clone(), w, cx),
        ));
        for name in names {
            let mode = draft
                .access
                .modes
                .get(&name)
                .and_then(|m| m.first())
                .map(String::as_str);
            let options = self
                .catalog
                .get(&name)
                .filter(|v| v["status"] == "ready" && v["enabled"] != false)
                .map(|v| array(v, "modes").to_vec())
                .unwrap_or_default();
            if mode.is_none() && options.is_empty() {
                continue;
            }
            let detail = match mode {
                Some(id) if !options.iter().any(|opt| opt["id"] == id) => {
                    format!("{} · {id}", tr("Unavailable"))
                }
                Some(id) => id.to_string(),
                None => tr("Blocked").into(),
            };
            let provider = provider_label(&name).to_string();
            let source = draft.clone();
            rows.push(Choice::new(
                "cpu",
                provider.clone(),
                detail,
                move |s, w, cx| {
                    if !editable {
                        return s.bot_tools(source.clone(), w, cx);
                    }
                    let mut blocked = source.clone();
                    let removed = blocked.access.modes.remove(&name).is_some();
                    let mut choices = vec![
                        Choice::new("ban", tr("Blocked"), "", move |s, w, cx| {
                            s.bot_tools(blocked.clone(), w, cx)
                        })
                        .selected(!removed),
                    ];
                    for option in &options {
                        let id = text(option, "id");
                        if id.is_empty()
                            || option["isSelectable"] == false
                            || option["enabled"] == false
                        {
                            continue;
                        }
                        let mut next = source.clone();
                        let current = next.access.modes.insert(name.clone(), vec![id.clone()]);
                        let label = option["label"].as_str().unwrap_or(&id);
                        let danger = unattended_mode(option);
                        let choice = Choice::new(
                            "shield",
                            label,
                            if danger { tr("High risk") } else { &id },
                            move |s, w, cx| s.bot_tools(next.clone(), w, cx),
                        )
                        .selected(current.as_ref().and_then(|m| m.first()) == Some(&id));
                        choices.push(if danger { choice.danger() } else { choice });
                    }
                    s.picker(provider.clone(), choices, w, cx);
                },
            ));
        }
        self.picker(tr("Agent permission modes"), rows, w, cx);
    }
}
