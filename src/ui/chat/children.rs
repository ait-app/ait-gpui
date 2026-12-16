use super::*;

impl Desktop {
    pub(super) fn child_actions(&self, child: &Agent) -> Vec<Choice> {
        let Some(owner) = self.dir.child_owner(child) else {
            return vec![];
        };
        let mut args = json!({"parentAgentId":owner.id,"childAgentId":child.id});
        if let Some(revision) = child.observation["revision"].as_u64() {
            args["expectedRevision"] = json!(revision);
        }
        let mut choices = vec![];
        if owner.capabilities["supportsChildGuide"] == true
            && self.supports("agent.subagents.guide")
        {
            let name = child.name();
            let params = args.clone();
            choices.push(Choice::new(
                "message-circle",
                "Guide subagent",
                owner.name(),
                move |s, w, cx| {
                    let params = params.clone();
                    s.form(
                        format!("Guide {name}"),
                        "Send guidance through the owning agent.",
                        tr("Send"),
                        vec![
                            Field::new("Guidance", tr("What should this subagent do next?"))
                                .multiline(),
                        ],
                        w,
                        cx,
                        move |s, v, _, _| {
                            let text = v[0].trim();
                            if text.is_empty() || text.len() > 65536 {
                                return Err("Enter a message up to 64 KiB.".into());
                            }
                            let mut params = params.clone();
                            params["message"] = json!(text);
                            s.control_child("agent.subagents.guide", params);
                            Ok(())
                        },
                    );
                },
            ));
        }
        if owner.capabilities["supportsChildStop"] == true && self.supports("agent.subagents.stop")
        {
            let name = child.name();
            choices.push(
                Choice::new(
                    "circle-stop",
                    tr("Stop subagent"),
                    owner.name(),
                    move |s, w, cx| {
                        let params = args.clone();
                        s.confirm(
                            format!("Stop {name}?"),
                            "This stops the current subagent task.",
                            tr("Stop"),
                            w,
                            cx,
                            move |s, _, _| {
                                s.control_child("agent.subagents.stop", params.clone());
                            },
                        );
                    },
                )
                .danger(),
            );
        }
        choices
    }
    fn control_child(&mut self, method: &'static str, params: Value) {
        let id = text(&params, "childAgentId");
        let valid = self.dir.agents.rows.get(&id).is_some_and(|child| {
            self.dir
                .child_owner(child)
                .is_some_and(|owner| params["parentAgentId"] == owner.id)
                && child.observation["revision"] == params["expectedRevision"]
        });
        if !valid {
            self.fail("This subagent has changed. Reopen its controls to try again.");
            return;
        }
        self.rpc(method, params, |s, d, _, _| {
            match d["disposition"].as_str() {
                Some("accepted") => s.success("Guidance accepted"),
                Some("cancelled") => s.success("Stop request accepted"),
                Some("not_running") => s.success("The subagent has already stopped"),
                _ => s.fail("The host did not return a subagent action receipt."),
            }
        });
    }
    pub(super) fn provider_children(&mut self, id: &str) {
        let parent = id.to_owned();
        self.rpc("agent.provider_subagents.list", json!({"parentAgentId":parent}), move |s, d, w, cx| {
            let choices = array(&d, "subagents")
                .iter()
                .map(|child| {
                    let id = text(child, "id");
                    let name = ["title", "description", "subtitle"].iter().find_map(|k| child[*k].as_str().filter(|v| !v.is_empty())).unwrap_or(&id).to_owned();
                    let params = json!({"parentAgentId":parent,"subagentId":id,"direction":"tail","limit":100});
                    Choice::new("network", name.clone(), text(child, "status"), move |s, _, _| {
                        let name = name.clone();
                        s.rpc("agent.provider_subagents.timeline.get", params.clone(), move |s, d, w, cx| {
                            let mut timeline = Timeline::default();
                            timeline.merge(&d, false);
                            let mut details = timeline.entries.iter().map(|e| format!("**{}** · {}\n\n{}", e.kind(), timestamp(&e.time), transcript::item_body(e))).collect::<Vec<_>>().join("\n\n---\n\n");
                            if details.is_empty() {
                                details = "No events recorded yet.".into();
                            }
                            s.reader(name, details, vec![], w, cx);
                        });
                    })
                })
                .collect::<Vec<_>>();
            if choices.is_empty() {
                s.success("No provider subagents reported");
            } else {
                s.picker("Provider subagents", choices, w, cx);
            }
        });
    }
}
