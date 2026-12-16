use super::*;

fn when_label(cadence: &Value) -> String {
    if let Some(ms) = cadence["everyMs"].as_u64() {
        for (unit, div) in [
            ("d", 86_400_000),
            ("h", 3_600_000),
            ("m", 60_000),
            ("s", 1000),
            ("ms", 1),
        ] {
            if ms % div == 0 {
                return format!("{}{unit}", ms / div);
            }
        }
    }
    cadence["at"]
        .as_str()
        .or(cadence["expression"].as_str())
        .unwrap_or_default()
        .into()
}
fn parse_cadence(value: &str, zone: &str) -> Result<Value, String> {
    let value = value.trim();
    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(value) {
        return Ok(json!({"type":"once","at":at.to_rfc3339()}));
    }
    if value.split_whitespace().count() == 5 {
        let mut cadence = json!({"type":"cron","expression":value});
        if !zone.trim().is_empty() {
            cadence["timezone"] = json!(zone.trim());
        }
        return Ok(cadence);
    }
    for (unit, ms) in [
        ("ms", 1),
        ("s", 1_000),
        ("m", 60_000),
        ("h", 3_600_000),
        ("d", 86_400_000),
    ] {
        if let Some(interval) = value.strip_suffix(unit)
            && let Some(n) = interval
                .trim()
                .parse::<u64>()
                .ok()
                .and_then(|n| n.checked_mul(ms))
                .filter(|n| *n > 0)
        {
            return Ok(json!({"type":"every","everyMs":n}));
        }
    }
    Err(
        "Enter an interval such as 30m, five cron fields, or an ISO timestamp with a time zone."
            .into(),
    )
}
impl Desktop {
    pub(in crate::ui) fn load_schedules(&mut self) {
        if !self.overview.loading {
            self.overview_request("schedule.list", json!({}), |s, d| {
                s.overview.schedules = array(&d, "schedules").to_vec()
            });
        }
    }
    pub(super) fn new_schedule(&mut self, w: &mut Window, cx: &mut Cx) {
        let options = self
            .dir
            .sorted()
            .into_iter()
            .map(|ws| {
                let id = ws.id.clone();
                Choice::new(
                    "folder",
                    ws.title(),
                    &ws.project_display_name,
                    move |s, _, _| s.schedule_target(&id),
                )
            })
            .collect::<Vec<_>>();
        if options.is_empty() {
            self.new_workspace(w, cx);
            return;
        }
        self.picker("Choose a workspace", options, w, cx);
    }
    fn schedule_target(&mut self, workspace: &str) {
        let Some(ws) = self.dir.workspaces.rows.get(workspace) else {
            return;
        };
        let id = workspace.to_owned();
        self.rpc(
            "provider.snapshot.get",
            json!({"cwd":ws.cwd}),
            move |s, d, w, cx| {
                let Some(ws) = s.dir.workspaces.rows.get(&id) else {
                    return;
                };
                let mut options = vec![];
                for a in s
                    .dir
                    .for_workspace(&id)
                    .into_iter()
                    .filter(|a| a.writable())
                {
                    let target = json!({"type":"agent","agentId":a.id});
                    let id = id.clone();
                    let name = a.name();
                    options.push(Choice::new(
                        "message-square",
                        name.clone(),
                        format!("Existing agent · {}", provider_label(&a.provider)),
                        move |s, w, cx| {
                            s.schedule_editor(
                                json!({"workspaceId":id,"target":target}),
                                &name,
                                w,
                                cx,
                            );
                        },
                    ));
                }
                for entry in array(&d, "entries")
                    .iter()
                    .filter(|e| e["enabled"] != false && e["status"] == "ready")
                {
                    let config = Selection::for_provider(entry);
                    let title = format!("New {} agent", provider_label(&config.provider));
                    let target = json!({"type":"new-agent","config":config.config(&ws.cwd)});
                    let id = id.clone();
                    options.push(Choice::new(
                        "square-pen",
                        title.clone(),
                        config.model,
                        move |s, w, cx| {
                            s.schedule_editor(
                                json!({"workspaceId":id,"target":target}),
                                &title,
                                w,
                                cx,
                            );
                        },
                    ));
                }
                if options.is_empty() {
                    s.fail("No available agents or providers in this workspace.");
                } else {
                    s.picker("Schedule target", options, w, cx);
                }
            },
        );
    }
    fn schedule_editor(&mut self, data: Value, description: &str, w: &mut Window, cx: &mut Cx) {
        let existing = data["id"].is_string();
        let fields = vec![
            Field::new(tr("Name"), "Optional title").value(text(&data, "name")),
            Field::new(tr("Prompt"), "Task for the agent")
                .multiline()
                .value(text(&data, "prompt")),
            Field::new("When", "30m, 0 9 * * 1-5, or 2027-01-01T09:00:00+09:00")
                .value(when_label(&data["cadence"])),
            Field::new("Time zone for cron", "Host default, or Asia/Tokyo")
                .value(text(&data["cadence"], "timezone")),
            Field::new("Maximum runs", tr("Unlimited")).value(
                data["maxRuns"]
                    .as_u64()
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
            ),
        ];
        self.form(
            if existing {
                "Edit schedule"
            } else {
                tr("New schedule")
            },
            description,
            if existing { tr("Save") } else { tr("Create") },
            fields,
            w,
            cx,
            move |s, v, _, _| {
                if v[1].trim().is_empty() {
                    return Err("Enter a prompt.".into());
                }
                let cadence = parse_cadence(&v[2], &v[3])?;
                let mut params = json!({"prompt":v[1],"cadence":cadence});
                if !v[0].trim().is_empty() {
                    params["name"] = json!(v[0].trim());
                } else if existing {
                    params["name"] = Value::Null;
                }
                if !v[4].trim().is_empty() {
                    let Some(n) = v[4].trim().parse::<u32>().ok().filter(|n| *n > 0) else {
                        return Err("Maximum runs must be a positive integer.".into());
                    };
                    params["maxRuns"] = json!(n);
                } else if existing {
                    params["maxRuns"] = Value::Null;
                }
                let method = if existing {
                    params["scheduleId"] = data["id"].clone();
                    "schedule.update"
                } else {
                    params["workspaceId"] = data["workspaceId"].clone();
                    params["target"] = data["target"].clone();
                    params["runOnCreate"] = json!(false);
                    "schedule.create"
                };
                s.rpc(method, params, |s, _, _, _| {
                    s.success("Schedule saved");
                    s.load_schedules();
                });
                Ok(())
            },
        );
    }
    fn schedule_options(&mut self, i: usize, w: &mut Window, cx: &mut Cx) {
        let Some(schedule) = self.overview.schedules.get(i).cloned() else {
            return;
        };
        let mut choices = vec![];
        let id = text(&schedule, "id");
        let edit = schedule.clone();
        choices.push(Choice::new(
            "pencil",
            "Edit schedule",
            "",
            move |s, w, cx| s.schedule_editor(edit.clone(), "Update the prompt or timing.", w, cx),
        ));
        let logs = id.clone();
        choices.push(Choice::new(
            "rotate-ccw-clock",
            tr("Run history"),
            "",
            move |s, _, _| {
                s.rpc(
                    "schedule.logs",
                    json!({"scheduleId":logs}),
                    |s, d, w, cx| {
                        let rows = array(&d, "runs");
                        let content = rows
                            .iter()
                            .map(|r| {
                                format!(
                                    "**{}**  ·  {}\n\n{}\n{}",
                                    text(r, "status"),
                                    friendly_date(&r["startedAt"]),
                                    text(r, "output"),
                                    text(r, "error")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n\n---\n\n");
                        s.reader(
                            tr("Run history"),
                            if rows.is_empty() {
                                "No runs yet.".into()
                            } else {
                                content
                            },
                            vec![],
                            w,
                            cx,
                        );
                    },
                );
            },
        ));
        if let Some(agent) = schedule["target"]["agentId"].as_str().map(str::to_owned) {
            choices.push(Choice::new(
                "message-square",
                tr("Open agent"),
                "",
                move |s, w, cx| s.open_agent(&agent, w, cx),
            ));
        }
        for (method, label, icon) in [
            ("schedule.pause", tr("Pause"), "pause"),
            ("schedule.resume", tr("Resume"), "play"),
            ("schedule.run_once", tr("Run now"), "zap"),
            ("schedule.delete", tr("Delete"), "trash"),
        ] {
            if method == "schedule.pause" && schedule["status"] != "active"
                || method == "schedule.resume" && schedule["status"] != "paused"
            {
                continue;
            }
            let id = id.clone();
            let title = schedule["name"]
                .as_str()
                .unwrap_or("this schedule")
                .to_owned();
            let option = Choice::new(icon, label, "", move |s, w, cx| {
                let id = id.clone();
                s.form(
                    format!("{label} {title}?"),
                    if method == "schedule.run_once" {
                        "The agent will start a turn on this host."
                    } else {
                        ""
                    },
                    label,
                    vec![],
                    w,
                    cx,
                    move |s, _, _, _| {
                        s.rpc(method, json!({"scheduleId":id}), |s, _, _, _| {
                            s.load_schedules()
                        });
                        Ok(())
                    },
                );
            });
            choices.push(if method == "schedule.delete" {
                option.danger()
            } else {
                option
            });
        }
        self.picker("Schedule actions", choices, w, cx);
    }

    pub(super) fn schedules(&self, p: Palette, cx: &mut Cx) -> Div {
        let schedules = &self.overview.schedules;
        if schedules.is_empty() {
            return blank_page(
                p,
                "calendar-clock",
                if self.overview.loading {
                    tr("Loading…")
                } else {
                    "No schedules"
                },
                "Create a one-time or recurring prompt for a workspace.",
            );
        }
        col()
            .gap(px(10.))
            .children(schedules.iter().enumerate().map(|(i, schedule)| {
                let title = schedule["name"].as_str().unwrap_or("Scheduled prompt");
                let status = text(schedule, "status");
                let workspace = schedule["workspaceId"]
                    .as_str()
                    .and_then(|id| self.dir.workspaces.rows.get(id))
                    .map_or(tr("Workspace"), Workspace::title);
                let timing = when_label(&schedule["cadence"]);
                let next = friendly_date(&schedule["nextRunAt"]);
                clickable(
                    ("schedule", i),
                    format!("{title} · {timing}"),
                    cx,
                    move |s, w, cx| s.schedule_options(i, w, cx),
                )
                .w_full()
                .flex_shrink_0()
                .gap(px(13.))
                .p(px(16.))
                .border_1()
                .rounded(px(10.))
                .border_color(p.edge)
                .hover(move |s| s.bg(p.raised))
                .child(
                    icon(
                        if status == "active" {
                            "calendar-clock"
                        } else {
                            "calendar-days"
                        },
                        18.,
                    )
                    .text_color(if status == "active" {
                        p.accent
                    } else {
                        p.faint
                    }),
                )
                .child(
                    col()
                        .gap(px(5.))
                        .flex_1()
                        .child(super::title(title.to_owned()))
                        .child(line(label(&text(schedule, "prompt"), 160)).text_color(p.sub))
                        .child(muted(p, format!("{workspace}  ·  {timing}  ·  {status}"))),
                )
                .child(
                    col()
                        .gap(px(4.))
                        .child(muted(p, "Next run"))
                        .child(line(next).text_size(px(12.))),
                )
                .child(icon("ellipsis", 16.).text_color(p.sub))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedule_parser_rejects_unbounded_or_invalid_intervals() {
        assert_eq!(parse_cadence("2h", "").unwrap()["everyMs"], 7_200_000);
        assert_eq!(
            parse_cadence("0 9 * * 1-5", "Asia/Tokyo").unwrap()["timezone"],
            "Asia/Tokyo"
        );
        assert_eq!(
            parse_cadence("2027-01-01T09:00:00+09:00", "").unwrap()["type"],
            "once"
        );
        assert!(parse_cadence("0s", "").is_err());
        assert!(parse_cadence("18446744073709551615d", "").is_err());
    }
}
