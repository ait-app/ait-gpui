//! Tickets belong to the workspace. A worker can be in a different worktree,
//! so follow the live directory when opening it.
use super::*;

fn ticket_body(ticket: &Value) -> String {
    let mut parts = vec![
        format!(
            "**{}** · {}",
            text(ticket, "status"),
            timestamp(&text(ticket, "updatedAt"))
        ),
        text(ticket, "request"),
    ];
    if let Some(question) = ticket["waiting"]["question"].as_str() {
        parts.push(format!("### Question\n\n{question}"));
    } else if ticket["waiting"]["reason"] == "permission" {
        parts.push(
            "The assigned agent needs permission. Open its conversation to review the request."
                .into(),
        );
    }
    if let Some(outcome) = ticket["outcome"].as_str() {
        parts.push(format!("### Outcome\n\n{outcome}"));
    }
    for pull in array(ticket, "pulls") {
        let mut detail = format!(
            "**#{} · {}** · {}\n\n{}",
            pull["number"],
            text(pull, "title"),
            text(pull, "state"),
            text(pull, "url")
        );
        let checks = &pull["checks"];
        if checks.is_object() {
            detail.push_str(&format!(
                "\n\n{} checks · {} failing · {} pending",
                checks["total"], checks["failing"], checks["pending"]
            ));
        }
        if let Some(error) = pull["error"].as_str() {
            detail.push_str(&format!("\n\n{error}"));
        }
        parts.push(detail);
    }
    for entry in array(ticket, "reports").iter().rev() {
        let source = text(entry, "source");
        let kind = text(entry, "kind").replace('_', " ");
        let at = timestamp(&text(entry, "at"));
        let status = entry["status"]
            .as_str()
            .map(|status| format!(" · {status}"))
            .unwrap_or_default();
        parts.push(format!(
            "**{source} · {kind}{status}** · {at}\n\n{}",
            text(entry, "text")
        ));
    }
    parts.join("\n\n")
}

impl Desktop {
    pub(super) fn bot_notifications(&mut self, _: &mut Window, _: &mut Cx) {
        let query = json!({"workspaceId":self.workspace,"limit":128});
        self.bot_query("bot.notifications.list", query, |s, data, w, cx| {
            let rows = array(&data, "notifications")
                .iter()
                .map(|event| {
                    let n = &event["notification"];
                    let title = text(n, "title");
                    let date = timestamp(&text(n, "at"));
                    let kind = text(n, "kind").replace('_', " ");
                    let state = text(&event["wake"], "state");
                    let reason = event["wake"]["reason"]
                        .as_str()
                        .map(|r| format!(" · {}", r.replace('_', " ")))
                        .unwrap_or_default();
                    let detail = format!("{kind} · {state}{reason} · {date}");
                    let body = format!(
                        "{detail}\n\n{}\n\n{}",
                        text(n, "summary"),
                        text(n, "ticketTitle")
                    );
                    let ticket = text(n, "ticketId");
                    let agent = text(n, "agentId");
                    Choice::new("bell", title.clone(), detail, move |s, w, cx| {
                        let mut actions = Vec::new();
                        if !ticket.is_empty() && s.supports("bot.ticket.get") {
                            let ticket = ticket.clone();
                            actions.push(Choice::new(
                                "ticket",
                                "Open ticket",
                                "",
                                move |s, _, _| s.bot_ticket(&ticket),
                            ));
                        }
                        if let Some(action) = s.bot_worker(&agent, tr("Open agent")) {
                            actions.push(action);
                        }
                        actions.push(Choice::new(
                            "arrow-left",
                            tr("Notifications"),
                            "",
                            Self::bot_notifications,
                        ));
                        s.reader(&title, &body, actions, w, cx);
                    })
                })
                .collect();
            s.picker("Bot notifications", rows, w, cx);
        });
    }
    fn bot_worker(&self, id: &str, label: &str) -> Option<Choice> {
        let agent = self.dir.agents.rows.get(id)?;
        let id = id.to_owned();
        let name = agent.name();
        Some(Choice::new(
            "message-circle",
            if label.is_empty() {
                name.to_owned()
            } else {
                label.to_owned()
            },
            name,
            move |s, w, cx| s.open_agent(&id, w, cx),
        ))
    }

    pub(super) fn bot_tickets(&mut self, _: &mut Window, _: &mut Cx) {
        let params = json!({"workspaceId":self.workspace,"includeClosed":true,"limit":128});
        self.bot_query("bot.ticket.list", params, |s, data, w, cx| {
            let choices = array(&data, "tickets")
                .iter()
                .map(|ticket| {
                    let id = text(ticket, "id");
                    let status = text(ticket, "status");
                    let icon = match status.as_str() {
                        "waiting" => "circle-pause",
                        "done" => "circle-check",
                        "failed" => "circle-alert",
                        "cancelled" => "circle-x",
                        _ => "circle",
                    };
                    let detail = ticket["waiting"]["question"]
                        .as_str()
                        .or_else(|| ticket["outcome"].as_str())
                        .or_else(|| ticket["latestReport"]["text"].as_str())
                        .unwrap_or("");
                    let detail = format!(
                        "{status} · {} · {detail}",
                        timestamp(&text(ticket, "updatedAt"))
                    );
                    Choice::new(icon, text(ticket, "title"), detail, move |s, _, _| {
                        s.bot_ticket(&id)
                    })
                })
                .collect();
            s.picker("Bot tickets", choices, w, cx);
        });
    }

    fn bot_ticket(&mut self, id: &str) {
        let params = json!({"workspaceId":self.workspace,"ticketId":id});
        self.bot_query("bot.ticket.get", params, |s, data, w, cx| {
            s.show_ticket(&data["ticket"], w, cx)
        });
    }

    fn show_ticket(&mut self, ticket: &Value, w: &mut Window, cx: &mut Cx) {
        let waiting = &ticket["waiting"];
        let mut actions = Vec::new();
        let owner = self.bot.data.active() && self.scope() == Scope::Owner;
        if owner
            && waiting["reason"] == "blocked"
            && self.supports("bot.ticket.answer")
            && let Some(question) = waiting["question"].as_str().filter(|q| !q.is_empty())
        {
            let question = question.to_owned();
            let params = json!({"agentId":waiting["agentId"],"ticketId":ticket["id"]});
            actions.push(Choice::new("reply", tr("Answer"), "", move |s, w, cx| {
                let params = params.clone();
                s.form(
                    "Answer the worker",
                    &question,
                    tr("Send answer"),
                    vec![Field::new(tr("Answer"), "Reply to the agent that asked…").multiline()],
                    w,
                    cx,
                    move |s, v, _, _| {
                        let answer = v[0].trim();
                        if answer.is_empty()
                            || answer.encode_utf16().count() > 2048
                            || answer.contains('\0')
                        {
                            return Err("Enter an answer up to 2,048 characters.".into());
                        }
                        let mut payload = params.clone();
                        payload["answer"] = json!(answer);
                        s.bot_change("bot.ticket.answer", payload, "Answer recorded for delivery");
                        Ok(())
                    },
                );
            }));
        }
        if let Some(worker) = self.bot_worker(&text(waiting, "agentId"), "Open waiting agent") {
            actions.push(worker);
        }
        if !array(ticket, "assignments").is_empty() {
            let workers = array(ticket, "assignments").to_vec();
            actions.push(Choice::new("users", tr("Agents"), "", move |s, w, cx| {
                let rows = workers
                    .iter()
                    .filter_map(|a| s.bot_worker(&text(a, "agentId"), ""))
                    .collect();
                s.picker("Active agents assigned to the ticket", rows, w, cx);
            }));
        }
        if owner && self.supports("bot.ticket.update") {
            let id = text(ticket, "id");
            let status = text(ticket, "status");
            actions.push(Choice::new(
                "pencil",
                "Change status",
                "",
                move |s, w, cx| {
                    s.ticket_status(&id, &status, w, cx);
                },
            ));
        }
        actions.push(Choice::new("arrow-left", "Tickets", "", Self::bot_tickets));
        self.reader(text(ticket, "title"), ticket_body(ticket), actions, w, cx);
    }

    fn ticket_status(&mut self, id: &str, status: &str, w: &mut Window, cx: &mut Cx) {
        let options = [
            ("open", tr("Reopen")),
            ("done", tr("Mark done")),
            ("failed", "Mark failed"),
            ("cancelled", "Cancel ticket"),
        ];
        let choices = options
            .into_iter()
            .filter(|(next, _)| *next != status)
            .map(|(next, label)| {
                let status = status.to_owned();
                let params = json!({"ticketId":id,"status":next});
                Choice::new("ticket", label, "", move |s, w, cx| {
                    let fields = if next == "open" {
                        vec![]
                    } else {
                        vec![Field::new(tr("Outcome"), "Optional note…").multiline()]
                    };
                    let params = params.clone();
                    s.form(
                        "Update ticket",
                        format!("Change the status from {status} to {next}."),
                        label,
                        fields,
                        w,
                        cx,
                        move |s, v, _, _| {
                            let mut payload = params.clone();
                            if let Some(note) =
                                v.first().map(|x| x.trim()).filter(|x| !x.is_empty())
                            {
                                payload["outcome"] = json!(note);
                            }
                            s.bot_change("bot.ticket.update", payload, "Ticket updated");
                            Ok(())
                        },
                    );
                })
            })
            .collect();
        self.picker("Change ticket status", choices, w, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn question_and_pull_checks_are_visible_above_the_report_history() {
        let body = ticket_body(&json!({"status":"waiting","request":"Fix the tests",
            "waiting":{"reason":"blocked","question":"Which version?"},
            "pulls":[{"number":26,"title":"Build","state":"open","checks":{"failing":2,"pending":1,"total":7}}],
            "reports":[{"source":"agent","kind":"progress","text":"first"},{"kind":"blocked","text":"second"}]}));
        assert!(
            body.contains("Which version?") && body.contains("7 checks · 2 failing · 1 pending")
        );
        assert!(body.find("second").unwrap() < body.find("first").unwrap());
    }
}
