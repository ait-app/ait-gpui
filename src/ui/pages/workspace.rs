//! The settings tab follows the current workspace. Host-wide settings and
//! repository configuration have independent pages and authority checks.
use super::*;

fn access(ws: &Workspace, guest: bool) -> (&'static str, &'static str, Option<&'static str>) {
    let (level, writes, tools) = if ws.read_only || ws.sandbox.as_deref() == Some("read_only") {
        (
            tr("Read-only"),
            tr("Temp files and provider state only"),
            Some(tr(
                "Queries, collaboration and local workspace agent management",
            )),
        )
    } else if ws.sandbox.as_deref() == Some("worktree_writes") {
        (
            tr("Sandboxed worktree"),
            tr("Worktree, permitted Git data, temp files and provider state"),
            Some(tr("This host only")),
        )
    } else if ws.workspace_kind == "worktree" {
        (
            tr("Worktree"),
            tr("No extra restrictions outside the worktree"),
            None,
        )
    } else {
        (tr("Local"), tr("Host and agent defaults"), None)
    };
    (
        level,
        writes,
        if guest {
            Some(tr("No AIT MCP for guest agents"))
        } else {
            tools
        },
    )
}

fn description(p: Palette, heading: &str, detail: impl Into<String>) -> Div {
    col()
        .flex_1()
        .min_w(px(0.))
        .gap(px(3.))
        .child(title(heading.to_owned()).text_size(px(13.)))
        .child(
            div()
                .text_color(p.sub)
                .text_size(px(12.))
                .line_height(px(18.))
                .child(detail.into()),
        )
}

fn item(heading: &str, detail: impl Into<String>, p: Palette) -> Div {
    row()
        .w_full()
        .flex_shrink_0()
        .gap(px(10.))
        .px(px(14.))
        .py(px(10.))
        .when(language::rtl(), |s| s.flex_row_reverse())
        .child(description(p, heading, detail))
}

fn includes_workspace(row: &Value, workspace: &Workspace) -> bool {
    match row["resourceKind"].as_str() {
        Some("node") => true,
        Some("project") => row["resourceKey"] == workspace.project_id,
        Some("workspace") => row["resourceKey"] == workspace.id,
        _ => false,
    }
}

impl Desktop {
    pub(in crate::ui) fn open_workspace_settings(&mut self, w: &mut Window, cx: &mut Cx) {
        self.open_bot(w, cx);
        self.overview.workspace_shares = None;
        let request = uuid::Uuid::new_v4();
        self.overview.share_request = request;
        if !self.supports("share.list") {
            return;
        }
        let Some(ws) = self.workspace().cloned() else {
            return;
        };
        if !self.request("share.list", json!({}), move |s, reply, _, _| {
            if s.overview.share_request != request
                || s.workspace != ws.id
                || s.page != Page::Workspace
                || s.tab() != &Tab::WorkspaceSettings
            {
                return;
            }
            s.overview.workspace_shares = Some(checked(reply).and_then(|reply| {
                let rows = reply["shares"]
                    .as_array()
                    .ok_or_else(|| tr("Unavailable").to_owned())?;
                s.overview.groups = array(&reply, "groups").to_vec();
                Ok(rows
                    .iter()
                    .filter(|row| includes_workspace(row, &ws))
                    .cloned()
                    .collect())
            }));
        }) {
            self.overview.workspace_shares = Some(Err(tr("Unavailable").to_owned()));
        }
    }

    fn workspace_sharing(&self, ws: &Workspace, p: Palette, cx: &mut Cx) -> Div {
        let (role, detail) = match self.scope() {
            Scope::Owner => (
                tr("Your role · Host owner"),
                tr("Manage workspace, all agents, terminals and sharing"),
            ),
            Scope::Node => (
                tr("Your role · Guest"),
                tr("All workspaces, agents and terminals. Read-only bots and schedules."),
            ),
            Scope::Workspace => (
                tr("Your role · Guest"),
                tr(
                    "Edit files in scope. Control only agents and terminals created through this share.",
                ),
            ),
            Scope::Project => (
                tr("Your role · Guest"),
                tr("Create, rename and archive workspaces"),
            ),
        };
        let mut body = card(p).child(item(role, detail, p));
        if !self.supports("share.list") {
            return body;
        }
        let mut loaded = false;
        body = body.child(rule(p));
        match &self.overview.workspace_shares {
            None => body = body.child(field_row(p, tr("Sharing status"), tr("Loading…"))),
            Some(Err(_)) => {
                body = body.child(field_row(p, tr("Sharing status"), tr("Unavailable")))
            }
            Some(Ok(entries)) => {
                loaded = true;
                if entries.is_empty() {
                    body = body.child(field_row(p, tr("Sharing status"), tr("Not shared")));
                }
                for (i, entry) in entries.iter().enumerate() {
                    let origin = match entry["resourceKind"].as_str() {
                        Some("workspace") => tr("Workspace"),
                        Some("project") => tr("Project"),
                        _ => tr("Host"),
                    };
                    let name = entry["groupName"]
                        .as_str()
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| {
                            if entry["audience"] == "people" {
                                tr("Direct invitation")
                            } else {
                                tr("Group")
                            }
                        });
                    body = body.when(i > 0, |s| s.child(rule(p))).child(field_row(
                        p,
                        format!("{origin} · {name}"),
                        text(entry, "state"),
                    ));
                }
            }
        }
        let resource = json!({"resourceKind":"workspace","resourceKey":ws.id,"displayName":ws.title(),"projectName":ws.project_display_name});
        body.child(rule(p)).child(
            row()
                .w_full()
                .flex_wrap()
                .gap(px(6.))
                .px(px(12.))
                .py(px(8.))
                .child(
                    button("workspace-sharing", tr("Sharing"), cx, |s, w, cx| {
                        s.show_page(Page::Shares, w, cx)
                    })
                    .h(px(28.)),
                )
                .when(loaded && self.supports("share.set"), |r| {
                    r.child(
                        button(
                            "share-this-workspace",
                            tr("Share workspace…"),
                            cx,
                            move |s, w, cx| {
                                s.show_page(Page::Shares, w, cx);
                                s.share_audience(resource.clone(), w, cx);
                            },
                        )
                        .h(px(28.)),
                    )
                }),
        )
    }

    fn workspace_bot_controls(&self, p: Palette, cx: &mut Cx) -> Div {
        let owner = self.scope() == Scope::Owner;
        let state = &self.bot.data;
        let content = if !self.bot_enabled() {
            item(
                tr("Experimental workspace bot"),
                "Show bot controls on this desktop. Hiding them leaves existing bots running.",
                p,
            )
            .child(settings::switch(
                "workspace-show-bot",
                tr("Experimental workspace bot"),
                false,
                p,
                cx,
                |s, w, cx| {
                    s.services.prefs.borrow_mut().workspace_bots = true;
                    s.persist(cx);
                    s.open_bot(w, cx);
                    cx.refresh_windows();
                },
            ))
        } else if let Some(error) = &self.bot.error {
            item(tr("Unavailable"), error.clone(), p).child(button(
                "workspace-retry-bot",
                tr("Retry"),
                cx,
                |s, _, _| s.refresh_bot(),
            ))
        } else if !self.bot.loaded {
            field_row(p, tr("Workspace bot"), tr("Loading…"))
        } else if state.channel().is_empty() {
            item(tr("Workspace bot"), "No bot configured", p).when(owner, |r| {
                r.child(button(
                    "workspace-setup-bot",
                    tr("Set up bot"),
                    cx,
                    Self::configure_bot,
                ))
            })
        } else {
            let active = state.active();
            let execution = &state.info["execution"];
            let status = if active { tr("Active") } else { tr("Paused") };
            item(status, self.model_description(execution), p)
                .when(active, |r| {
                    r.child(
                        button("workspace-open-bot", tr("Open chat"), cx, |s, w, cx| {
                            s.open_tab(Tab::Bot, w, cx)
                        })
                        .h(px(27.)),
                    )
                })
                .child(tool(
                    "workspace-bot-config",
                    "settings",
                    tr("Settings"),
                    cx,
                    Self::bot_settings,
                ))
                .when(owner, |r| {
                    r.child(settings::switch(
                        "workspace-active-bot",
                        tr("Workspace bot"),
                        active,
                        p,
                        cx,
                        move |s, w, cx| s.toggle_workspace_bot(active, w, cx),
                    ))
                })
        };
        card(p).child(content)
    }

    pub(in crate::ui) fn workspace_settings_view(&self, p: Palette, cx: &mut Cx) -> AnyElement {
        let Some(ws) = self.workspace() else {
            return div().into_any_element();
        };
        let (level, writes, tools) = access(ws, self.scope() != Scope::Owner);
        let path = ws.cwd.clone();
        let identity = col()
            .w_full()
            .flex_shrink_0()
            .gap(px(4.))
            .child(
                row()
                    .gap(px(8.))
                    .child(title(ws.title().to_owned()).flex_1().text_size(px(19.)))
                    .child(tool(
                        "refresh-workspace-settings",
                        "refresh-cw",
                        tr("Reload"),
                        cx,
                        Self::open_workspace_settings,
                    )),
            )
            .child(muted(
                p,
                format!("{} · {}", self.connection.host(), ws.project_display_name),
            ))
            .child(
                row()
                    .w_full()
                    .gap(px(6.))
                    .child(muted(p, path.clone()).flex_1())
                    .child(tool(
                        "settings-copy-path",
                        "copy",
                        tr("Copy path"),
                        cx,
                        move |s, _, cx| s.copy(path.clone(), cx),
                    )),
            );
        let isolation = card(p)
            .child(item(tr("Agent file access"), writes, p))
            .when_some(tools, |r, hint| {
                r.child(rule(p)).child(item(tr("MCP tools"), hint, p))
            })
            .child(rule(p))
            .child(item(
                tr("Standalone terminals"),
                tr("Runs as the host user outside agent isolation"),
                p,
            ));
        let content = col()
            .w_full()
            .max_w(px(760.))
            .flex_shrink_0()
            .px(px(22.))
            .pt(px(16.))
            .pb(px(40.))
            .gap(px(5.))
            .child(identity)
            .child(section(p, &format!("{} · {level}", tr("Isolation level"))).child(isolation))
            .child(section(p, tr("Sharing status")).child(self.workspace_sharing(ws, p, cx)))
            .when(self.scope().host_access() && self.bot_supported(), |r| {
                r.child(section(p, tr("Workspace bot")).child(self.workspace_bot_controls(p, cx)))
            })
            .when(self.supports("project.config.read"), |r| {
                r.child(
                    section(p, tr("Project settings")).child(
                        card(p).child(
                            item("ait.json", tr("Project settings"), p).child(
                                button(
                                    "settings-project",
                                    tr("Open"),
                                    cx,
                                    Self::workspace_settings,
                                )
                                .h(px(28.)),
                            ),
                        ),
                    ),
                )
            });
        col()
            .id("workspace-settings")
            .size_full()
            .items_center()
            .overflow_y_scroll()
            .child(content)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_policy_precedence_matches_the_descriptor() {
        let mut ws: Workspace = serde_json::from_value(
            json!({"workspaceKind":"worktree","sandbox":"worktree_writes","readOnly":true}),
        )
        .unwrap();
        assert_eq!(access(&ws, false).0, "Read-only");
        assert_eq!(access(&ws, true).2, Some("No AIT MCP for guest agents"));
        ws.read_only = false;
        assert_eq!(access(&ws, false).0, "Sandboxed worktree");
        ws.sandbox = None;
        assert_eq!(access(&ws, false).0, "Worktree");
        ws.workspace_kind = "local".into();
        assert_eq!(access(&ws, false).0, "Local");
    }

    #[test]
    fn workspace_shares_include_only_the_matching_workspace_and_its_parents() {
        let ws = Workspace {
            id: "w".into(),
            project_id: "p".into(),
            ..Default::default()
        };
        for (kind, key, include) in [
            ("workspace", "w", true),
            ("workspace", "x", false),
            ("project", "p", true),
            ("project", "q", false),
            ("node", "", true),
            ("unknown", "w", false),
        ] {
            assert_eq!(
                includes_workspace(&json!({"resourceKind":kind,"resourceKey":key}), &ws),
                include
            );
        }
    }
}
