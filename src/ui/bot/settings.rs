use super::*;
mod access;
use access::AccessEditor;

#[derive(Clone)]
struct Setup {
    selection: Selection,
    create: bool,
    clear_memory: bool,
    access: Option<BotAccess>,
    wake_all: bool,
}

#[derive(Clone, Copy)]
enum FieldKind {
    Provider,
    Model,
    Mode,
    Thinking,
}
impl FieldKind {
    fn value(self, choice: &Selection) -> &str {
        match self {
            Self::Provider => &choice.provider,
            Self::Model => &choice.model,
            Self::Mode => &choice.mode,
            Self::Thinking => &choice.thinking,
        }
    }
    fn options<'a>(self, catalog: &'a Catalog, s: &Selection) -> &'a [Value] {
        match self {
            Self::Provider => &catalog.entries,
            Self::Model | Self::Mode => catalog
                .get(&s.provider)
                .map(|p| {
                    array(
                        p,
                        if matches!(self, Self::Mode) {
                            "modes"
                        } else {
                            "models"
                        },
                    )
                })
                .unwrap_or_default(),
            Self::Thinking => s
                .model_info(catalog)
                .map(|m| array(m, "thinkingOptions"))
                .unwrap_or_default(),
        }
    }
    fn set(self, option: &Value, s: &mut Selection) {
        match self {
            Self::Provider => *s = Selection::for_provider(option),
            Self::Model => s.choose_model(option),
            Self::Mode => s.mode = text(option, "id"),
            Self::Thinking => s.thinking = text(option, "id"),
        }
    }
}

impl Desktop {
    fn bot_session_note(&self, provider: &str) -> String {
        let mut note = String::new();
        let Some(session) = self
            .catalog
            .get(provider)
            .map(|p| &p["botSession"])
            .filter(|v| v.is_object())
        else {
            return note;
        };
        if session["readOnlyMode"].is_null() {
            note.push_str("\n\nThis provider has no read-only mode. It may run commands or read host credentials outside the bot’s Ait permissions.");
        }
        if session["aitTools"] == false {
            note.push_str("\n\nThis provider cannot use Ait tools to coordinate work.");
        } else if session["toolPreapproval"] == false {
            note.push_str("\n\nAit tool calls that need approval are denied automatically. The bot may only be able to chat.");
        }
        if session["instructions"] == "turn_prefix" {
            note.push_str("\n\nThe provider receives bot instructions with each message.");
        }
        note
    }

    pub(in crate::ui) fn configure_bot(&mut self, w: &mut Window, cx: &mut Cx) {
        let create = self.bot.data.channel().is_empty();
        let selection = if create {
            self.selection.clone()
        } else {
            Selection::from_execution(&self.bot.data.info["execution"])
        };
        let access = (create && self.supports("bot.permissions.update")).then(|| {
            let mut access = BotAccess::default();
            access.apply(BotLevel::Assistant, self.bot_capabilities(), &self.catalog);
            access
        });
        self.bot_setup(
            Setup {
                access,
                wake_all: false,
                selection,
                create,
                clear_memory: false,
            },
            w,
            cx,
        );
    }

    fn bot_setup(&mut self, setup: Setup, w: &mut Window, cx: &mut Cx) {
        let controls_access = self.supports("bot.permissions.update");
        let mut rows = Vec::new();
        for (kind, name, icon) in [
            (FieldKind::Provider, tr("Provider"), "cpu"),
            (FieldKind::Model, tr("Model"), "box"),
            (FieldKind::Mode, tr("Permission mode"), "shield"),
            (FieldKind::Thinking, tr("Reasoning"), "brain"),
        ] {
            if controls_access && matches!(kind, FieldKind::Mode) {
                continue;
            }
            let value = kind.value(&setup.selection);
            let detail = if value.is_empty() {
                tr("Provider default")
            } else if matches!(kind, FieldKind::Model) {
                setup
                    .selection
                    .model_info(&self.catalog)
                    .and_then(|m| m["label"].as_str())
                    .unwrap_or(value)
            } else if matches!(kind, FieldKind::Provider) {
                provider_label(value)
            } else {
                value
            };
            let setup = setup.clone();
            rows.push(Choice::new(icon, name, detail, move |s, w, cx| {
                let options = kind.options(&s.catalog, &setup.selection);
                let mut choices = Vec::new();
                let provider = matches!(kind, FieldKind::Provider);
                if !provider {
                    let mut next = setup.clone();
                    kind.set(&Value::Null, &mut next.selection);
                    choices.push(Choice::new(
                        "circle-dashed",
                        tr("Provider default"),
                        "",
                        move |s, w, cx| s.bot_setup(next.clone(), w, cx),
                    ));
                }
                for opt in options {
                    if opt["enabled"] == false
                        || opt["isSelectable"] == false
                        || (provider && opt["status"] != "ready")
                    {
                        continue;
                    }
                    let id = text(opt, if provider { "provider" } else { "id" });
                    if id.is_empty() {
                        continue;
                    }
                    let mut next = setup.clone();
                    kind.set(opt, &mut next.selection);
                    let label = opt["label"].as_str().unwrap_or(&id);
                    choices.push(
                        Choice::new(icon, label, text(opt, "description"), move |s, w, cx| {
                            s.bot_setup(next.clone(), w, cx);
                        })
                        .selected(id == kind.value(&setup.selection)),
                    );
                }
                s.picker(name, choices, w, cx);
            }));
        }
        if let Some(access) = &setup.access {
            let draft = setup.clone();
            let editor = AccessEditor::new_setup(self, draft, access.clone());
            rows.push(Choice::new(
                "shield",
                tr("Tool access"),
                editor.level_label(),
                move |s, w, cx| {
                    s.bot_tools(editor.clone(), w, cx);
                },
            ));
        }
        if setup.create {
            if self.supports("bot.notifications.list") {
                let mut next = setup.clone();
                next.wake_all = !setup.wake_all;
                rows.push(Choice::new(
                    "bell",
                    tr("Wake the Bot for"),
                    if setup.wake_all {
                        tr("Everything in this workspace")
                    } else {
                        tr("Its own work (default)")
                    },
                    move |s, w, cx| s.bot_setup(next.clone(), w, cx),
                ));
            }
            let mut flipped = setup.clone();
            flipped.clear_memory = !setup.clear_memory;
            rows.push(
                Choice::new(
                    "eraser",
                    tr("Clear saved memory"),
                    if setup.clear_memory {
                        "Clear on setup"
                    } else {
                        "Keep existing memory"
                    },
                    move |s, w, cx| s.bot_setup(flipped.clone(), w, cx),
                )
                .selected(setup.clear_memory),
            );
        }
        let action = if setup.create {
            "Create bot"
        } else {
            "Save configuration"
        };
        let heading = if setup.create {
            "Set up workspace bot"
        } else {
            "Bot configuration"
        };
        let summary = self.model_description(&setup.selection.bot_execution());
        if !setup.selection.provider.is_empty() {
            rows.push(
                Choice::new("check", action, summary.clone(), move |s, w, cx| {
                    let mut params = json!({"execution":setup.selection.bot_execution()});
                    let mut body = summary.clone();
                    if controls_access {
                        params["execution"]["modeId"] = Value::Null;
                        body.push_str(&s.bot_session_note(&setup.selection.provider));
                    }
                    if setup.create {
                        params["clearMemory"] = json!(setup.clear_memory);
                        if let Some(access)=&setup.access {
                            params["permissions"]=json!(access);
                            body.push_str(&s.bot_access_summary(access));
                        } else {
                            body.push_str("\n\nHost defaults may allow the bot to start, prompt and stop agents and manage schedules.");
                        }
                        if s.supports("bot.notifications.list") {
                            params["wakeScope"]=json!(if setup.wake_all {"all"}else{"own"});
                            if setup.wake_all {
                                body.push_str("\n\nAll workspace notifications can wake this bot and increase model usage.");
                            }
                        }
                        if setup.clear_memory {
                            body.push_str("\n\nSaved memory will be deleted.");
                        }
                    } else {
                        body.push_str("\n\nReset the conversation to start using this model in an existing chat.");
                    }
                    s.form(heading, body, action, vec![], w, cx, move |s, _, _, _| {
                        s.bot_change(if setup.create { "bot.setup" } else { "bot.update" }, params.clone(), "Bot configuration saved");
                        Ok(())
                    });
                })
                .selected(false),
            );
        }
        self.picker(heading, rows, w, cx);
    }

    pub(in crate::ui) fn bot_settings(&mut self, w: &mut Window, cx: &mut Cx) {
        let bot = &self.bot.data;
        let owner = self.scope() == Scope::Owner;
        let active = bot.active();
        let execution = &bot.info["execution"];
        let configuration = self.model_description(execution);
        let mut rows = vec![
            Choice::new("cpu", "Configuration", configuration, move |s, w, cx| {
                if owner {
                    s.configure_bot(w, cx);
                } else {
                    let details = serde_json::to_string_pretty(&s.bot.data.info["execution"])
                        .unwrap_or_default();
                    s.reader("Configuration", details, vec![], w, cx);
                }
            }),
            Choice::new(
                "notebook-pen",
                tr("Memory"),
                if active && owner {
                    "Edit saved workspace memory"
                } else {
                    "View saved memory"
                },
                Self::bot_memory,
            ),
            Choice::new(
                "messages-square",
                tr("Channels"),
                "Connected services and reception settings",
                Self::bot_channels,
            ),
        ];
        if bot.info["permissions"].is_object() {
            let permissions = bot.info["permissions"].clone();
            rows.push(Choice::new(
                "shield",
                tr("Tool access"),
                "Inspect permissions and limits for new agents",
                move |s, w, cx| {
                    if let Some(editor) = AccessEditor::existing(s, &permissions) {
                        s.bot_tools(editor, w, cx);
                    } else {
                        let details =
                            serde_json::to_string_pretty(&permissions).unwrap_or_default();
                        s.reader(tr("Tool access"), details, vec![], w, cx);
                    }
                },
            ));
        }
        if owner {
            if let Some(scope) = bot.info["wakeScope"].as_str() {
                let all = scope == "all";
                rows.push(Choice::new(
                    "bell",
                    "Wake on notifications",
                    if all {
                        "Entire workspace"
                    } else {
                        "Only the bot’s own work"
                    },
                    move |s, w, cx| {
                        let options = [
                            ("own", "Only the bot’s own work"),
                            ("all", "Entire workspace"),
                        ]
                        .into_iter()
                        .map(|(value, name)| {
                            Choice::new(
                                "bell",
                                name,
                                "Can trigger additional model usage",
                                move |s, _, _| {
                                    s.bot_change(
                                        "bot.update",
                                        json!({"wakeScope":value}),
                                        "Notification scope saved",
                                    );
                                },
                            )
                            .selected(all == (value == "all"))
                        })
                        .collect();
                        s.picker("Wake on notifications", options, w, cx);
                    },
                ));
            }
            rows.push(if active {
                Choice::new(
                    "pause",
                    "Pause bot",
                    "Keep conversation history available",
                    |s, w, cx| {
                        s.confirm(
                            "Pause workspace bot?",
                            "This also pauses connected channels.",
                            tr("Pause"),
                            w,
                            cx,
                            |s, _, _| s.bot_change("bot.pause", json!({}), "Bot paused"),
                        );
                    },
                )
            } else {
                Choice::new(
                    "play",
                    "Resume bot",
                    "Resume conversations and configured channels",
                    |s, _, _| s.bot_change("bot.resume", json!({}), "Bot resumed"),
                )
            });
            if active
                && bot.builtin()
                && (self.supports("bot.context.reset") || self.supports("bot.conversation.reset"))
            {
                rows.push(Choice::new(
                    "rotate-ccw",
                    "Reset context",
                    "Start with a fresh session",
                    Self::reset_bot,
                ));
            }
            rows.push(
                Choice::new("trash", tr("Remove bot"), "Retain saved memory", |s, w, cx| {
                    s.confirm("Remove workspace bot?", "The bot and its channels will be retired. This removes access to their conversations. Saved memory is retained for the next setup.", tr("Remove"), w, cx, |s, _, _| {
                        s.bot_change("bot.remove", json!({}), "Bot removed")
                    });
                })
                .danger(),
            );
        }
        self.picker("Bot settings", rows, w, cx);
    }

    fn reset_bot(&mut self, w: &mut Window, cx: &mut Cx) {
        let shared = self.supports("bot.context.reset");
        let detail = if shared {
            "The bot will start a fresh context across its chats. This can cancel queued messages. Saved memory and recorded messages will remain."
        } else {
            "Start a fresh context for this conversation. This can cancel queued messages. Saved memory and recorded messages will remain."
        };
        self.confirm(
            "Reset bot context?",
            detail,
            tr("Reset"),
            w,
            cx,
            move |s, _, _| {
                if shared {
                    s.bot_change("bot.context.reset", json!({}), "Shared context reset");
                } else {
                    s.bot_change(
                        "bot.conversation.reset",
                        json!({"conversationId":s.bot.data.selected}),
                        "Context reset",
                    );
                }
            },
        );
    }

    fn bot_memory(&mut self, _: &mut Window, _: &mut Cx) {
        self.bot_query("bot.memory.get", json!({"workspaceId":self.workspace}), |s, data, w, cx| {
            let content = text(&data, "text");
            let revision = text(&data, "revision");
            if !s.bot.data.active() || s.scope() != Scope::Owner || revision.is_empty() {
                s.reader("Bot memory", if content.is_empty() { "No memory saved.".into() } else { content }, vec![], w, cx);
                return;
            }
            s.form("Bot memory", "This workspace’s memory is shared across bot sessions. Maximum size is 32 KiB.", tr("Save"), vec![Field::new(tr("Memory"), "Notes for the bot…").value(content).multiline()], w, cx, move |s, v, _, _| {
                let pending = v[0].clone();
                if pending.len() > 32 * 1024 || pending.contains('\0') {
                    return Err("Use at most 32 KiB of text with no null characters.".into());
                }
                let params = json!({"workspaceId":s.workspace,"expected":revision,"text":pending});
                let page = s.bot.id;
                let workspace = s.workspace.clone();
                if !s.request("bot.memory.update", params, move |s, response, w, cx| {
                    if let Err(e) = checked(response) {
                        if let Some(view) = s.views.get_mut(&workspace) {
                            view.unsaved_bot_memory = Some(pending);
                        }
                        if s.on_bot() && page == s.bot.id && s.modal.is_none() {
                            s.unsaved_bot_memory(w, cx);
                        }
                        s.fail(e);
                    } else {
                        if let Some(view) = s.views.get_mut(&workspace) {
                            view.unsaved_bot_memory = None;
                        }
                        s.success("Bot memory saved");
                    }
                }) {
                    return Err("Reconnect and try again.".into());
                }
                Ok(())
            });
        });
    }

    pub(super) fn unsaved_bot_memory(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(content) = self.view_mut().unsaved_bot_memory.clone() else {
            return;
        };
        let copy = content.clone();
        self.reader(
            "Memory could not be saved",
            content,
            vec![
                Choice::new("copy", "Copy my text", "", move |s, _, cx| {
                    s.copy(copy.clone(), cx)
                }),
                Choice::new("refresh-cw", "Load latest", "", Self::bot_memory),
                Choice::new("trash", "Discard recovery text", "", |s, w, cx| {
                    s.confirm(
                        "Discard unsaved bot memory?",
                        "Only this local recovery copy will be removed.",
                        tr("Discard"),
                        w,
                        cx,
                        |s, _, _| s.view_mut().unsaved_bot_memory = None,
                    )
                })
                .danger(),
            ],
            w,
            cx,
        );
    }
}
