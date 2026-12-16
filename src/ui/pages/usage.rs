use super::monitor::bar;
use super::*;

const GROUPS: [UsageGroup; 5] = [
    UsageGroup::Provider,
    UsageGroup::Model,
    UsageGroup::Day,
    UsageGroup::Source,
    UsageGroup::Outcome,
];

fn names(group: UsageGroup) -> (&'static str, &'static str) {
    match group {
        UsageGroup::Provider => (tr("By provider"), tr("Provider")),
        UsageGroup::Model => (tr("By model"), tr("Model")),
        UsageGroup::Day => (tr("By day"), tr("Day (UTC)")),
        UsageGroup::Source => (tr("By source"), tr("Source")),
        UsageGroup::Outcome => (tr("By outcome"), tr("Outcome")),
    }
}

impl Desktop {
    pub(in crate::ui) fn load_usage(&mut self) {
        self.usage_request(false);
    }
    pub(super) fn usage_request(&mut self, force: bool) {
        if !self.overview.loading {
            self.overview_request(
                "provider.usage.list",
                json!({"forceRefresh":force}),
                |s, d| {
                    s.overview.usage = array(&d, "providers").to_vec();
                    #[cfg(target_os = "macos")]
                    if let Some(tray) = s.services.tray.borrow_mut().as_mut() {
                        tray.update(s.host_id(), None, &s.overview.usage);
                    }
                    s.overview.usage.sort_by_key(|p| p["status"] != "available");
                },
            );
        }
        self.ledger();
    }

    pub(super) fn usage(&self, width: f32, p: Palette, cx: &mut Cx) -> Div {
        let o = &self.overview;
        let mut content = col().gap(px(12.));
        if self.supports("provider.usage.ledger") {
            content = content.child(self.usage_table(width, p, cx));
        }
        if o.usage.is_empty() {
            return content.child(blank_page(
                p,
                "chart-no-axes-column",
                if o.loading {
                    "Reading usage…"
                } else {
                    tr("No usage data")
                },
                "",
            ));
        }
        content.child(
            section(p, tr("Account limits")).children(o.usage.iter().map(|provider| {
                let windows = array(provider, "windows");
                let info = [text(provider, "accountLabel"), text(provider, "planLabel")]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                card(p)
                    .p(px(15.))
                    .gap(px(9.))
                    .child(
                        row()
                            .w_full()
                            .gap(px(10.))
                            .child(title(text(provider, "displayName")))
                            .child(muted(p, info).flex_1())
                            .child(muted(p, text(provider, "status"))),
                    )
                    .when_some(provider["error"].as_str(), |s, error| {
                        s.child(muted(p, error.to_owned()))
                    })
                    .children(windows.iter().map(|win| {
                        let pct = win["usedPct"].as_f64();
                        col()
                            .gap(px(6.))
                            .w_full()
                            .py(px(4.))
                            .child(
                                row()
                                    .w_full()
                                    .gap(px(6.))
                                    .child(muted(p, text(win, "label")).flex_1())
                                    .when(win["resetsAt"].is_string(), |s| {
                                        s.child(muted(
                                            p,
                                            format!("Resets {}", friendly_date(&win["resetsAt"])),
                                        ))
                                    })
                                    .child(line(
                                        pct.map(|v| format!("{v:.0}% used"))
                                            .unwrap_or_else(|| "—".into()),
                                    )),
                            )
                            .when_some(pct, |s, pct| {
                                s.child(bar(
                                    p,
                                    pct as f32 / 100.,
                                    if pct >= 90. {
                                        p.danger
                                    } else if pct >= 70. {
                                        p.orange
                                    } else {
                                        p.accent
                                    },
                                ))
                            })
                    }))
            })),
        )
    }
}

fn totals(entry: &UsageRow) -> String {
    format!(
        "**Calls**   {}  ·  {} failed\n\n**Requests**   {}\n\n\
        **Tokens**\n\n\
        - Input excluding cache   {}\n\
        - Output including reasoning   {}\n\
        - Cache read   {}\n\
        - Cache write   {}\n\n\
        **Provider-reported cost**   {}\n\n\
        Cost data available for {} of {} requests.\n\n\
        Token totals are incomplete for {} calls and missing for {}.",
        entry.calls,
        entry.failed_calls,
        entry.requests,
        entry.tokens(entry.input_tokens, false),
        entry.tokens(entry.output_tokens, false),
        entry.tokens(entry.cache_read_tokens, false),
        entry.tokens(entry.cache_write_tokens, false),
        entry.cost(false),
        entry.cost_reported_requests,
        entry.requests,
        entry.lower_bound_calls,
        entry.missing_calls
    )
}

impl Desktop {
    fn ledger(&mut self) {
        if !self.supports("provider.usage.ledger") {
            return;
        }
        let (id, params) = self
            .overview
            .ledger
            .begin(chrono::Utc::now().timestamp_millis());
        if !self.request("provider.usage.ledger", params, move |s, result, _, _| {
            s.overview.ledger.finish(id, checked(result));
        }) {
            self.overview
                .ledger
                .finish(id, Err("Connect to the host to read usage.".into()));
        }
    }

    fn choose_usage_group(&mut self, w: &mut Window, cx: &mut Cx) {
        let choices = GROUPS
            .into_iter()
            .map(|group| {
                let (name, _) = names(group);
                Choice::new("chart-no-axes-column", name, "", move |s, _, _| {
                    s.overview.ledger.group = group;
                    s.ledger();
                })
                .selected(self.overview.ledger.group == group)
            })
            .collect();
        self.picker(tr("Token usage"), choices, w, cx)
    }

    fn usage_table(&self, width: f32, p: Palette, cx: &mut Cx) -> Div {
        let ledger = &self.overview.ledger;
        let (label, group) = names(ledger.group);
        let controls = row()
            .gap(px(8.))
            .when(width >= 515., |s| {
                s.child(title(tr("Token usage")).text_size(px(15.)))
            })
            .child(spacer())
            .children([1, 7, 30].into_iter().map(|days| {
                clickable(
                    ("days", days as usize),
                    format!("{days}d"),
                    cx,
                    move |s, _, _| {
                        s.overview.ledger.days = days;
                        s.ledger();
                    },
                )
                .h(px(26.))
                .px(px(9.))
                .hover(move |s| s.bg(p.hover))
                .when(ledger.days == days, |s| s.bg(p.tinted).text_color(p.accent))
                .child(format!("{days}d"))
            }))
            .child(
                button("usage-model", label, cx, Self::choose_usage_group)
                    .h(px(28.))
                    .child(icon("chevrons-up-down", 12.)),
            );
        let wide = width >= 620.;
        let mut table = card(p).child(
            row()
                .px(px(15.))
                .h(px(40.))
                .gap(px(8.))
                .bg(p.raised)
                .child(muted(p, group).flex_1())
                .child(muted(p, tr("Calls")).w(px(57.)).text_right())
                .when(wide, |s| {
                    s.children(
                        [tr("Input"), tr("Output")]
                            .map(|label| muted(p, label).w(px(81.)).text_right()),
                    )
                })
                .child(muted(p, tr("Cost (USD)")).w(px(91.)).text_right())
                .child(div().w(px(12.))),
        );
        let mut partial_cost = false;
        let mut partial_tokens = false;
        for (index, entry) in ledger.rows().iter().enumerate() {
            let name = entry.name(ledger.group, tr("Unknown"));
            partial_tokens |= entry.lower_bound_calls > 0 || entry.missing_calls > 0;
            partial_cost |=
                entry.cost_reported_requests > 0 && entry.cost_reported_requests < entry.requests;
            let input = entry.tokens(entry.input_tokens, true);
            let output = entry.tokens(entry.output_tokens, true);
            let group = ledger.group;
            let days = ledger.days;
            table = table.child(rule(p)).child(
                clickable(
                    ("usage-row", index),
                    format!("{name} · {} {}", entry.calls, tr("Calls")),
                    cx,
                    move |s, w, cx| {
                        let l = &s.overview.ledger;
                        if let Some(row) = l
                            .rows()
                            .get(index)
                            .filter(|_| l.group == group && l.days == days)
                        {
                            let title = format!("{} · {}d", row.name(group, tr("Unknown")), days);
                            s.reader(title, totals(row), Vec::new(), w, cx)
                        }
                    },
                )
                .w_full()
                .rounded_none()
                .gap(px(8.))
                .px(px(15.))
                .h(px(if wide { 42. } else { 57. }))
                .hover(move |s| s.bg(p.raised))
                .child(col().flex_1().min_w_0().child(line(name)).when(!wide, |s| {
                    s.child(muted(
                        p,
                        format!("{} {input}  ·  {} {output}", tr("Input"), tr("Output")),
                    ))
                }))
                .child(line(entry.calls.to_string()).w(px(57.)).text_right())
                .when(wide, |s| {
                    s.children([input, output].map(|v| line(v).w(px(81.)).text_right()))
                })
                .child(line(entry.cost(true)).w(px(91.)).text_right())
                .child(icon("chevron-right", 12.).text_color(p.sub)),
            );
        }
        if ledger.rows().is_empty() {
            let status = ledger.error.as_deref().unwrap_or_else(|| {
                if ledger.loading() {
                    tr("Loading…")
                } else {
                    tr("No recorded calls in this period.")
                }
            });
            table = table.child(muted(p, status.to_owned()).p(px(14.)));
        }
        let mut content = col().gap(px(8.)).child(controls).child(table);
        if partial_tokens {
            content = content.child(muted(
                p,
                "≥ indicates a partial token count. A dash means no value was reported.",
            ));
        }
        if partial_cost {
            content = content.child(muted(p, "* Only some requests included a cost."));
        }
        if let Some(start) = ledger
            .coverage_start()
            .and_then(chrono::DateTime::from_timestamp_millis)
        {
            content = content.child(muted(
                p,
                format!(
                    "Host history begins {}",
                    friendly_date(&json!(start.to_rfc3339()))
                ),
            ));
        }
        content
    }
}

// Keep these reports transient. A session can switch accounts on its next
// launch, and the host's tray and account cache have a different scope.
impl Desktop {
    pub(in crate::ui) fn agent_usage(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(agent) = self.agent().filter(|agent| agent.writable()) else {
            return;
        };
        if self.scope() != Scope::Owner || !self.supports("provider.usage.list") {
            return;
        }
        let id = agent.id.clone();
        let name = agent.name();
        let token = self.progress(tr("Agent account usage").into(), tr("Loading…"), w, cx);
        let started = self.request(
            "provider.usage.list",
            json!({"agentId":id,"forceRefresh":true}),
            move |s, result, w, cx| {
                if !s.in_progress(token) {
                    return;
                }
                s.dismiss(w, cx);
                if s.agent_id() != Some(&id) || s.scope() != Scope::Owner {
                    return;
                }
                match checked(result) {
                    Ok(data) => {
                        let body = agent_limits(array(&data, "providers"));
                        let actions = vec![Choice::new(
                            "refresh-cw",
                            tr("Refresh"),
                            "",
                            Self::agent_usage,
                        )];
                        s.reader(
                            format!("{} · {name}", tr("Agent account usage")),
                            body,
                            actions,
                            w,
                            cx,
                        )
                    }
                    Err(e) => s.fail(e),
                }
            },
        );
        if !started {
            self.dismiss(w, cx);
        }
    }
}

fn agent_limits(providers: &[Value]) -> String {
    use std::fmt::Write;
    if providers.is_empty() {
        return tr("No usage data").into();
    }
    let mut result = String::new();
    for report in providers {
        let title = ["displayName", "accountLabel", "planLabel"]
            .iter()
            .filter_map(|key| report[key].as_str())
            .map(|value| label(value, 120))
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let _ = writeln!(result, "**{title}**\n");
        if let Some(error) = report["error"].as_str() {
            let _ = writeln!(result, "{error}\n");
        } else if array(report, "windows").is_empty() {
            let _ = writeln!(result, "{}\n", text(report, "status"));
        }
        for limit in array(report, "windows") {
            let used = limit["usedPct"]
                .as_f64()
                .map(|n| format!("{n:.0}% used"))
                .unwrap_or("—".into());
            let resets = if limit["resetsAt"].is_string() {
                format!(" · Resets {}", friendly_date(&limit["resetsAt"]))
            } else {
                String::new()
            };
            let _ = writeln!(
                result,
                "- {}  ·  {used}{resets}",
                label(&text(limit, "label"), 100)
            );
        }
        result.push('\n');
    }
    result
}
