use super::*;

fn name(option: &Value) -> String {
    option["label"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| option["id"].as_str())
        .unwrap_or_default()
        .to_owned()
}
fn summary(selection: &Selection) -> String {
    std::iter::once(provider_label(&selection.provider))
        .chain([
            selection.model.as_str(),
            &selection.thinking,
            &selection.mode,
        ])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}
impl Desktop {
    pub(super) fn launch_models(&mut self, plan: WorkspacePlan, w: &mut Window, cx: &mut Cx) {
        let mut choices = Vec::new();
        for entry in self
            .catalog
            .entries
            .iter()
            .filter(|p| p["status"] == "ready" && p["enabled"] != false)
        {
            let base = Selection::for_provider(entry);
            let selectable = array(entry, "models")
                .iter()
                .filter(|m| m["isSelectable"] != false)
                .collect::<Vec<_>>();
            let provider = provider_label(&base.provider).to_owned();
            if selectable.is_empty() {
                let plan = plan.clone();
                choices.push(Choice::new(
                    "bot",
                    provider,
                    "Use the provider’s default model",
                    move |s, w, cx| s.launch_config(plan.clone(), base.clone(), w, cx),
                ));
            } else {
                for model in selectable {
                    let mut selection = base.clone();
                    selection.choose_model(model);
                    let plan = plan.clone();
                    choices.push(
                        Choice::new(
                            "box",
                            format!("{provider} · {}", name(model)),
                            text(model, "id"),
                            move |s, w, cx| s.launch_config(plan.clone(), selection.clone(), w, cx),
                        )
                        .selected(model["isDefault"] == true),
                    );
                }
            }
        }
        if choices.is_empty() {
            let refresh = plan.clone();
            choices.push(Choice::new(
                "refresh-cw",
                "Refresh providers",
                "No available models on this host",
                move |s, w, cx| {
                    s.load_providers(true);
                    s.launch_options(refresh.clone(), w, cx);
                },
            ));
        }
        choices.push(Choice::new(
            "arrow-left",
            "Back to workspace",
            plan.name.clone(),
            move |s, w, cx| s.launch_options(plan.clone(), w, cx),
        ));
        self.picker(tr("Choose a model"), choices, w, cx);
    }

    fn launch_config(
        &mut self,
        plan: WorkspacePlan,
        selection: Selection,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let prompt = plan.clone();
        let current = selection.clone();
        let mut choices = vec![Choice::new(
            "message-square",
            tr("Write first message…"),
            summary(&selection),
            move |s, w, cx| {
                let plan = prompt.clone();
                let selection = current.clone();
                s.form(
                    format!("Create · {}", plan.name),
                    summary(&selection),
                    tr("Create and send"),
                    vec![
                        Field::new(tr("First message"), tr("What should the agent work on?"))
                            .multiline(),
                    ],
                    w,
                    cx,
                    move |s, values, w, cx| {
                        let request = plan.clone().with_prompt(&selection, &values[0])?;
                        s.start_workspace(request, w, cx);
                        Ok(())
                    },
                );
            },
        )];
        if let Some(model) = selection.model_info(&self.catalog) {
            for option in array(model, "thinkingOptions") {
                let mut next = selection.clone();
                next.thinking = text(option, "id");
                let active = next.thinking == selection.thinking;
                let plan = plan.clone();
                choices.push(
                    Choice::new(
                        "brain",
                        format!("Thinking · {}", name(option)),
                        text(option, "description"),
                        move |s, w, cx| s.launch_config(plan.clone(), next.clone(), w, cx),
                    )
                    .selected(active),
                );
            }
        }
        if let Some(provider) = self.catalog.get(&selection.provider) {
            for mode in array(provider, "modes") {
                let mut next = selection.clone();
                next.mode = text(mode, "id");
                let active = next.mode == selection.mode;
                let plan = plan.clone();
                let dangerous = mode["colorTier"] == "dangerous";
                let detail = text(mode, "description");
                let mode = name(mode);
                let item = Choice::new(
                    if dangerous {
                        "shield-off"
                    } else {
                        "shield-check"
                    },
                    format!("Permissions · {mode}"),
                    detail.clone(),
                    move |s, w, cx| {
                        if dangerous {
                            let plan = plan.clone();
                            let next = next.clone();
                            s.confirm(
                                format!("Enable {mode}?"),
                                detail.clone(),
                                tr("Enable"),
                                w,
                                cx,
                                move |s, w, cx| s.launch_config(plan.clone(), next.clone(), w, cx),
                            );
                        } else {
                            s.launch_config(plan.clone(), next.clone(), w, cx)
                        }
                    },
                )
                .selected(active);
                choices.push(if dangerous { item.danger() } else { item });
            }
        }
        choices.push(Choice::new(
            "arrow-left",
            tr("Choose another model"),
            "",
            move |s, w, cx| s.launch_models(plan.clone(), w, cx),
        ));
        self.picker(tr("First agent"), choices, w, cx);
    }
}
