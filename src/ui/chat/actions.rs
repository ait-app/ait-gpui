use super::*;

impl Desktop {
    pub(in crate::ui) fn tab_choices(&self) -> Vec<Choice> {
        let mut choices = vec![
            Choice::new(
                "square-pen",
                tr("New agent"),
                self.key_hint(Binding::NewAgent),
                Self::new_agent,
            ),
            Choice::new(
                "terminal",
                tr("New terminal"),
                self.key_hint(Binding::NewTerminal),
                Self::new_terminal,
            ),
            Choice::new(
                "notebook-pen",
                tr("Workspace notepad"),
                "Shared with this workspace",
                |s, w, cx| s.open_tab(Tab::Note, w, cx),
            ),
            Choice::new("files", tr("File explorer"), "", |s, w, cx| {
                s.toggle_panel(Panel::Files, w, cx)
            }),
            Choice::new("git-compare", tr("Changes"), "", |s, w, cx| {
                s.toggle_panel(Panel::Changes, w, cx)
            }),
            Choice::new("play", tr("Scripts"), "", |s, w, cx| {
                s.toggle_panel(Panel::Scripts, w, cx)
            }),
        ];
        if self.page == Page::Workspace {
            let current = self
                .split_id()
                .map(|_| self.view().is_some_and(|v| v.split_right));
            if current.is_some() {
                choices.push(Choice::new(
                    "x",
                    tr("Close split pane"),
                    "Leave the shell running",
                    Self::close_split,
                ));
            }
            for (right, icon, caption, binding) in [
                (
                    false,
                    "panel-bottom",
                    tr("Split pane down"),
                    Binding::SplitTerminal,
                ),
                (
                    true,
                    "panel-right",
                    tr("Split pane right"),
                    Binding::SplitRight,
                ),
            ] {
                if current != Some(right) {
                    choices.push(Choice::new(
                        icon,
                        caption,
                        self.key_hint(binding),
                        move |s, w, cx| s.arrange_split(right, w, cx),
                    ));
                }
            }
        }
        choices.push(Choice::new(
            "settings",
            tr("Workspace settings"),
            "Access, sharing and bot",
            |s, w, cx| s.open_tab(Tab::WorkspaceSettings, w, cx),
        ));
        if self.services.prefs.borrow().workspace_bots && self.scope().host_access() {
            choices.push(Choice::new(
                "bot",
                tr("Workspace bot"),
                "Manage work across this workspace",
                |s, w, cx| s.open_tab(Tab::Bot, w, cx),
            ));
        }
        if self.browser_available() {
            choices.push(Choice::new(
                "globe",
                tr("New browser tab"),
                self.browser_hint(),
                Self::new_browser,
            ));
        }
        if self.supports("daemon.config.get") && self.supports("terminal.create") {
            choices.insert(
                2,
                Choice::new(
                    "terminal",
                    tr("Open terminal with profile"),
                    "Choose a command on this host",
                    Self::launch_terminal_profile,
                ),
            );
        }
        if self.supports("agent.import") {
            choices.push(Choice::new(
                "import",
                tr("Import a session"),
                "From a provider",
                Self::import_session,
            ));
        }
        for a in self.dir.for_workspace(&self.workspace) {
            let tab = Tab::Agent(a.id.clone());
            let active = &tab == self.tab();
            choices.push(
                Choice::new(
                    "message-square",
                    a.name(),
                    provider_label(&a.provider),
                    move |s, w, cx| s.open_tab(tab.clone(), w, cx),
                )
                .selected(active),
            );
        }
        if let Some(view) = self.view() {
            for term in &view.terminals {
                let tab = Tab::Terminal(term.id.clone());
                let active = &tab == self.tab();
                choices.push(
                    Choice::new("terminal", term.name(), tr("Terminal"), move |s, w, cx| {
                        s.open_tab(tab.clone(), w, cx)
                    })
                    .selected(active),
                );
            }
            for item in view.editors.keys() {
                if let Tab::File(path) = item {
                    let tab = item.clone();
                    choices.push(
                        Choice::new("file", filename(path), path, move |s, w, cx| {
                            s.open_tab(tab.clone(), w, cx)
                        })
                        .selected(item == self.tab()),
                    );
                }
            }
        }
        choices
    }
    pub(in crate::ui) fn tab_picker(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.workspace().is_none() {
            self.new_agent(window, cx);
            return;
        }
        self.picker(tr("Open a tab"), self.tab_choices(), window, cx);
    }

    pub(in crate::ui) fn tab_menu(&mut self, tab: Tab, window: &mut Window, cx: &mut Cx) {
        let mut choices = vec![];
        match &tab {
            Tab::Agent(id) => {
                if let Some(agent) = self.dir.agents.rows.get(id) {
                    if agent.writable() {
                        let aid = id.clone();
                        let name = agent.name();
                        choices.push(Choice::new(
                            "pencil",
                            tr("Rename agent"),
                            agent.name(),
                            move |s, w, cx| {
                                let id = aid.clone();
                                s.form(
                                    tr("Rename agent"),
                                    "",
                                    tr("Rename"),
                                    vec![Field::new(tr("Name"), tr("Agent name")).value(&name)],
                                    w,
                                    cx,
                                    move |s, v, _, _| {
                                        if v[0].trim().is_empty() {
                                            return Err("Enter a name.".into());
                                        }
                                        s.rpc(
                                            "agent.update",
                                            json!({"agentId":id,"name":v[0].trim()}),
                                            |s, d, _, _| {
                                                s.dir.agents.put(&d["agent"]);
                                            },
                                        );
                                        Ok(())
                                    },
                                );
                            },
                        ));
                    }
                    let link = AgentLink {
                        server: self.host_id().to_owned(),
                        agent: id.clone(),
                    }
                    .url();
                    choices.push(Choice::new(
                        "link",
                        tr("Copy agent link"),
                        "Open this conversation in Ait GPUI",
                        move |s, _, cx| s.copy(link.clone(), cx),
                    ));
                    choices.extend(self.child_actions(agent));
                    choices.extend(self.export_choice(id));
                    if self.tab() == &tab {
                        if self.supports("agent.timeline.search") {
                            choices.push(Choice::new(
                                "search",
                                tr("Find in conversation"),
                                "Search your prompts and agent responses",
                                Self::find_message,
                            ));
                        }
                        if self.supports("agent.timeline.list_prompts") {
                            choices.push(Choice::new(
                                "list",
                                tr("Jump to prompt"),
                                "Browse prompts in this conversation",
                                Self::prompts,
                            ));
                        }
                    }
                    if self.tab() == &tab
                        && agent.writable()
                        && self.scope() == Scope::Owner
                        && self.supports("provider.usage.list")
                    {
                        choices.push(Choice::new(
                            "chart-no-axes-column",
                            tr("Agent account usage"),
                            "Limits for the account used by this session",
                            Self::agent_usage,
                        ));
                    }
                    if self.tab() == &tab && self.can_reload_provider() {
                        let requested = id.clone();
                        choices.push(Choice::new(
                            "refresh-cw",
                            tr("Reload agent"),
                            "Read the saved session from the provider",
                            move |s, w, cx| s.ask_reload_provider(requested.clone(), w, cx),
                        ));
                    }
                    if self.tab() == &tab && agent.writable() {
                        choices.push(Choice::new(
                            "sliders-horizontal",
                            tr("Configure agent"),
                            agent.model(),
                            Self::pick_options,
                        ));
                        if self.command_query().is_some() {
                            choices.push(Choice::new(
                                "command",
                                tr("Commands and skills"),
                                "",
                                Self::slash_commands,
                            ));
                        }
                        if self.supports("agent.side_question.history") {
                            choices.push(Choice::new(
                                "messages-square",
                                tr("Side questions"),
                                "BTW",
                                Self::side_history,
                            ));
                        }
                    }
                    if self.supports("agent.subagents.list") {
                        let parent = id.clone();
                        choices.push(Choice::new(
                            "network",
                            tr("Subagents"),
                            "",
                            move |s, _, _| s.agent_children(&parent),
                        ));
                    }
                    if self.supports("agent.provider_subagents.list") {
                        let parent = id.clone();
                        choices.push(Choice::new(
                            "network",
                            "Provider subagents",
                            "Inspect native event history",
                            move |s, _, _| s.provider_children(&parent),
                        ));
                    }
                    if self.supports("agent.fork_context") {
                        let fork = id.clone();
                        choices.push(Choice::new(
                            "git-fork",
                            "Fork into a new draft",
                            "Include conversation context",
                            move |s, _, _| s.fork(&fork, None),
                        ));
                    }
                    if let Some(parent) = agent.parent_agent_id.clone() {
                        choices.push(Choice::new(
                            "corner-left-up",
                            tr("Open parent agent"),
                            "",
                            move |s, w, cx| s.open_agent(&parent, w, cx),
                        ));
                    }
                    let aid = id.clone();
                    choices.push(Choice::new(
                        "copy",
                        tr("Copy agent ID"),
                        id,
                        move |s, _, cx| s.copy(aid.clone(), cx),
                    ));
                    if agent.capabilities["supportsArchive"] != false
                        && (agent.writable() || self.scope().host_access())
                    {
                        let aid = id.clone();
                        let name = agent.name();
                        choices.push(
                            Choice::new(
                                "archive",
                                tr("Archive agent"),
                                "Move to History",
                                move |s, w, cx| {
                                    let id = aid.clone();
                                    s.confirm(
                                        "Archive agent?",
                                        format!("Archive “{name}” and remove its active tab?"),
                                        tr("Archive"),
                                        w,
                                        cx,
                                        move |s, _, _| {
                                            let id = id.clone();
                                            s.rpc(
                                                "agent.archive",
                                                json!({"agentId":id}),
                                                move |s, _, w, cx| {
                                                    s.dir.agents.rows.remove(&id);
                                                    s.remove_agent(&id, w, cx);
                                                    s.success(tr("Agent archived"));
                                                },
                                            );
                                        },
                                    );
                                },
                            )
                            .danger(),
                        );
                    }
                }
            }
            Tab::Terminal(id) => choices.extend(self.terminal_choices(id)),
            Tab::File(path) | Tab::Changes(path) => {
                let reveal = path.clone();
                choices.push(Choice::new(
                    "file-search",
                    tr("Reveal in file tree"),
                    "Expand the parent folders",
                    move |s, w, cx| s.reveal_file(&reveal, w, cx),
                ));
                choices.extend(self.editor_choice(self.cwd(), Some(path)));
                let value = path.clone();
                choices.push(Choice::new(
                    "copy",
                    tr("Copy path"),
                    path,
                    move |s, _, cx| s.copy(value.clone(), cx),
                ));
                let path = path.clone();
                if matches!(tab, Tab::Changes(_)) {
                    choices.push(Choice::new(
                        "file-code",
                        tr("Open file"),
                        "",
                        move |s, w, cx| s.open_tab(Tab::File(path.clone()), w, cx),
                    ));
                }
            }
            _ => {}
        }
        if let Some(view) = self.view()
            && let Some(index) = view.tabs.iter().position(|t| t == &tab)
        {
            for (step, icon, name, keys) in [
                (
                    -1,
                    "arrow-left",
                    tr("Move tab left"),
                    self.key_hint(Binding::MoveTabLeft),
                ),
                (
                    1,
                    "arrow-right",
                    tr("Move tab right"),
                    self.key_hint(Binding::MoveTabRight),
                ),
            ] {
                if index
                    .checked_add_signed(step)
                    .is_some_and(|i| i < view.tabs.len())
                {
                    let moved = tab.clone();
                    choices.push(Choice::new(icon, name, keys, move |s, _, cx| {
                        s.move_tab(moved.clone(), step, cx)
                    }));
                }
            }
        }
        choices.push(Choice::new(
            "x",
            tr("Close tab"),
            self.key_hint(Binding::CloseTab),
            move |s, w, cx| s.close_tab(tab.clone(), w, cx),
        ));
        self.picker(tr("Tab actions"), choices, window, cx);
    }

    pub(in crate::ui) fn can_reload_provider(&self) -> bool {
        self.scope().host_access()
            && self.supports("agent.refresh")
            && self.speech.is_none()
            && !self
                .drafts
                .get(&self.draft_key)
                .is_some_and(|draft| draft.sending)
            && self.agent().is_some_and(|a| {
                a.writable()
                    // Directory snapshots deliberately redact persistence handles.
                    // The host resolves the saved transcript from the active id.
                    && (a.persistence.is_object() || a.capabilities["supportsSessionPersistence"] == true)
                    && !a.running()
                    && a.pending_permissions.is_empty()
                    && a.status() != "needs_input"
            })
    }

    fn ask_reload_provider(&mut self, id: String, w: &mut Window, cx: &mut Cx) {
        let explanation = "The host will stop this agent’s provider process and read its saved \
            transcript again. Unsaved provider state can be lost. Your draft stays in this window.";
        self.confirm(
            "Reload the saved provider session?",
            explanation,
            tr("Reload agent"),
            w,
            cx,
            move |s, w, cx| {
                if s.agent_id() != Some(id.as_str()) || !s.can_reload_provider() {
                    s.fail("The agent is busy or its saved session is unavailable.");
                    return;
                }
                let progress = s.progress(
                    tr("Reload agent").into(),
                    "Reading the provider’s saved session…",
                    w,
                    cx,
                );
                let agent = id.clone();
                let started = s.request(
                    "agent.refresh",
                    json!({"agentId":agent}),
                    move |s, result, w, cx| {
                        if s.in_progress(progress) {
                            s.dismiss(w, cx);
                        }
                        match checked(result) {
                            Ok(data) if data["agentId"] == agent => {
                                if s.dir.agents.rows.contains_key(&agent)
                                    && data["agent"]["id"] == agent
                                {
                                    s.dir.agents.put(&data["agent"]);
                                }
                                if s.agent_id() == Some(agent.as_str()) {
                                    s.load_timeline(false);
                                    s.success(tr("Reloaded agent"));
                                }
                            }
                            Ok(_) => s.fail("The host returned an unexpected agent."),
                            Err(e) => s.fail(e),
                        }
                    },
                );
                if !started {
                    s.dismiss(w, cx);
                }
            },
        );
    }

    pub(super) fn slash_commands(&mut self, _: &mut Window, _: &mut Cx) {
        let Some(params) = self.command_query() else {
            return;
        };
        let draft = self.draft_key.clone();
        self.rpc("agent.commands.list.v2", params, move |s, data, w, cx| {
            if s.draft_key != draft || s.page != Page::Workspace || s.modal.is_some() {
                return;
            }
            let mut choices = visible_commands(&data)
                .into_iter()
                .map(|c| {
                    let name = format!("/{}", text(c, "name").trim_start_matches('/'));
                    Choice::new(
                        if c["kind"] == "skill" {
                            "sparkles"
                        } else {
                            "command"
                        },
                        name.clone(),
                        text(c, "description"),
                        move |s, w, cx| {
                            let value = s.composer.read(cx).value();
                            let value =
                                format!("{name} {}", value.strip_prefix('/').unwrap_or(&value));
                            s.fill_composer(value, w, cx);
                        },
                    )
                })
                .collect::<Vec<_>>();
            if s.composer.read(cx).value().trim().is_empty() {
                for (command, name) in s.client_commands(&data, "") {
                    choices.push(Choice::new(
                        "command",
                        format!("/{name}"),
                        command.description(),
                        move |s, w, cx| {
                            s.fill_composer(format!("/{name} "), w, cx);
                            if command != Shortcut::Aside {
                                s.submit(w, cx);
                            }
                        },
                    ));
                }
            }
            if choices.is_empty() {
                s.success("This agent offers no commands.");
            } else {
                s.picker(tr("Commands and skills"), choices, w, cx);
            }
        });
    }

    fn agent_children(&mut self, parent: &str) {
        self.rpc(
            "agent.subagents.list",
            json!({"parentAgentId":parent}),
            |s, data, w, cx| {
                let mut choices = vec![];
                for child in array(&data, "agents") {
                    if let Some(id) = s.dir.agents.put(child) {
                        let a = &s.dir.agents.rows[&id];
                        choices.push(Choice::new(
                            "message-square",
                            a.name(),
                            a.observation["status"]
                                .as_str()
                                .unwrap_or_else(|| a.status()),
                            move |s, w, cx| s.open_agent(&id, w, cx),
                        ));
                    }
                }
                if choices.is_empty() {
                    s.success("No subagents in this session");
                } else {
                    s.picker(tr("Subagents"), choices, w, cx);
                }
            },
        );
    }

    fn import_session(&mut self, window: &mut Window, cx: &mut Cx) {
        let choices = self
            .catalog
            .entries
            .iter()
            .filter(|entry| entry["enabled"] != false && entry["supportsSessionImport"] != false)
            .map(|entry| {
                let provider = text(entry, "provider");
                Choice::new(
                    "cpu",
                    provider_label(&provider).to_owned(),
                    text(entry, "status"),
                    move |s, w, cx| {
                        let cwd = s.cwd().to_owned();
                        s.list_native(&provider, &cwd, Some(s.workspace.clone()), "", w, cx);
                    },
                )
            })
            .collect::<Vec<_>>();
        if choices.is_empty() {
            self.fail("No available provider supports session import.");
        } else {
            self.picker(tr("Import from provider"), choices, window, cx);
        }
    }

    pub(in crate::ui) fn receive_agent(&mut self, data: Value, window: &mut Window, cx: &mut Cx) {
        if let Some(id) = self
            .dir
            .agents
            .put(&data["agent"])
            .or_else(|| data["agentId"].as_str().map(str::to_owned))
        {
            if self.dir.agents.rows.contains_key(&id) {
                self.open_agent(&id, window, cx);
            } else {
                self.rpc("agent.get", json!({"agentId":id}), |s, d, w, cx| {
                    if let Some(id) = s.dir.agents.put(&d["agent"]) {
                        s.open_agent(&id, w, cx)
                    } else {
                        s.fail("Unable to open this session.")
                    }
                });
            }
        } else {
            self.fail("No agent was returned. Refresh the workspace.");
        }
    }
}
