use super::*;

#[derive(Clone)]
struct Answers {
    agent: String,
    request: Value,
    index: usize,
    selected: Vec<String>,
    answers: Value,
}
impl Answers {
    fn question(&self) -> &Value {
        &self.request["input"]["questions"][self.index]
    }
    fn commit(&mut self) {
        let q = self.question();
        let array = q["answerFormat"] == "array";
        let key = if array { q["answerKey"].as_str() } else { None }
            .or(q["header"].as_str())
            .or(q["id"].as_str())
            .unwrap_or("answer")
            .to_string();
        self.answers[key] = if array {
            json!(self.selected)
        } else {
            json!(self.selected.join(", "))
        };
        self.selected.clear();
        self.index += 1;
    }
}

/// Keep the operation, target, and all permission-relevant parameters in
/// the preview. Transport identifiers are available in the full request.
fn preview(request: &Value) -> (String, String) {
    let input = &request["input"];
    let name = request["title"]
        .as_str()
        .or_else(|| request["name"].as_str())
        .unwrap_or(tr("Approval requested"));
    let heading = match name {
        "commandExecution" | "Bash" => tr("Run command?"),
        "fileChange" | "Edit" | "Write" => tr("Allow file changes?"),
        "AskUserQuestion" | "requestUserInput" => tr("Your input is needed"),
        _ => name,
    };
    let details = if input.is_object() {
        input
    } else {
        &request["detail"]
    };
    let mut parts = Vec::new();
    if let Some(map) = details.as_object() {
        let mut other = map.clone();
        for key in ["itemId", "threadId", "turnId"] {
            other.remove(key);
        }
        if let Some(command) = details["command"].as_str() {
            parts.push(command.to_owned());
            other.remove("command");
        }
        if let Some(cwd) = details["cwd"].as_str() {
            parts.push(format!("In {cwd}"));
            other.remove("cwd");
        }
        if let Some(questions) = details["questions"].as_array() {
            for question in questions {
                if let Some(text) = question["question"].as_str() {
                    parts.push(text.to_owned());
                }
            }
            if !questions.is_empty() {
                other.remove("questions");
            }
        }
        if !other.is_empty() {
            parts.push(serde_json::to_string_pretty(&other).unwrap_or_default());
        }
    } else if !details.is_null() {
        parts.push(serde_json::to_string_pretty(details).unwrap_or_default());
    }
    (heading.to_owned(), parts.join("\n"))
}

impl Desktop {
    fn resolve(&mut self, agent: &str, request: &Value, response: Value) {
        let id = text(request, "id");
        if !self
            .dir
            .agents
            .rows
            .get(agent)
            .is_some_and(|a| a.pending_permissions.iter().any(|r| r["id"] == id))
        {
            self.fail("The request is no longer pending.");
            return;
        }
        let mut params = json!({"agentId":agent,"requestId":id,"response":response});
        if let Some(child) = request["requestingAgentId"].as_str() {
            params["requestingAgentId"] = json!(child);
        }
        let agent = agent.to_owned();
        let key = (agent.clone(), id.clone());
        if self.resolving.contains(&key) {
            return;
        }
        if self.request(
            "agent.permission.resolve",
            params,
            move |s, result, _, _| {
                s.resolving.remove(&(agent.clone(), id.clone()));
                if let Err(error) = checked(result) {
                    s.fail(error);
                    return;
                }
                if let Some(a) = s.dir.agents.rows.get_mut(&agent) {
                    a.pending_permissions.retain(|r| r["id"] != id);
                }
                if s.agent_id() == Some(&agent) {
                    s.reload_agent();
                    s.load_timeline(false);
                }
            },
        ) {
            self.resolving.insert(key);
        }
    }

    fn questions(&mut self, state: Answers, w: &mut Window, cx: &mut Cx) {
        let q = state.question();
        if q.is_null() {
            let mut input = state.request["input"].clone();
            input["answers"] = state.answers;
            self.resolve(
                &state.agent,
                &state.request,
                json!({"behavior":"allow","updatedInput":input}),
            );
            return;
        }
        let title = text(q, "question");
        let multi = q["multiSelect"] == true;
        let allow_empty = q["allowEmpty"] == true;
        let mut choices = vec![];
        for opt in array(q, "options") {
            let label = text(opt, "label");
            let selected = state.selected.contains(&label);
            let mut next = state.clone();
            if selected {
                next.selected.retain(|value| value != &label)
            } else {
                next.selected.push(label.clone())
            }
            if !multi {
                next.commit();
            }
            choices.push(
                Choice::new(
                    if multi { "square-check" } else { "circle-dot" },
                    label,
                    text(opt, "description"),
                    move |s, w, cx| s.questions(next.clone(), w, cx),
                )
                .selected(selected),
            );
        }
        let prompt = text(q, "placeholder");
        let custom = move |s: &mut Self, w: &mut Window, cx: &mut Cx, state: Answers| {
            let q = state.question();
            s.form(
                text(q, "header"),
                text(q, "question"),
                tr("Continue"),
                vec![Field::new(tr("Your answer"), &prompt)],
                w,
                cx,
                move |s, v, w, cx| {
                    let mut next = state.clone();
                    if !v[0].trim().is_empty() {
                        next.selected.push(v[0].trim().to_string())
                    }
                    if !allow_empty && next.selected.is_empty() {
                        return Err("Enter an answer.".into());
                    }
                    next.commit();
                    s.questions(next, w, cx);
                    Ok(())
                },
            );
        };
        if choices.is_empty() {
            custom(self, w, cx, state);
            return;
        }
        if q["allowOther"] == true || q["isOther"] == true {
            let state = state.clone();
            choices.push(Choice::new(
                "pencil",
                tr("Write an answer…"),
                "",
                move |s, w, cx| custom(s, w, cx, state.clone()),
            ));
        }
        if multi && (allow_empty || !state.selected.is_empty()) {
            let mut next = state.clone();
            next.commit();
            choices.insert(
                0,
                Choice::new(
                    "check",
                    tr("Submit selection"),
                    state.selected.join(", "),
                    move |s, w, cx| s.questions(next.clone(), w, cx),
                ),
            );
        }
        self.picker(title, choices, w, cx);
    }

    pub(in crate::ui) fn permission_view(
        &self,
        agent: &Agent,
        p: Palette,
        cx: &mut Cx,
    ) -> Option<AnyElement> {
        let req = agent.pending_permissions.first()?;
        let (heading, detail) = preview(req);
        let description = text(req, "description");
        let full = req.clone();
        let resolving = self
            .resolving
            .contains(&(agent.id.clone(), text(req, "id")));
        let mut actions = array(req, "actions").to_vec();
        let questions = !array(&req["input"], "questions").is_empty();
        if actions.is_empty() || questions {
            actions = vec![
                json!({"behavior":"deny","label":tr("Decline")}),
                json!({"behavior":"allow","label":if questions {tr("Answer…")} else {tr("Allow once")}}),
            ];
        }
        let primary_index = actions
            .iter()
            .position(|opt| opt["variant"] == "primary")
            .or_else(|| {
                actions
                    .iter()
                    .position(|opt| opt["behavior"] == "allow" && opt["variant"].is_null())
            });
        Some(
            col()
                .overflow_hidden()
                .max_h(px(230.))
                .min_h(px(99.))
                .w_full()
                .rounded(px(11.))
                .bg(p.raised)
                .border_1()
                .border_color(p.orange.opacity(0.5))
                .child(
                    row()
                        .h(px(34.))
                        .px(px(13.))
                        .gap(px(7.))
                        .flex_shrink_0()
                        .child(icon("shield-question-mark", 15.).text_color(p.orange))
                        .child(title(heading).flex_1())
                        .child(muted(
                            p,
                            if resolving {
                                tr("Sending…").into()
                            } else {
                                format!("{} pending", agent.pending_permissions.len())
                            },
                        ))
                        .child(tool(
                            "full-permission",
                            "info",
                            tr("Show full request"),
                            cx,
                            move |s, w, cx| {
                                let body = serde_json::to_string_pretty(&full).unwrap_or_default();
                                s.reader(
                                    tr("Permission request"),
                                    format!("    {}", body.replace('\n', "\n    ")),
                                    vec![],
                                    w,
                                    cx,
                                );
                            },
                        )),
                )
                .child(
                    col()
                        .id("permission-body")
                        .overflow_y_scroll()
                        .px(px(13.))
                        .gap(px(5.))
                        .when(!description.is_empty(), |s| {
                            s.child(div().text_size(px(13.)).flex_shrink_0().child(description))
                        })
                        .when(!detail.is_empty(), |s| {
                            s.child(
                                div()
                                    .font_family(Theme::global(cx).mono_font_family.clone())
                                    .text_size(px(12.))
                                    .text_color(p.sub)
                                    .flex_shrink_0()
                                    .child(detail),
                            )
                        }),
                )
                .child(
                    row()
                        .id("permission-actions")
                        .flex_wrap()
                        .overflow_x_scroll()
                        .gap(px(7.))
                        .p(px(9.))
                        .flex_shrink_0()
                        .children(actions.iter().enumerate().map(|(i, opt)| {
                            let allow = opt["behavior"] == "allow";
                            let name = text(opt, "label");
                            let agent = agent.id.clone();
                            let req = req.clone();
                            let mut response = json!({"behavior":if allow{"allow"}else{"deny"}});
                            if opt["id"].is_string() {
                                response["selectedActionId"] = opt["id"].clone();
                            }
                            let action = move |s: &mut Self, w: &mut Window, cx: &mut Cx| {
                                if questions && allow {
                                    s.questions(
                                        Answers {
                                            agent: agent.clone(),
                                            request: req.clone(),
                                            index: 0,
                                            selected: vec![],
                                            answers: json!({}),
                                        },
                                        w,
                                        cx,
                                    );
                                } else {
                                    s.resolve(&agent, &req, response.clone());
                                }
                            };
                            if Some(i) == primary_index || opt["variant"] == "danger" {
                                action_button(
                                    ("permission", i),
                                    name,
                                    opt["variant"] == "danger",
                                    cx,
                                    action,
                                )
                            } else {
                                button(("permission", i), name, cx, action)
                            }
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approval_preview_preserves_arguments_and_context() {
        let req = json!({"name":"commandExecution","input":{"command":"printf 'ok'","cwd":"/repo","turnId":"internal","reason":"build", "network":true}});
        let (title, body) = preview(&req);
        assert_eq!(title, "Run command?");
        assert!(body.starts_with("printf 'ok'\nIn /repo"));
        assert!(body.contains("network") && body.contains("build") && !body.contains("internal"));
    }
    #[test]
    fn answer_formats_preserve_native_keys() {
        let mut answers = Answers {
            agent: "a".into(),
            request: json!({"input":{"questions":[{"header":"Language"},{"header":"Tools","answerFormat":"array","answerKey":"tools"}]}}),
            index: 0,
            selected: vec!["Rust".into()],
            answers: json!({}),
        };
        answers.commit();
        answers.selected = vec!["Cargo".into(), "Clippy".into()];
        answers.commit();
        assert_eq!(
            answers.answers,
            json!({"Language":"Rust","tools":["Cargo","Clippy"]})
        );
    }
}
