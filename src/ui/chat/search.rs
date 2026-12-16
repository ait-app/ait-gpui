use super::*;

fn topic_content(record: &Value) -> String {
    std::iter::once(record)
        .chain(array(record, "followUps"))
        .map(|turn| {
            let answer = if !text(turn, "answer").is_empty() {
                text(turn, "answer")
            } else {
                turn["error"]
                    .as_str()
                    .or(turn["status"].as_str())
                    .unwrap_or_default()
                    .to_owned()
            };
            format!("**{}**\n\n{}", text(turn, "question"), answer)
        })
        .collect::<Vec<_>>()
        .join("\n\n---\n\n")
}
impl Desktop {
    pub(in crate::ui) fn find_message(&mut self, window: &mut Window, cx: &mut Cx) {
        self.form(
            tr("Find in conversation"),
            "Search all user and assistant messages in this conversation.",
            tr("Find"),
            vec![Field::new(tr("Search"), "Text or phrase")],
            window,
            cx,
            |s, v, _, _| {
                let query = v[0].trim();
                if query.is_empty() {
                    return Err("Enter text to find.".into());
                }
                s.conversation_results(query, None);
                Ok(())
            },
        );
    }

    fn current_conversation(&self, id: &str) -> bool {
        self.agent_id() == Some(id) && self.page == Page::Workspace && self.modal.is_none()
    }

    pub(in crate::ui) fn show_location(&mut self, id: &str, epoch: &str, seq: u64) {
        if !self.current_conversation(id) {
            return;
        }
        if !self.timeline.epoch.is_empty() && epoch != self.timeline.epoch {
            self.fail("The conversation changed. Search again for the latest results.");
            return;
        }
        if let Some(i) = self
            .timeline
            .entries
            .iter()
            .position(|e| e.is_message() && e.contains(seq))
        {
            self.chat_scroll.scroll_to(gpui::ListOffset {
                item_ix: i + 1,
                offset_in_item: px(0.),
            });
            self.timeline.highlighted = Some((seq, Instant::now() + Duration::from_secs(5)));
            return;
        }
        // A result outside the live tail must never introduce a gap into the
        // streaming timeline. Read it in a separate, bounded preview.
        let agent = id.to_string();
        let epoch = epoch.to_string();
        let params = json!({
            "agentId":id, "direction":"before", "limit":1, "projection":"projected",
            "cursor":{"seq":seq.saturating_add(1),"epoch":epoch}
        });
        self.rpc("agent.timeline.get", params, move |s, data, w, cx| {
            if !s.current_conversation(&agent) {
                return;
            }
            let matched = array(&data, "entries")
                .iter()
                .map(Entry::projected)
                .find(|entry| entry.is_message() && entry.contains(seq));
            if let Some(entry) = matched
                && data["agentId"] == agent
                && data["epoch"] == epoch
                && data["staleCursor"] != true
            {
                let role = entry.origin().unwrap_or_else(|| {
                    if entry.is_user() {
                        tr("You").into()
                    } else {
                        tr("Assistant").into()
                    }
                });
                let body = entry.message_text();
                let value = body.clone();
                let mut actions = vec![Choice::new(
                    "copy",
                    tr("Copy message"),
                    "",
                    move |s, _, cx| s.copy(value.clone(), cx),
                )];
                for image in entry.pictures() {
                    let picture = image.clone();
                    actions.push(Choice::new(
                        "image",
                        picture.name.clone(),
                        "",
                        move |s, w, cx| s.preview_picture(&picture, w, cx),
                    ));
                }
                s.reader(
                    format!(
                        "{role} · {}",
                        super::super::pages::friendly_date(&Value::String(entry.time))
                    ),
                    body,
                    actions,
                    w,
                    cx,
                );
            } else {
                s.fail("This message is no longer available.");
            }
        });
    }

    pub(super) fn prompts(&mut self, _: &mut Window, _: &mut Cx) {
        let Some(id) = self.agent_id().map(str::to_owned) else {
            return;
        };
        self.rpc(
            "agent.timeline.list_prompts",
            json!({"agentId":id}),
            move |s, data, w, cx| {
                if !s.current_conversation(&id) || data["agentId"] != id {
                    return;
                }
                let prompts = array(&data, "prompts");
                let mut choices = Vec::with_capacity(prompts.len());
                for (index, prompt) in prompts.iter().enumerate().rev() {
                    let Some(seq) = prompt["seq"].as_u64() else {
                        continue;
                    };
                    let epoch = text(&data, "epoch");
                    let agent = id.clone();
                    let summary = label(&text(prompt, "preview"), 160);
                    let title = if summary.is_empty() {
                        "Image or attachment".to_owned()
                    } else {
                        summary
                    };
                    let date = super::super::pages::friendly_date(&prompt["timestamp"]);
                    choices.push(Choice::new(
                        "message-square",
                        title,
                        format!("Prompt {} · {date}", index + 1),
                        move |s, _, _| s.show_location(&agent, &epoch, seq),
                    ));
                }
                if choices.is_empty() {
                    s.success("There are no saved prompts in this conversation.")
                } else {
                    s.picker(tr("Jump to prompt"), choices, w, cx);
                }
            },
        );
    }

    fn conversation_results(&mut self, query: &str, cursor: Option<u64>) {
        let Some(id) = self.agent_id().map(str::to_owned) else {
            return;
        };
        let query = query.to_owned();
        let mut params = json!({"agentId":id,"query":query});
        if let Some(c) = cursor {
            params["cursor"] = json!(c);
        }
        self.rpc("agent.timeline.search", params, move |s, data, w, cx| {
            if !s.current_conversation(&id) || data["agentId"] != id {
                return;
            }
            let mut results = vec![];
            for location in array(&data, "locations") {
                let Some(seq) = location["seq"].as_u64() else {
                    continue;
                };
                let role = if location["role"] == "user" {
                    tr("You")
                } else {
                    tr("Assistant")
                };
                let count = location["count"].as_u64().unwrap_or(1);
                let epoch = text(&data, "epoch");
                let found = s
                    .timeline
                    .entries
                    .iter()
                    .find(|e| e.is_message() && e.contains(seq));
                let caption = found
                    .map(|e| label(e.body(), 112))
                    .unwrap_or_else(|| format!("{role} · Message {seq}"));
                let detail = if count > 1 {
                    format!("{role} · {count} matches")
                } else {
                    role.to_owned()
                };
                let agent = id.clone();
                results.push(Choice::new(
                    "message-square",
                    caption,
                    detail,
                    move |s, _, _| s.show_location(&agent, &epoch, seq),
                ));
            }
            if let Some(next) = data["nextCursor"].as_u64()
                && Some(next) != cursor
            {
                let q = query.clone();
                results.push(Choice::new(
                    "arrow-right",
                    "Next results",
                    "",
                    move |s, _, _| s.conversation_results(&q, Some(next)),
                ));
            }
            if results.is_empty() {
                s.success("No messages found.");
            } else {
                s.picker(
                    format!("Results for “{}”", label(&query, 48)),
                    results,
                    w,
                    cx,
                );
            }
        });
    }

    pub(super) fn side_history(&mut self, _: &mut Window, _: &mut Cx) {
        let Some(id) = self.agent_id().map(str::to_owned) else {
            return;
        };
        self.rpc(
            "agent.side_question.history",
            json!({"agentId":id}),
            move |s, data, w, cx| {
                if s.agent_id() != Some(&id) || s.page != Page::Workspace {
                    return;
                }
                let mut choices = vec![];
                if data["available"] != false {
                    choices.push(Choice::new(
                        "plus",
                        tr("Ask a side question"),
                        "Keep the main conversation separate",
                        |s, w, cx| s.side_question(None, w, cx),
                    ));
                }
                for record in array(&data, "records") {
                    let latest = array(record, "followUps").last().unwrap_or(record);
                    let topic = record.clone();
                    choices.push(Choice::new(
                        "messages-square",
                        text(record, "question"),
                        format!(
                            "{} · {}",
                            text(latest, "status"),
                            label(&text(latest, "answer"), 90)
                        ),
                        move |s, w, cx| s.show_topic(&topic, w, cx),
                    ));
                }
                if choices.is_empty() {
                    s.fail(
                        data["unavailableReason"]
                            .as_str()
                            .unwrap_or("This provider has no side questions."),
                    );
                } else {
                    s.picker(tr("Side questions"), choices, w, cx);
                }
            },
        );
    }
    fn show_topic(&mut self, topic: &Value, w: &mut Window, cx: &mut Cx) {
        let id = text(topic, "id");
        let latest = array(topic, "followUps").last().unwrap_or(topic);
        let mut actions = vec![Choice::new(
            "refresh-cw",
            tr("Refresh"),
            "",
            Self::side_history,
        )];
        if latest["status"] == "complete" {
            let id = id.clone();
            actions.push(Choice::new("reply", "Follow up", "", move |s, w, cx| {
                s.side_question(Some(id.clone()), w, cx)
            }));
        }
        if latest["status"] == "running" {
            let id = id.clone();
            actions.push(
                Choice::new("square", tr("Stop"), "", move |s, _, _| {
                    s.rpc(
                        "agent.side_question.cancel",
                        json!({"agentId":s.agent_id(),"recordId":id}),
                        |s, d, w, cx| {
                            if d["cancelled"] == true {
                                s.side_history(w, cx)
                            } else {
                                s.fail("The side question could not be stopped.")
                            }
                        },
                    );
                })
                .danger(),
            );
        }
        if self.supports("agent.side_question.transfer") {
            actions.push(Choice::new("git-fork", "Open as draft", "", move |s, _, _| {
                let workspace = s.workspace.clone();
                s.rpc("agent.side_question.transfer", json!({"agentId":s.agent_id(),"recordId":id}), move |s, d, w, cx| {
                    if s.workspace != workspace {
                        return;
                    }
                    let mut content = array(&d["snapshot"], "entries").iter().map(|e| format!("{}\n{}", text(e, "role"), text(e, "text"))).collect::<Vec<_>>();
                    content.push(topic_content(&d["topic"]));
                    s.new_agent(w, cx);
                    s.add_attachment(Attachment {
                        name: "Side question".into(),
                        image: false,
                        file: None,
                        payload: json!({"type":"text","mimeType":"text/plain","title":"Side question","text":content.join("\n\n")}),
                    });
                });
            }));
        }
        self.reader(tr("Side question"), topic_content(topic), actions, w, cx);
    }
    fn side_question(&mut self, topic: Option<String>, w: &mut Window, cx: &mut Cx) {
        let Some(id) = self.agent_id().map(str::to_string) else {
            return;
        };
        self.form(tr("Side question"), "The provider will answer separately from your main turn.", tr("Ask"), vec![Field::new(tr("Question"), "What would you like to know?").multiline()], w, cx, move |s, v, _, _| {
            if v[0].trim().is_empty() {
                return Err("Enter a question.".into());
            }
            let mut params = json!({"agentId":id,"requestId":uuid::Uuid::new_v4().to_string(),"question":v[0]});
            if let Some(record) = &topic {
                params["recordId"] = json!(record);
            }
            s.rpc("agent.side_question.ask", params, |s, data, w, cx| match data["receipt"].as_str() {
                Some("accepted") => s.side_history(w, cx),
                Some("rejected") => s.fail(data["reason"].as_str().unwrap_or("Question rejected.")),
                _ => s.fail("Delivery uncertain. Check side question history before retrying."),
            });
            Ok(())
        });
    }
}
