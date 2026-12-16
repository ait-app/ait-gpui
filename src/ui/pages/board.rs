use super::*;

fn agent_meta(agent: &Agent) -> String {
    if agent.model().is_empty() {
        provider_label(&agent.provider).to_owned()
    } else {
        format!("{}  ·  {}", provider_label(&agent.provider), agent.model())
    }
}
fn bucket_name(bucket: Bucket) -> &'static str {
    match bucket {
        Bucket::Input => tr("Needs input"),
        Bucket::Running => tr("Running"),
        Bucket::Review => tr("Ready for review"),
        Bucket::Failed => tr("Failed"),
        Bucket::Done => tr("Done"),
    }
}

impl Desktop {
    fn board_project_filter(&mut self, w: &mut Window, cx: &mut Cx) {
        let mut options = vec![
            Choice::new("layers", tr("All projects"), "", |s, _, _| {
                s.overview.board_project = None
            })
            .selected(self.overview.board_project.is_none()),
        ];
        for p in self.dir.projects.rows.values() {
            let id = p.id.clone();
            options.push(
                Choice::new("folder", p.name(), &p.project_root_path, move |s, _, _| {
                    s.overview.board_project = Some(id.clone())
                })
                .selected(self.overview.board_project.as_deref() == Some(&p.id)),
            );
        }
        self.picker(tr("Filter by project"), options, w, cx);
    }

    fn task_card(&self, task: &BoardTask, narrow: bool, p: Palette, cx: &mut Cx) -> Control {
        let agent = task.agent;
        let id = agent.id.clone();
        let open = id.clone();
        let selected = self.overview.board_task.as_ref() == Some(&id);
        let place = agent
            .workspace_id
            .as_ref()
            .and_then(|wid| self.dir.workspaces.rows.get(wid));
        let project = place
            .map(|w| format!("{} / {}", w.project_display_name, w.title()))
            .unwrap_or_else(|| filename(&agent.cwd).to_string());
        let count = task.children.len();
        let working = task.children.iter().filter(|a| a.running()).count();
        let go = id.clone();
        col()
            .id(format!("task-{id}"))
            .test_support()
            .role(gpui::Role::Button)
            .aria_label(agent.name())
            .aria_selected(selected)
            .w_full()
            .rounded(px(9.))
            .flex_shrink_0()
            .bg(p.bg)
            .border_1()
            .border_color(if selected { p.accent } else { p.edge })
            .p(px(if narrow { 9. } else { 12. }))
            .gap(px(6.))
            .cursor_pointer()
            .hover(move |s| s.border_color(p.accent.opacity(0.6)))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.overview.board_task = if selected { None } else { Some(id.clone()) };
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, _, w, cx| s.tab_menu(Tab::Agent(go.clone()), w, cx)),
            )
            .child(
                row()
                    .gap(px(5.))
                    .w_full()
                    .when(!narrow, |s| {
                        s.child(icon("folder", 12.).text_color(p.faint))
                    })
                    .child(muted(p, project).flex_1().text_size(px(11.5)))
                    .child(
                        tool(
                            format!("open-{open}"),
                            "arrow-up-right",
                            tr("Open conversation"),
                            cx,
                            move |s, w, cx| s.open_agent(&open, w, cx),
                        )
                        .size(px(19.))
                        .text_color(p.faint),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(px(20.))
                    .line_clamp(2)
                    .child(label(&agent.name(), 110)),
            )
            .child(muted(p, agent_meta(agent)))
            .when(count > 0, |s| {
                s.child(
                    row()
                        .gap(px(5.))
                        .child(icon("network", 12.).text_color(p.sub))
                        .child(muted(
                            p,
                            if working > 0 {
                                format!("{count} subtasks · {working} running")
                            } else {
                                format!("{count} subtasks")
                            },
                        )),
                )
            })
            .child(
                row()
                    .gap(px(6.))
                    .pt(px(3.))
                    .w_full()
                    .when(task.bucket == Bucket::Input, |s| {
                        s.child(icon("shield-question-mark", 13.).text_color(p.orange))
                            .child(
                                muted(
                                    p,
                                    if narrow {
                                        tr("Needs input")
                                    } else {
                                        tr("Awaiting input")
                                    },
                                )
                                .text_color(p.orange),
                            )
                    })
                    .when(task.bucket == Bucket::Failed, |s| {
                        s.child(icon("circle-alert", 13.).text_color(p.danger))
                            .child(muted(p, tr("Failed")).text_color(p.danger))
                    })
                    .when(task.bucket == Bucket::Review, |s| {
                        s.child(dot(p.accent))
                            .child(muted(p, tr("Unread")).text_color(p.accent))
                    })
                    .when(matches!(task.bucket, Bucket::Running | Bucket::Done), |s| {
                        if narrow {
                            s.child(muted(p, bucket_name(task.bucket)).text_color(p.faint))
                        } else {
                            s.child(muted(p, self.connection.host()).text_color(p.faint))
                        }
                    })
                    .child(spacer())
                    .child(
                        muted(p, ago(task.activity))
                            .text_color(p.faint)
                            .flex_shrink_0(),
                    ),
            )
    }

    fn board_details(&self, task: &BoardTask, width: f32, p: Palette, cx: &mut Cx) -> Div {
        let agent = task.agent;
        let open = agent.id.clone();
        let workspace = agent
            .workspace_id
            .as_ref()
            .and_then(|id| self.dir.workspaces.rows.get(id));
        let caption = workspace
            .map(|ws| format!("{} / {}", ws.project_display_name, ws.title()))
            .unwrap_or_else(|| agent.cwd.clone());
        let approval = std::iter::once(agent)
            .chain(task.children.iter().copied())
            .find(|a| a.writable() && !a.pending_permissions.is_empty());
        let id = agent.id.clone();
        col()
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .bg(p.bg)
            .border_l_1()
            .border_color(p.edge)
            .child(
                row()
                    .h(px(46.))
                    .px(px(13.))
                    .flex_shrink_0()
                    .child(title(tr("Task details")))
                    .child(spacer())
                    .child(tool(
                        "dismiss-details",
                        "x",
                        tr("Close details"),
                        cx,
                        |s, _, _| s.overview.board_task = None,
                    )),
            )
            .child(
                col()
                    .id("task-details")
                    .overflow_y_scroll()
                    .p(px(15.))
                    .gap(px(13.))
                    .flex_1()
                    .child(
                        row()
                            .gap(px(6.))
                            .child(dot(p.state(agent.bucket().status())))
                            .child(muted(p, bucket_name(agent.bucket()))),
                    )
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(px(24.))
                            .child(agent.name()),
                    )
                    .child(muted(p, caption))
                    .when_some(workspace.filter(|ws| !ws.labels.is_empty()), |s, ws| {
                        s.child(
                            row()
                                .gap(px(5.))
                                .flex_wrap()
                                .children(ws.labels.iter().map(|name| self.label_chip(name))),
                        )
                    })
                    .child(muted(p, agent_meta(agent)))
                    .child(muted(p, friendly_date(&json!(agent.updated_at))))
                    .child(primary(
                        "open-task",
                        tr("Open conversation"),
                        cx,
                        move |s, w, cx| s.open_agent(&open, w, cx),
                    ))
                    .when_some(approval, |s, a| {
                        s.when_some(self.permission_view(a, p, cx), |s, prompt| s.child(prompt))
                    })
                    .when_some(agent.last_error.clone(), |s, message| {
                        s.child(
                            div()
                                .p(px(9.))
                                .rounded(px(7.))
                                .bg(p.removed)
                                .text_color(p.danger)
                                .child(message),
                        )
                    })
                    .when(!task.children.is_empty(), |s| {
                        s.child(rule(p)).child(title(tr("Subagents"))).children(
                            task.children.iter().map(|child| {
                                let id = child.id.clone();
                                clickable(
                                    format!("child-{id}"),
                                    child.name(),
                                    cx,
                                    move |s, w, cx| s.open_agent(&id, w, cx),
                                )
                                .p(px(7.))
                                .w_full()
                                .gap(px(6.))
                                .hover(move |s| s.bg(p.hover))
                                .child(icon("corner-down-right", 12.).text_color(p.faint))
                                .child(dot(p.state(child.bucket().status())))
                                .child(line(child.name()).flex_1())
                            }),
                        )
                    })
                    .when(
                        agent.requires_attention && agent.pending_permissions.is_empty(),
                        |s| {
                            s.child(button("mark-read", tr("Mark read"), cx, move |s, _, _| {
                                s.rpc(
                                    "agent.attention.clear",
                                    json!({"agentId":id}),
                                    |_, _, _, _| {},
                                );
                            }))
                        },
                    )
                    .when(
                        agent.writable()
                            && agent.running()
                            && agent.capabilities["supportsCancel"] != false,
                        |s| {
                            let id = agent.id.clone();
                            s.child(
                                button("stop-task", tr("Stop turn"), cx, move |s, w, cx| {
                                    let id = id.clone();
                                    s.confirm(
                                        "Stop this turn?",
                                        "The agent will stop its current work.",
                                        tr("Stop"),
                                        w,
                                        cx,
                                        move |s, _, _| {
                                            s.rpc(
                                                "agent.cancel",
                                                json!({"agentId":id}),
                                                |_, _, _, _| {},
                                            )
                                        },
                                    );
                                })
                                .text_color(p.danger),
                            )
                        },
                    ),
            )
    }

    pub(super) fn board(&self, width: f32, p: Palette, cx: &mut Cx) -> AnyElement {
        let o = &self.overview;
        let query = self.board_filter.read(cx).value();
        let tasks = self
            .dir
            .board(o.board_project.as_deref(), &query, o.board_oldest);
        let selected = tasks
            .iter()
            .find(|t| o.board_task.as_ref() == Some(&t.agent.id));
        if width < 725.
            && let Some(task) = selected
        {
            return self.board_details(task, width, p, cx).into_any_element();
        }
        let detail_width = if selected.is_some() {
            (width * 0.31).clamp(315., 405.)
        } else {
            0.
        };
        let compact = width - detail_width < 800.;
        let lane_width = ((width - detail_width - 68.) / 4.).max(162.);
        let waiting = tasks.iter().filter(|t| t.bucket == Bucket::Input).count();
        let project = o
            .board_project
            .as_ref()
            .and_then(|id| self.dir.projects.rows.get(id))
            .map_or(tr("All projects"), Project::name);
        let mut content = col()
            .flex_1()
            .h_full()
            .overflow_hidden()
            .bg(p.raised)
            .child(
                row()
                    .w_full()
                    .gap(px(10.))
                    .px(px(21.))
                    .pt(px(19.))
                    .pb(px(11.))
                    .flex_shrink_0()
                    .child(
                        col()
                            .flex_1()
                            .gap(px(4.))
                            .child(title(tr("Tasks")).text_size(px(25.)).line_height(px(32.)))
                            .child(muted(
                                p,
                                format!(
                                    "{} {}  ·  {waiting} awaiting input",
                                    tasks.len(),
                                    if tasks.len() == 1 { "task" } else { "tasks" }
                                ),
                            )),
                    )
                    .when(width - detail_width > 345., |s| {
                        s.child(
                            primary("start-task", tr("New agent"), cx, Self::new_agent)
                                .child(icon("plus", 14.)),
                        )
                    }),
            )
            .child(
                row()
                    .w_full()
                    .px(px(19.))
                    .py(px(9.))
                    .gap(px(9.))
                    .flex_shrink_0()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .max_w(px(340.))
                            .child(Input::new(&self.board_filter)),
                    )
                    .when(width - detail_width > 420., |s| {
                        s.child(
                            button(
                                "projects",
                                label(project, 21),
                                cx,
                                Self::board_project_filter,
                            )
                            .child(icon("chevron-down", 12.)),
                        )
                    })
                    .child(spacer())
                    .when(width - detail_width > 480., |s| {
                        s.child(
                            clickable(
                                "sort",
                                if o.board_oldest {
                                    tr("Oldest first")
                                } else {
                                    tr("Recently updated")
                                },
                                cx,
                                |s, _, _| s.overview.board_oldest = !s.overview.board_oldest,
                            )
                            .gap(px(6.))
                            .h(px(30.))
                            .px(px(8.))
                            .hover(move |s| s.bg(p.hover))
                            .child(icon("arrow-up-down", 13.).text_color(p.sub))
                            .when(!compact, |s| {
                                s.child(muted(
                                    p,
                                    if o.board_oldest {
                                        tr("Oldest first")
                                    } else {
                                        tr("Recently updated")
                                    },
                                ))
                            }),
                        )
                    }),
            );
        if tasks.is_empty() {
            content = content.child(empty(
                p,
                "layout-dashboard",
                if query.is_empty() {
                    tr("No active tasks")
                } else {
                    tr("No matching tasks")
                },
                tr("Start an agent or adjust the filters."),
            ));
        } else {
            content = content.child(
                row()
                    .id("lanes")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .px(px(17.))
                    .pb(px(12.))
                    .gap(px(11.))
                    .overflow_x_scroll()
                    .children(
                        [
                            (tr("Needs input"), p.orange),
                            (tr("Running"), p.blue),
                            (tr("Review"), p.accent),
                            (tr("Done"), p.faint),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (name, color))| {
                            let lane = tasks
                                .iter()
                                .filter(|task| task.bucket.lane() == i)
                                .collect::<Vec<_>>();
                            col()
                                .h_full()
                                .w(px(lane_width))
                                .flex_shrink_0()
                                .child(
                                    row()
                                        .px(px(4.))
                                        .gap(px(7.))
                                        .h(px(41.))
                                        .flex_shrink_0()
                                        .child(dot(color))
                                        .child(title(name).text_size(px(13.5)))
                                        .child(muted(p, lane.len().to_string())),
                                )
                                .child(
                                    col()
                                        .id(("lane", i))
                                        .gap(px(10.))
                                        .w_full()
                                        .flex_1()
                                        .overflow_y_scroll()
                                        .pb(px(14.))
                                        .px(px(2.))
                                        .when(lane.is_empty(), |s| {
                                            s.child(
                                                row()
                                                    .h(px(54.))
                                                    .w_full()
                                                    .justify_center()
                                                    .rounded(px(8.))
                                                    .border_1()
                                                    .border_color(p.edge.opacity(0.6))
                                                    .child(
                                                        muted(p, tr("No tasks"))
                                                            .text_color(p.faint),
                                                    ),
                                            )
                                        })
                                        .children(lane.into_iter().map(|task| {
                                            self.task_card(task, lane_width < 210., p, cx)
                                        })),
                                )
                        }),
                    ),
            );
        }
        row()
            .size_full()
            .overflow_hidden()
            .child(content)
            .when_some(selected, |s, t| {
                s.child(self.board_details(t, detail_width, p, cx))
            })
            .into_any_element()
    }
}
