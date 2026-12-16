use super::*;

pub(super) fn switch(
    id: &'static str,
    name: &str,
    enabled: bool,
    p: Palette,
    cx: &mut Cx,
    action: impl Fn(&mut Desktop, &mut Window, &mut Cx) + 'static,
) -> Control {
    clickable(id, name.to_owned(), cx, action)
        .role(gpui::Role::Switch)
        .aria_toggled(enabled.into())
        .w(px(34.))
        .h(px(20.))
        .p(px(3.))
        .rounded_full()
        .flex_shrink_0()
        .bg(if enabled {
            p.green
        } else {
            p.faint.opacity(0.54)
        })
        .when(enabled, |s| s.justify_end())
        .child(div().size(px(14.)).bg(rgb(0xffffff)).rounded_full())
}
pub(super) fn setting_row(p: Palette, title: &str) -> Div {
    row()
        .when(language::rtl(), |s| s.flex_row_reverse())
        .w_full()
        .px(px(15.))
        .py(px(7.))
        .min_h(px(51.))
        .flex_shrink_0()
        .gap(px(7.))
        .text_color(p.ink)
        .child(div().flex_1().min_w_0().child(title.to_owned()))
}

impl Desktop {
    pub(in crate::ui) fn load_settings(&mut self) {
        if !self.scope().host_access() {
            return;
        }
        self.rpc("daemon.get_status", json!({}), |s, d, _, _| {
            s.overview.status = d
        });
        self.rpc("daemon.config.get", json!({}), |s, d, _, _| {
            s.overview.config = d["config"].clone()
        });
        if self.page == Page::Settings {
            self.load_providers(false);
        }
    }
    pub(in crate::ui) fn set_daemon(&mut self, patch: Value) {
        self.rpc(
            "daemon.config.set",
            json!({"config":patch}),
            |s, _, _, _| {
                s.success("Host settings updated");
                s.load_settings();
            },
        );
    }
    fn zoom_text(&mut self, delta: f32, cx: &mut Cx) {
        let mut prefs = self.services.prefs.borrow_mut();
        prefs.font_size = (prefs.font_size + delta).clamp(12., 20.);
        drop(prefs);
        self.persist(cx);
        cx.refresh_windows();
    }
    fn send_on_enter(&mut self, value: bool, cx: &mut Cx) {
        self.services.prefs.borrow_mut().submit_on_enter = value;
        self.composer
            .update(cx, |state, cx| state.set_submit_on_enter(value, cx));
        for view in self
            .services
            .windows
            .borrow()
            .iter()
            .filter_map(|v| v.upgrade())
        {
            if view.entity_id() != cx.entity_id() {
                view.read(cx)
                    .composer
                    .clone()
                    .update(cx, |state, cx| state.set_submit_on_enter(value, cx));
            }
        }
        self.persist(cx);
        cx.refresh_windows();
    }
    fn desktop_settings(&self, p: Palette, cx: &mut Cx) -> Div {
        let prefs = self.services.prefs.borrow();
        let submit = prefs.submit_on_enter;
        let modes = [
            (Appearance::System, tr("System")),
            (Appearance::Light, tr("Light")),
            (Appearance::Dark, tr("Dark")),
        ];
        let appearance = setting_row(p, tr("Appearance")).children(
            modes.into_iter().enumerate().map(|(i, (mode, name))| {
                clickable(("appearance", i), name, cx, move |s, w, cx| {
                    s.set_theme(mode, w, cx);
                })
                .px(px(11.))
                .h(px(29.))
                .text_size(px(13.))
                .text_color(p.sub)
                .hover(move |s| s.bg(p.hover))
                .aria_selected(prefs.appearance == mode)
                .when(prefs.appearance == mode, |s| {
                    s.bg(p.tinted).text_color(p.accent)
                })
                .child(line(name))
            }),
        );
        let language =
            setting_row(p, tr("Language")).child(self.language_setting(prefs.language, cx));
        let size = setting_row(p, tr("Chat text size"))
            .child(tool(
                "font-smaller",
                "minus",
                tr("Smaller text"),
                cx,
                |s, _, cx| s.zoom_text(-1., cx),
            ))
            .child(line(format!("{:.0} px", prefs.font_size)))
            .child(tool(
                "font-larger",
                "plus",
                tr("Larger text"),
                cx,
                |s, _, cx| s.zoom_text(1., cx),
            ));
        let hint = if submit {
            tr("Shift + Enter for a new line").into()
        } else {
            shortcut(tr("Mod+Enter to send"))
        };
        let send = setting_row(p, tr("Send on Enter"))
            .child(muted(p, hint))
            .child(switch(
                "enter",
                tr("Send on Enter"),
                submit,
                p,
                cx,
                move |s, _, cx| s.send_on_enter(!submit, cx),
            ));
        let behavior = setting_row(p, tr("While an agent is running")).child(
            button(
                "default-behavior",
                prefs.active_turn.label(),
                cx,
                Self::pick_behavior,
            )
            .child(icon("chevron-down", 12.)),
        );
        let enabled = prefs.desktop_alerts;
        let alerts = setting_row(p, tr("Desktop notifications")).child(switch(
            "desktop-alerts",
            tr("Desktop notifications"),
            enabled,
            p,
            cx,
            move |s, w, cx| s.set_alerts(!enabled, w, cx),
        ));
        let online = setting_row(p, tr("Online service")).child(button(
            "go-online",
            tr("Manage…"),
            cx,
            Self::show_online,
        ));
        let panes = setting_row(p, tr("Sidebar and panel widths")).child(button(
            "reset-panes",
            tr("Reset"),
            cx,
            |s, _, cx| {
                let defaults = Preferences::default();
                let mut prefs = s.services.prefs.borrow_mut();
                prefs.sidebar = defaults.sidebar;
                prefs.panel = defaults.panel;
                drop(prefs);
                s.persist(cx);
                cx.refresh_windows();
            },
        ));
        let card = card(p)
            .child(appearance)
            .child(rule(p))
            .child(language)
            .child(rule(p))
            .child(size)
            .child(rule(p))
            .child(send)
            .child(rule(p))
            .child(behavior)
            .child(rule(p))
            .child(alerts);
        #[cfg(target_os = "macos")]
        let card = {
            let enabled = self.services.tray.borrow().is_some();
            card.child(rule(p)).child(
                setting_row(
                    p,
                    tr("Keep Ait in the menu bar after closing the last window"),
                )
                .child(switch(
                    "tray",
                    tr("Keep Ait in the menu bar after closing the last window"),
                    enabled,
                    p,
                    cx,
                    move |s, _, cx| s.set_tray(!enabled, cx),
                )),
            )
        };
        card.child(rule(p))
            .child(online)
            .child(rule(p))
            .child(panes)
            .child(rule(p))
            .child(
                setting_row(p, tr("Editor, terminal and reading width")).child(button(
                    "display-options",
                    tr("Customize…"),
                    cx,
                    Self::display_options,
                )),
            )
    }
    fn host_settings(&self, p: Palette, cx: &mut Cx) -> Div {
        let config = &self.overview.config;
        let mut host = card(p).child(
            setting_row(p, tr("Connected host"))
                .child(muted(p, self.connection.host()))
                .child(button("monitor", tr("Monitor"), cx, |s, w, cx| {
                    s.show_page(Page::Host, w, cx)
                })),
        );
        if self.local() && !cfg!(windows) {
            let daemon = &self.services.daemon;
            let owned = daemon.owned_pid();
            let address = daemon
                .address()
                .map(|a| a.to_string())
                .unwrap_or_else(|_| "Invalid listen address".into());
            let overridden = std::env::var_os("AIT_SERVER_LISTEN").is_some();
            let keep = self.services.prefs.borrow().keep_daemon;
            let process = setting_row(p, tr("Local daemon"))
                .child(muted(
                    p,
                    if owned.is_some() {
                        tr("Managed by this app")
                    } else {
                        tr("Externally managed")
                    },
                ))
                .when_some(owned, |s, pid| {
                    s.child(button(
                        "restart-daemon",
                        tr("Restart…"),
                        cx,
                        move |s, w, cx| s.restart_owned(pid, w, cx),
                    ))
                });
            let listen = setting_row(p, tr("Listen on next launch"))
                .child(muted(p, address))
                .when(!overridden, |s| {
                    s.child(button(
                        "edit-listen",
                        tr("Edit…"),
                        cx,
                        Self::listen_settings,
                    ))
                })
                .when(overridden, |s| s.child(muted(p, "AIT_SERVER_LISTEN")));
            let retain = setting_row(p, tr("Keep local daemon running after quit")).child(switch(
                "keep-daemon",
                tr("Keep local daemon running after quit"),
                keep,
                p,
                cx,
                move |s, _, cx| {
                    s.services.prefs.borrow_mut().keep_daemon = !keep;
                    s.persist(cx);
                    cx.refresh_windows();
                },
            ));
            host = host
                .child(rule(p))
                .child(process)
                .child(rule(p))
                .child(listen)
                .child(rule(p))
                .child(retain);
        } else if !self.local() && self.supports("server.restart") {
            let restart = button("restart-remote", tr("Restart…"), cx, |s, w, cx| {
                s.confirm(
                    "Restart the remote daemon?",
                    "This can interrupt other sessions and connected clients.",
                    tr("Restart"),
                    w,
                    cx,
                    |s, _, _| {
                        s.rpc(
                            "server.restart",
                            json!({"reason":"Requested from Ait GPUI"}),
                            |s, _, _, _| s.success("Restart requested"),
                        );
                    },
                );
            });
            host = host
                .child(rule(p))
                .child(setting_row(p, tr("Remote daemon")).child(restart));
        }
        for (key, name) in [
            ("promptSuggestions", tr("Prompt suggestions")),
            (
                "backgroundAgentNotifications",
                tr("Background agent notifications"),
            ),
            ("enableTerminalAgentHooks", tr("Terminal agent hooks")),
            (
                "autoArchiveAfterMerge",
                tr("Archive workspaces after merge"),
            ),
        ] {
            if let Some(value) = config[key].as_bool()
                && self.supports("daemon.config.set")
            {
                let setting = switch(key, name, value, p, cx, move |s, w, cx| {
                    let verb = if value { tr("Disable") } else { tr("Enable") };
                    let detail = format!("{verb} “{name}” for all clients connected to this host.");
                    s.form(
                        "Change host settings?",
                        detail,
                        tr("Apply"),
                        vec![],
                        w,
                        cx,
                        move |s, _, _, _| {
                            s.set_daemon(json!({(key):!value}));
                            Ok(())
                        },
                    );
                });
                host = host
                    .child(rule(p))
                    .child(setting_row(p, name).child(setting));
            }
        }
        if self.supports("daemon.config.set") {
            host = host.child(rule(p)).child(
                setting_row(p, tr("Agent profiles"))
                    .child(muted(
                        p,
                        format!("{} saved", array(config, "agentProfiles").len()),
                    ))
                    .child(button(
                        "manage-profiles",
                        tr("Manage…"),
                        cx,
                        Self::manage_profiles,
                    )),
            );
        }
        if self.supports("agent.skills.get_status") {
            host = host
                .child(rule(p))
                .child(setting_row(p, tr("Agent skills")).child(button(
                    "manage-skills",
                    tr("Manage…"),
                    cx,
                    Self::manage_skills,
                )));
        }
        if self.supports("daemon.config.set") {
            host = host.child(rule(p)).child(
                setting_row(p, tr("Terminal profiles"))
                    .child(muted(
                        p,
                        format!("{} saved", array(config, "terminalProfiles").len()),
                    ))
                    .child(button(
                        "manage-terminals",
                        tr("Manage…"),
                        cx,
                        Self::manage_terminal_profiles,
                    )),
            );
        }
        host.when(self.supports("daemon.config.set"), |s| {
            s.child(self.metadata_settings(p, cx))
        })
    }
    pub(super) fn settings(&self, p: Palette, cx: &mut Cx) -> Div {
        let mut shortcuts = card(p)
            .child(setting_row(p, tr("Keyboard shortcuts")).child(button(
                "change-shortcuts",
                tr("Customize…"),
                cx,
                Self::show_shortcuts,
            )))
            .child(rule(p));
        for command in [
            Binding::CommandPalette,
            Binding::NewWorkspace,
            Binding::NewAgent,
            Binding::NewTerminal,
            Binding::FindFile,
            Binding::Find,
            Binding::ToggleSidebar,
            Binding::TogglePanel,
            Binding::Save,
            Binding::CloseTab,
        ] {
            let hint = self.key_hint(command);
            shortcuts = shortcuts.child(field_row(
                p,
                command.label(),
                if hint.is_empty() {
                    tr("Not set").to_string()
                } else {
                    hint
                },
            ));
        }
        let bots = self.services.prefs.borrow().workspace_bots;
        let about = card(p)
            .child(field_row(p, "Ait GPUI", env!("CARGO_PKG_VERSION")))
            .child(field_row(
                p,
                tr("Daemon"),
                self.connection
                    .server
                    .as_ref()
                    .map(|s| s.version.clone())
                    .unwrap_or_default(),
            ))
            .child(rule(p))
            .child(
                setting_row(p, tr("Experimental workspace bot")).child(switch(
                    "experimental-bot",
                    tr("Experimental workspace bot"),
                    bots,
                    p,
                    cx,
                    move |s, _, cx| {
                        s.services.prefs.borrow_mut().workspace_bots = !bots;
                        s.persist(cx);
                        cx.refresh_windows();
                    },
                )),
            );
        col()
            .gap(px(5.))
            .child(section(p, tr("Desktop")).child(self.desktop_settings(p, cx)))
            .when(self.scope().host_access(), |s| {
                s.child(section(p, tr("Host settings")).child(self.host_settings(p, cx)))
                    .child(section(p, tr("Providers")).child(self.provider_settings(p, cx)))
            })
            .child(section(p, tr("Keyboard shortcuts")).child(shortcuts))
            .child(section(p, tr("About")).child(about))
    }
}
