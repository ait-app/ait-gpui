use super::*;
mod native;

fn preview(data: &Value) -> String {
    array(data, "entries")
        .iter()
        .filter_map(|e| {
            let item = &e["item"];
            let role = match item["type"].as_str() {
                Some("user_message") => tr("You"),
                Some("assistant_message") => tr("Assistant"),
                Some("error") => tr("Error"),
                _ => return None,
            };
            let message = item["text"].as_str().or(item["message"].as_str())?;
            Some(format!(
                "**{role}** · {}\n\n{message}",
                timestamp(&text(e, "timestamp"))
            ))
        })
        .collect::<Vec<_>>()
        .join("\n\n---\n\n")
}
impl Desktop {
    pub(in crate::ui) fn load_history(&mut self, more: bool, _: &mut Window, cx: &mut Cx) {
        if !matches!(self.page, Page::Search | Page::History) {
            return;
        }
        let page = self.page;
        let native = self.overview.native_sessions && page == Page::History;
        let query = self.search.read(cx).value().trim().to_string();
        self.overview.request_generation += 1;
        let generation = self.overview.request_generation;
        if !more {
            self.overview.query = query.clone();
            self.overview.history.clear();
            self.overview.sessions.clear();
            self.overview.history_cursor = None;
        }
        let (method, params) = if native {
            let mut params = json!({"limit":120});
            if !query.is_empty() {
                params["query"] = json!(query);
            }
            ("provider.sessions.recent.list", params)
        } else {
            let mut params = json!({"includeObserved":true,"page":{"limit":50},"sort":[{"key":"updated_at","direction":"desc"}]});
            if !query.is_empty() {
                params["search"] = json!(query);
            }
            if more && let Some(cursor) = &self.overview.history_cursor {
                params["page"]["cursor"] = json!(cursor);
            }
            ("agent.history.get", params)
        };
        self.overview.loading = self.request(method, params, move |s, reply, _, _| {
            if s.page != page || s.overview.request_generation != generation {
                return;
            }
            let o = &mut s.overview;
            o.loading = false;
            match checked(reply) {
                Ok(data) => {
                    o.error = None;
                    if native {
                        o.sessions = array(&data, "entries").to_vec();
                        if o.sessions.is_empty()
                            && let Some(message) = array(&data, "providerErrors").first()
                        {
                            o.error = Some(text(message, "message"));
                        }
                    } else {
                        o.history.extend(array(&data, "entries").iter().cloned());
                        o.history_cursor =
                            data["pageInfo"]["nextCursor"].as_str().map(str::to_owned);
                    }
                }
                Err(e) => o.error = Some(e),
            }
        });
        cx.notify();
    }

    fn open_historical(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let Some(entry) = self.overview.history.get(index) else {
            return;
        };
        let row = &entry["agent"];
        let id = text(row, "id");
        let active = self.dir.agents.rows.contains_key(&id);
        if active {
            self.open_agent(&id, w, cx);
            return;
        }
        let Ok(a) = serde_json::from_value::<Agent>(row.clone()) else {
            return;
        };
        let title = a.name();
        let mut actions = vec![];
        if let Some(wid) = a.workspace_id.clone()
            && !self.dir.workspaces.rows.contains_key(&wid)
            && self.supports("workspace.recovery.inspect")
            && self.supports("workspace.recovery.restore")
        {
            actions.push(Choice::new(
                "folder-check",
                "Recover workspace",
                "Inspect availability",
                move |s, _, _| s.recover_workspace(&wid),
            ));
        }
        if a.persistence.is_object() && self.supports("agent.resume") {
            let handle = a.persistence.clone();
            actions.push(Choice::new(
                "rotate-ccw",
                "Resume session",
                "",
                move |s, _, _| {
                    s.rpc(
                        "agent.resume",
                        json!({"handle":handle}),
                        |s, data, w, cx| s.receive_agent(data, w, cx),
                    );
                },
            ));
        }
        if !a.cwd.is_empty()
            && a.writable()
            && self.supports("provider.sessions.recent.list")
            && self.supports("agent.import")
        {
            let provider = a.provider;
            let cwd = a.cwd;
            actions.push(Choice::new(
                "rotate-ccw-clock",
                tr("Find in native sessions"),
                provider_label(&provider).to_string(),
                move |s, w, cx| {
                    s.list_native(&provider, &cwd, None, "", w, cx);
                },
            ));
        }
        actions.extend(self.export_choice(&id));
        let aid = id.clone();
        actions.push(Choice::new(
            "copy",
            tr("Copy agent ID"),
            "",
            move |s, _, cx| s.copy(aid.clone(), cx),
        ));
        self.request(
            "agent.timeline.get",
            json!({"agentId":id,"limit":80,"direction":"tail"}),
            move |s, reply, w, cx| {
                let mut content = match checked(reply) {
                    Ok(data) => preview(&data),
                    Err(e) => e,
                };
                if content.is_empty() {
                    content = "No messages in this preview.".into();
                }
                s.reader(title, content, actions, w, cx);
            },
        );
    }

    fn recover_workspace(&mut self, wid: &str) {
        let params = json!({"workspaceId":wid});
        self.rpc(
            "workspace.recovery.inspect",
            params.clone(),
            move |s, d, w, cx| {
                let state = &d["state"];
                if state["kind"] != "recoverable" {
                    s.fail(
                        state["message"]
                            .as_str()
                            .unwrap_or("Cannot restore this workspace."),
                    );
                    return;
                }
                let name = text(state, "workspaceName");
                let mut details = text(state, "action").replace('_', " ");
                if let Some(branch) = state["branch"].as_str() {
                    details.push_str(&format!(" · {branch}"));
                }
                s.form(
                    format!("Recover “{name}”?"),
                    details,
                    tr("Restore"),
                    vec![],
                    w,
                    cx,
                    move |s, _, _, _| {
                        s.rpc(
                            "workspace.recovery.restore",
                            params.clone(),
                            |s, d, w, cx| {
                                let id = text(&d, "workspaceId");
                                if s.dir.workspaces.rows.contains_key(&id) {
                                    s.select_workspace(id, w, cx);
                                } else {
                                    s.connect(w, cx);
                                }
                                s.success("Workspace restored");
                            },
                        );
                        Ok(())
                    },
                );
            },
        );
    }

    pub(super) fn history(&self, p: Palette, cx: &mut Cx) -> Div {
        let native = self.overview.native_sessions && self.page == Page::History;
        let o = &self.overview;
        let rows = if native { &o.sessions } else { &o.history };
        let mut content = col().gap(px(14.)).child(
            row()
                .w_full()
                .gap(px(9.))
                .child(div().flex_1().min_w_0().child(Input::new(&self.search)))
                .child(primary("search-now", tr("Search"), cx, |s, w, cx| {
                    s.load_history(false, w, cx)
                })),
        );
        if self.page == Page::History && self.supports("provider.sessions.recent.list") {
            content = content.child(
                row().gap(px(7.)).children(
                    [(false, tr("Ait history")), (true, tr("Native sessions"))]
                        .into_iter()
                        .map(|(flag, name)| {
                            clickable(
                                ("history-source", flag as usize),
                                name,
                                cx,
                                move |s, w, cx| {
                                    s.overview.native_sessions = flag;
                                    s.load_history(false, w, cx);
                                },
                            )
                            .px(px(12.))
                            .h(px(30.))
                            .text_color(p.sub)
                            .hover(move |s| s.bg(p.hover))
                            .when(native == flag, |s| s.bg(p.tinted).text_color(p.accent))
                            .child(line(name))
                        }),
                ),
            );
        }
        if rows.is_empty() {
            return content.child(blank_page(
                p,
                "messages-square",
                if o.loading {
                    tr("Loading…")
                } else {
                    "No matching sessions"
                },
                if o.loading {
                    ""
                } else if native {
                    "No recent sessions were found to import."
                } else {
                    "Try another project or agent name."
                },
            ));
        }
        content = content.child(
            card(p).children(rows.iter().enumerate().map(|(i, row_data)| {
                let agent = if native { row_data } else { &row_data["agent"] };
                let archived = agent["archivedAt"].is_string();
                let provider = provider_label(
                    agent["provider"]
                        .as_str()
                        .or(agent["providerId"].as_str())
                        .unwrap_or_default(),
                );
                let name = agent["title"]
                    .as_str()
                    .or(agent["firstPromptPreview"].as_str())
                    .unwrap_or(tr("Untitled session"));
                let place = &row_data["project"];
                let ws = place["workspaceName"].as_str().unwrap_or_default();
                let project = place["projectName"]
                    .as_str()
                    .unwrap_or_else(|| filename(agent["cwd"].as_str().unwrap_or_default()));
                let date = if native {
                    &agent["lastActivityAt"]
                } else {
                    &agent["updatedAt"]
                };
                let desc = format!("{provider}  ·  {project}  {ws}");
                clickable(
                    ("history-entry", i),
                    format!("{name} · {desc}"),
                    cx,
                    move |s, w, cx| {
                        if native {
                            s.browse_native(i, w, cx);
                        } else {
                            s.open_historical(i, w, cx);
                        }
                    },
                )
                .h(px(65.))
                .w_full()
                .px(px(15.))
                .gap(px(12.))
                .rounded_none()
                .hover(move |s| s.bg(p.raised))
                .when(i > 0, |s| s.border_t_1().border_color(p.edge))
                .child(
                    icon(
                        if archived {
                            "archive"
                        } else if native {
                            "import"
                        } else {
                            "message-square"
                        },
                        16.,
                    )
                    .text_color(p.sub),
                )
                .child(
                    col()
                        .flex_1()
                        .gap(px(3.))
                        .child(title(label(name, 155)).text_size(px(13.5)))
                        .child(muted(p, desc)),
                )
                .when(archived, |s| s.child(muted(p, tr("Archived"))))
                .child(muted(p, friendly_date(date)))
                .child(icon("chevron-right", 13.).text_color(p.faint))
            })),
        );
        if o.history_cursor.is_some() && !native {
            content = content.child(row().justify_center().child(button(
                "more-history",
                if o.loading {
                    tr("Loading…")
                } else {
                    tr("Load more")
                },
                cx,
                |s, w, cx| {
                    if !s.overview.loading {
                        s.load_history(true, w, cx)
                    }
                },
            )));
        }
        content
    }
}
