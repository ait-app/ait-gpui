use super::*;

impl Desktop {
    pub(in crate::ui) fn load_scripts(&mut self) {
        if self.workspace().is_none() {
            return;
        }
        let id = self.workspace.clone();
        let params = json!({"workspaceId":id});
        self.rpc(
            "workspace.script.list",
            params.clone(),
            move |s, data, _, _| {
                if let Some(v) = s.views.get_mut(&id) {
                    v.scripts = array(&data, "scripts").to_vec();
                }
                if s.workspace == id
                    && let Tab::Script(name) = s.tab()
                {
                    s.load_script_run(name.clone());
                }
            },
        );
        if self.supports("workspace.setup.subscribe") {
            self.subscribe(
                Stream::Setup,
                "workspace.setup.subscribe",
                params,
                |s, data, _, _| {
                    s.view_mut().setup = data["snapshot"].clone();
                },
            );
        }
    }
    pub(in crate::ui) fn load_script_run(&mut self, name: String) {
        let id = self.workspace.clone();
        if self.view().is_none_or(|v| {
            !v.scripts
                .iter()
                .any(|r| r["scriptName"] == name && r["runId"].is_string())
        }) {
            return;
        }
        self.rpc(
            "workspace.script.run.get",
            json!({"workspaceId":id,"scriptName":name}),
            move |s, d, _, _| {
                if let Some(view) = s.views.get_mut(&id)
                    && d["run"].is_object()
                {
                    view.runs.insert(name, d["run"].clone());
                }
            },
        );
    }
    fn script_change(&mut self, name: &str, start: bool, args: Vec<String>) {
        let id = self.workspace.clone();
        let mut params = json!({"workspaceId":id,"scriptName":name});
        let method = if start {
            params["args"] = json!(args);
            "workspace.script.start"
        } else {
            "workspace.script.stop"
        };
        let name = name.to_owned();
        self.rpc(method, params, move |s, _, w, cx| {
            if s.workspace != id {
                return;
            }
            if start && s.page == Page::Workspace {
                s.open_tab(Tab::Script(name), w, cx);
            }
            s.load_scripts();
        });
    }
    fn run_script(&mut self, script: &Value, w: &mut Window, cx: &mut Cx) {
        let name = text(script, "scriptName");
        if script["lifecycle"] == "running" {
            self.confirm(
                "Stop script?",
                format!("End “{name}” in this workspace?"),
                tr("Stop"),
                w,
                cx,
                move |s, _, _| s.script_change(&name, false, vec![]),
            );
            return;
        }
        let args = script["acceptsArgs"] == true;
        let fields = if args {
            vec![Field::new(
                tr("Arguments"),
                "Optional space-separated arguments",
            )]
        } else {
            vec![]
        };
        self.form(
            format!("Run {name}?"),
            format!("Run this project’s script in {}.", self.cwd()),
            tr("Run"),
            fields,
            w,
            cx,
            move |s, v, _, _| {
                let args = if args {
                    shlex::split(&v[0]).ok_or("Check the quotes in the argument list.")?
                } else {
                    vec![]
                };
                s.script_change(&name, true, args);
                Ok(())
            },
        );
    }

    fn show_setup(&mut self, w: &mut Window, cx: &mut Cx) {
        let can_run = self.supports("workspace.setup.run");
        let setup = &self.view_mut().setup;
        let mut actions = vec![Choice::new("refresh-cw", tr("Refresh"), "", |s, _, _| {
            s.load_scripts()
        })];
        if can_run && setup["status"] == "blocked" {
            actions.push(
                Choice::new("play", "Trust and run…", "", |s, w, cx| {
                    s.confirm("Run workspace setup?", "Setup runs commands from this checkout on the host. Continue only if you trust this source.", "Trust and run", w, cx, |s, _, _| {
                        s.rpc("workspace.setup.run", json!({"workspaceId":s.workspace}), |s, response, _, _| {
                            if response["started"] == true {
                                s.success("Setup started");
                            } else {
                                s.fail("No setup job was started.");
                            }
                            s.load_scripts();
                        });
                    });
                })
                .danger(),
            );
        }
        let detail = &setup["detail"];
        let commands = array(detail, "commands")
            .iter()
            .map(|c| format!("{}  ·  {}", text(c, "status"), text(c, "command")))
            .collect::<Vec<_>>()
            .join("\n");
        let log = format!(
            "**{}**  {}\n\n~~~~\n{commands}\n{}\n~~~~",
            text(setup, "status"),
            text(setup, "error"),
            text(detail, "log")
        );
        self.reader(tr("Workspace setup"), log, actions, w, cx);
    }

    pub(super) fn scripts(&self, p: Palette, cx: &mut Cx) -> AnyElement {
        let Some(view) = self.view() else {
            return div().into_any_element();
        };
        let scripts = if view.scripts.is_empty() {
            self.workspace()
                .map(|ws| ws.scripts.as_slice())
                .unwrap_or_default()
        } else {
            &view.scripts
        };
        col()
            .size_full()
            .gap(px(4.))
            .p(px(9.))
            .child(
                row()
                    .h(px(31.))
                    .gap(px(5.))
                    .child(title(tr("Scripts")))
                    .child(spacer())
                    .when(self.supports("project.config.read"), |s| {
                        s.child(tool(
                            "project-settings",
                            "settings",
                            tr("Project settings"),
                            cx,
                            Self::workspace_settings,
                        ))
                    })
                    .child(tool(
                        "config",
                        "file-cog",
                        "Open ait.json",
                        cx,
                        |s, w, cx| s.open_tab(Tab::File("ait.json".to_string()), w, cx),
                    )),
            )
            .when(view.setup.is_object(), |s| {
                s.child(
                    clickable("setup", tr("Workspace setup"), cx, Self::show_setup)
                        .gap(px(6.))
                        .p(px(9.))
                        .border_1()
                        .border_color(p.edge)
                        .hover(move |s| s.bg(p.hover))
                        .child(icon("settings-2", 14.))
                        .child(line(tr("Workspace setup")).flex_1())
                        .child(muted(p, text(&view.setup, "status"))),
                )
            })
            .when(scripts.is_empty(), |s| {
                s.child(empty(
                    p,
                    "square-terminal",
                    "No scripts",
                    "Define scripts in your project’s ait.json to run them here.",
                ))
            })
            .child(
                col()
                    .id("script-list")
                    .overflow_y_scroll()
                    .w_full()
                    .gap(px(5.))
                    .children(scripts.iter().enumerate().map(|(i, script)| {
                        let name = text(script, "scriptName");
                        let label = name.clone();
                        let running = script["lifecycle"] == "running";
                        let status = if running {
                            "running"
                        } else if script["exitCode"] == 0 {
                            "finished"
                        } else if script["exitCode"].is_number() {
                            "failed"
                        } else {
                            "stopped"
                        };
                        let action = script.clone();
                        let details = if let Some(port) = script["port"].as_u64() {
                            format!("{} · {port}", text(script, "hostname"))
                        } else {
                            text(script, "type")
                        };
                        row()
                            .gap(px(4.))
                            .w_full()
                            .rounded(px(6.))
                            .h(px(51.))
                            .flex_shrink_0()
                            .hover(move |s| s.bg(p.hover))
                            .child(
                                clickable(("script", i), label.clone(), cx, move |s, w, cx| {
                                    s.open_tab(Tab::Script(name.clone()), w, cx)
                                })
                                .gap(px(8.))
                                .px(px(7.))
                                .h_full()
                                .flex_1()
                                .child(dot(p.state(status)))
                                .child(
                                    col()
                                        .flex_1()
                                        .child(title(label).text_size(px(13.)))
                                        .child(muted(p, details)),
                                ),
                            )
                            .child(
                                tool(
                                    ("run", i),
                                    if running { "square" } else { "play" },
                                    if running { tr("Stop") } else { tr("Run") },
                                    cx,
                                    move |s, w, cx| s.run_script(&action, w, cx),
                                )
                                .text_color(if running {
                                    p.danger
                                } else {
                                    p.accent
                                }),
                            )
                    })),
            )
            .into_any_element()
    }

    pub(in crate::ui) fn script_view(&self, name: &str, cx: &mut Cx) -> AnyElement {
        let p = Palette::new(cx);
        let view = self.view().unwrap();
        let script = view
            .scripts
            .iter()
            .find(|r| r["scriptName"] == name)
            .cloned();
        let run = view.runs.get(name).unwrap_or(&Value::Null);
        let status = text(run, "outcome");
        let label = name.to_owned();
        let output = text(run, "output");
        let copy = output.clone();
        col()
            .w_full()
            .flex_1()
            .overflow_hidden()
            .child(
                row()
                    .h(px(47.))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(p.edge)
                    .px(px(13.))
                    .gap(px(8.))
                    .child(icon("square-terminal", 15.))
                    .child(title(name.to_owned()).flex_1())
                    .child(dot(p.state(&status)))
                    .child(muted(p, status))
                    .when_some(run["exitCode"].as_i64(), |s, exit| {
                        s.child(muted(p, format!("Exit {exit}")))
                    })
                    .child(tool(
                        "refresh-script",
                        "refresh-cw",
                        tr("Refresh"),
                        cx,
                        move |s, _, _| s.load_script_run(label.clone()),
                    ))
                    .child(tool("copy-log", "copy", "Copy log", cx, move |s, _, cx| {
                        s.copy(copy.clone(), cx)
                    }))
                    .when_some(script, |s, script| {
                        s.child(button(
                            "run-script",
                            if script["lifecycle"] == "running" {
                                tr("Stop…")
                            } else {
                                tr("Run…")
                            },
                            cx,
                            move |s, w, cx| s.run_script(&script, w, cx),
                        ))
                    }),
            )
            .when(run["truncated"] == true, |s| {
                s.child(muted(p, "Only the latest output was retained by Ait.").m(px(10.)))
            })
            .when(output.is_empty(), |s| {
                s.child(empty(
                    p,
                    "scroll-text",
                    tr("No output"),
                    "Output from the latest run will appear here.",
                ))
            })
            .when(!output.is_empty(), |s| {
                s.child(
                    div()
                        .id("script-output")
                        .p(px(15.))
                        .w_full()
                        .flex_1()
                        .font_family(Theme::global(cx).mono_font_family.clone())
                        .overflow_scroll()
                        .text_size(Theme::global(cx).mono_font_size)
                        .line_height(Theme::global(cx).mono_font_size * 1.5)
                        .child(output),
                )
            })
            .into_any_element()
    }
}
