use super::*;

fn option_label<'a>(value: &'a Value, fallback: &'a str) -> &'a str {
    value["label"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
}

// A project or workspace guest can change individual agent options. The
// aggregate config RPC is reserved for hosts. Selecting a model lets that
// provider choose its default effort unless a separate effort is requested.
fn config_request(id: &str, patch: Value, aggregate: bool) -> Option<(&'static str, Value)> {
    if aggregate {
        return Some(("agent.config.apply", json!({"agentId":id,"config":patch})));
    }
    for (field, method) in [
        ("modelId", "agent.model.set"),
        ("modeId", "agent.mode.set"),
        ("thinkingOptionId", "agent.thinking.set"),
    ] {
        if let Some(value) = patch.get(field) {
            return Some((method, json!({"agentId":id,(field):value})));
        }
    }
    let (key, value) = patch["featureValues"].as_object()?.iter().next()?;
    Some((
        "agent.feature.set",
        json!({"agentId":id,"featureId":key,"value":value}),
    ))
}

impl Desktop {
    pub(in crate::ui) fn load_providers(&mut self, refresh: bool) {
        let cwd = self.cwd().to_owned();
        let params = if cwd.is_empty() {
            json!({})
        } else {
            json!({"cwd":cwd})
        };
        let refresh = refresh && self.supports("provider.snapshot.refresh");
        let method = if refresh {
            "provider.snapshot.refresh"
        } else {
            "provider.snapshot.get"
        };
        self.rpc(method, params, move |s, data, _, _| {
            if s.cwd() != cwd {
                return;
            }
            if refresh {
                s.load_providers(false);
                s.success("Refreshing providers");
            } else {
                s.install_catalog(&data);
            }
        });
    }
    pub(in crate::ui) fn install_catalog(&mut self, data: &Value) {
        if !data["entries"].is_array() {
            return;
        }
        self.catalog.entries = array(data, "entries").to_vec();
        if self.selection.provider.is_empty() {
            if let Some(provider) = self
                .catalog
                .preferred("codex")
                .filter(|e| e["status"] == "ready")
            {
                self.selection = Selection::for_provider(provider);
            }
        } else if let Some(provider) = self.catalog.get(&self.selection.provider)
            && provider["status"] == "ready"
        {
            let default = Selection::for_provider(provider);
            if self.selection.model.is_empty() {
                self.selection.model = default.model;
                self.selection.thinking = default.thinking;
            }
            if self.selection.mode.is_empty() {
                self.selection.mode = default.mode;
            }
        }
    }

    pub(super) fn current_selection(&self) -> Selection {
        self.agent()
            .map_or_else(|| self.selection.clone(), Selection::from_agent)
    }
    pub(in crate::ui) fn apply_config(&mut self, selection: Selection, patch: Value, cx: &mut Cx) {
        if let Some(id) = self.agent_id().map(str::to_owned) {
            let Some((method, params)) =
                config_request(&id, patch, self.supports("agent.config.apply"))
            else {
                self.fail("This configuration is unavailable for this agent.");
                return;
            };
            self.rpc(method, params, move |s, data, _, _| {
                if s.agent_id() == Some(&id) {
                    s.reload_agent();
                }
                if data["appliesTo"] == "next_turn" {
                    s.success("Changes apply on the next turn");
                }
            });
        } else if self.tab().is_draft() {
            self.selection = selection;
            if let Some(d) = self.drafts.get_mut(&self.draft_key) {
                d.changed();
            }
            self.remember_workspace(cx);
        }
    }

    pub(in crate::ui) fn pick_provider(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.agent_id().is_some() {
            self.pick_model(window, cx);
            return;
        }
        let mut options = vec![];
        for entry in &self.catalog.entries {
            let provider = text(entry, "provider");
            let ready = entry["status"] == "ready" && entry["enabled"] != false;
            let mut caption = if entry["enabled"] == false {
                "Disabled in host settings".into()
            } else {
                text(entry, "status")
            };
            if ready {
                caption = format!("{} models", array(entry, "models").len())
            }
            let selection = Selection::for_provider(entry);
            let reason = entry["error"]
                .as_str()
                .unwrap_or("Provider is unavailable. Check the host or refresh providers.")
                .to_owned();
            options.push(
                Choice::new(
                    if ready { "cpu" } else { "circle-dashed" },
                    option_label(entry, provider_label(&provider)),
                    caption,
                    move |s, w, cx| {
                        if !ready {
                            if selection.provider == "ait-agent"
                                && s.supports("provider.connection")
                            {
                                return s.model_connections(w, cx);
                            }
                            s.fail(reason.clone());
                            return;
                        }
                        if s.selection.provider != selection.provider {
                            s.apply_config(selection.clone(), json!({}), cx);
                        }
                        s.pick_model(w, cx);
                    },
                )
                .selected(self.selection.provider == provider),
            );
        }
        options.push(Choice::new(
            "refresh-cw",
            "Refresh providers",
            "Check for new or updated models",
            |s, _, _| s.load_providers(true),
        ));
        self.picker("Choose a provider", options, window, cx);
    }

    pub(super) fn pick_model(&mut self, window: &mut Window, cx: &mut Cx) {
        let current = self.current_selection();
        let mut choices = vec![];
        let mut bindings: BTreeMap<String, (String, Vec<Choice>, bool)> = BTreeMap::new();
        let has_preset =
            current.preset.is_some() || self.agent().is_some_and(|a| a.has_selected_model_preset);
        if let Some(entry) = self.catalog.get(&current.provider) {
            for model in array(entry, "models")
                .iter()
                .filter(|m| m["isSelectable"] != false)
            {
                let id = text(model, "id");
                let mut next = current.clone();
                next.choose_model(model);
                let binding = &model["metadata"];
                if current.provider == "ait-agent"
                    && !current.thinking.is_empty()
                    && array(model, "thinkingOptions")
                        .iter()
                        .any(|v| v["id"] == current.thinking)
                {
                    next.thinking = current.thinking.clone();
                }
                if current.provider == "ait-agent"
                    && let (Some(key), Some(name), Some(remote)) = (
                        binding["connectionId"].as_str(),
                        binding["connectionName"].as_str(),
                        binding["remoteModelId"].as_str(),
                    )
                {
                    let group = bindings
                        .entry(key.to_owned())
                        .or_insert_with(|| (name.to_owned(), Vec::new(), false));
                    group.2 |= current.model == id;
                    group.1.push(
                        Choice::new(
                            "box",
                            remote,
                            text(model, "description"),
                            move |s, _, cx| {
                                // A key rotation invalidates every model ID on the binding.
                                if next
                                    .model_info(&s.catalog)
                                    .is_none_or(|m| m["isSelectable"] == false)
                                {
                                    s.fail("This model changed. Reopen the model picker.");
                                    return;
                                }
                                let thinking =
                                    (!next.thinking.is_empty()).then_some(&next.thinking);
                                s.apply_config(
                                    next.clone(),
                                    json!({"modelId":next.model,"thinkingOptionId":thinking}),
                                    cx,
                                );
                            },
                        )
                        .selected(current.model == id),
                    );
                    continue;
                }
                let description = text(model, "description");
                let detail = if description.is_empty() {
                    id.clone()
                } else if option_label(model, &id) == id {
                    description
                } else {
                    format!("{id} · {description}")
                };
                choices.push(
                    Choice::new("box", option_label(model, &id), detail, move |s, _, cx| {
                        let thinking = (!next.thinking.is_empty()).then_some(&next.thinking);
                        s.apply_config(
                            next.clone(),
                            json!({"modelId":next.model,"thinkingOptionId":thinking}),
                            cx,
                        );
                    })
                    .selected(!has_preset && current.model == id),
                );
            }
        }
        let mut providers = bindings.into_values().collect::<Vec<_>>();
        providers.sort_by_cached_key(|(name, _, _)| name.to_lowercase());
        for (name, models, selected) in providers {
            let label = name.clone();
            choices.push(
                Choice::new(
                    "cpu",
                    name,
                    format!("{} models", models.len()),
                    move |s, w, cx| {
                        s.picker(label.clone(), models.clone(), w, cx);
                    },
                )
                .selected(selected),
            );
        }
        if current.provider == "ait-agent" && self.supports("provider.connection") {
            choices.push(Choice::new(
                "cpu",
                tr("Model providers"),
                "AIT Agent",
                Self::model_connections,
            ));
        }
        if !current.provider.is_empty()
            && current.provider != "ait-agent"
            && self.supports("provider.presets.describe")
            && (self.agent().is_none() || self.supports("agent.model_preset.context"))
        {
            let detail = current
                .preset
                .as_ref()
                .map_or("Use or save a configuration", |p| p.name.as_str());
            choices.insert(
                0,
                Choice::new("bookmark", tr("Model presets"), detail, Self::model_presets)
                    .selected(has_preset),
            );
        }
        if self.agent().is_none() {
            choices.push(Choice::new(
                "cpu",
                "Change provider",
                "",
                Self::pick_provider,
            ));
        }
        choices.push(Choice::new(
            "refresh-cw",
            "Refresh models",
            "",
            |s, _, _| s.load_providers(true),
        ));
        self.picker(
            format!("{} model", provider_label(&current.provider)),
            choices,
            window,
            cx,
        );
    }

    pub(super) fn pick_mode(&mut self, window: &mut Window, cx: &mut Cx) {
        let current = self.current_selection();
        let choices = self
            .modes(&current.provider)
            .iter()
            .map(|opt| {
                let id = text(opt, "id");
                let mut next = current.clone();
                next.mode = id.clone();
                let danger = opt["colorTier"] == "dangerous";
                let desc = text(opt, "description");
                let label = option_label(opt, &id).to_owned();
                let option = Choice::new(
                    if danger { "shield-off" } else { "shield-check" },
                    label.clone(),
                    desc.clone(),
                    move |s, w, cx| {
                        let next = next.clone();
                        if danger {
                            s.confirm(
                                format!("Enable {label}?"),
                                desc.clone(),
                                tr("Enable"),
                                w,
                                cx,
                                move |s, _, cx| {
                                    s.apply_config(next.clone(), json!({"modeId":next.mode}), cx);
                                },
                            );
                        } else {
                            s.apply_config(next.clone(), json!({"modeId":next.mode}), cx);
                        }
                    },
                )
                .selected(current.mode == id);
                if danger { option.danger() } else { option }
            })
            .collect::<Vec<_>>();
        if choices.is_empty() {
            self.fail("No permission modes advertised by this provider.");
            return;
        }
        self.picker(tr("Permission mode"), choices, window, cx);
    }

    fn modes(&self, provider: &str) -> &[Value] {
        if let Some(a) = self.agent()
            && !a.available_modes.is_empty()
        {
            return &a.available_modes;
        }
        self.catalog
            .get(provider)
            .map(|e| array(e, "modes"))
            .unwrap_or_default()
    }
    pub(super) fn mode_label(&self, current: &Selection) -> (String, bool) {
        if let Some(opt) = self
            .modes(&current.provider)
            .iter()
            .find(|o| o["id"] == current.mode)
        {
            let name = option_label(opt, &current.mode);
            (
                if name == "Default Permissions" {
                    tr("Default").into()
                } else {
                    name.to_owned()
                },
                opt["colorTier"] == "dangerous",
            )
        } else if current.mode.is_empty() {
            (tr("Permissions").into(), false)
        } else {
            (current.mode.clone(), false)
        }
    }
    pub(super) fn pick_thinking(&mut self, window: &mut Window, cx: &mut Cx) {
        let current = self.current_selection();
        let mut choices = vec![];
        if let Some(model) = current.model_info(&self.catalog) {
            for option in array(model, "thinkingOptions") {
                let id = text(option, "id");
                let mut next = current.clone();
                next.clear_preset();
                next.thinking = id.clone();
                choices.push(
                    Choice::new(
                        "brain",
                        option_label(option, &id),
                        text(option, "description"),
                        move |s, _, cx| {
                            s.apply_config(
                                next.clone(),
                                json!({"thinkingOptionId":next.thinking}),
                                cx,
                            );
                        },
                    )
                    .selected(current.thinking == id),
                );
            }
        }
        if choices.is_empty() {
            self.pick_model(window, cx)
        } else {
            self.picker("Reasoning effort", choices, window, cx)
        }
    }

    pub(super) fn task_instructions(&mut self, window: &mut Window, cx: &mut Cx) {
        if !self.tab().is_draft() {
            return;
        }
        let key = self.draft_key.clone();
        let value = self
            .drafts
            .get(&key)
            .map(|d| d.system_prompt.clone())
            .unwrap_or_default();
        self.form(
            "System prompt for this agent",
            "These instructions will be sent with this new agent only. Leave blank to clear. The draft is held in memory until sent.",
            tr("Apply"),
            vec![Field::new("Instructions", "Describe how this agent should work").multiline().value(value)],
            window,
            cx,
            move |s, v, _, _| {
                let draft = s.drafts.entry(key.clone()).or_default();
                if draft.sending {
                    return Err("Wait until the current request finishes.".into());
                }
                if v[0].len() > 65536 {
                    return Err("Use at most 64 KiB for these instructions.".into());
                }
                draft.system_prompt = v[0].trim().to_owned();
                draft.changed();
                Ok(())
            },
        );
    }

    pub(super) fn pick_options(&mut self, window: &mut Window, cx: &mut Cx) {
        let current = self.current_selection();
        let mut choices = vec![
            Choice::new("box", tr("Model"), &current.model, Self::pick_model),
            Choice::new(
                "shield",
                tr("Permissions"),
                self.mode_label(&current).0,
                Self::pick_mode,
            ),
        ];
        if !current.thinking.is_empty() {
            choices.push(Choice::new(
                "brain",
                "Reasoning effort",
                &current.thinking,
                Self::pick_thinking,
            ));
        }
        if self.agent().is_none() {
            choices.push(Choice::new(
                "notebook-pen",
                tr("System prompt"),
                "Custom instructions for this agent",
                Self::task_instructions,
            ));
            choices.insert(
                0,
                Choice::new(
                    "cpu",
                    tr("Provider"),
                    provider_label(&current.provider),
                    Self::pick_provider,
                ),
            );
        }
        if self.supports("daemon.config.get") {
            choices.push(Choice::new(
                "bookmark",
                tr("Agent profiles"),
                "Apply or save a configuration",
                |s, _, _| s.list_profiles(false),
            ));
        }
        let features = self
            .agent()
            .map(|a| a.features.as_slice())
            .or_else(|| {
                self.catalog
                    .get(&current.provider)
                    .map(|e| array(e, "features"))
            })
            .unwrap_or_default();
        for feature in features {
            let key = text(feature, "id");
            let options = if feature["type"] == "toggle" || feature["type"] == "boolean" {
                vec![
                    json!({"id":true,"label":"On"}),
                    json!({"id":false,"label":"Off"}),
                ]
            } else {
                array(feature, "options").to_vec()
            };
            for opt in options {
                let value = opt["id"].clone();
                let label = format!(
                    "{} · {}",
                    option_label(feature, &key),
                    option_label(&opt, value.as_str().unwrap_or_default())
                );
                let selected = current.features.get(&key).unwrap_or(&feature["value"]) == &value;
                let mut next = current.clone();
                if role_feature(&key) {
                    next.clear_preset();
                }
                next.features.insert(key.clone(), value.clone());
                let patch = json!({"featureValues":{(key.clone()):value}});
                choices.push(
                    Choice::new(
                        "sliders-horizontal",
                        label,
                        text(feature, "description"),
                        move |s, _, cx| s.apply_config(next.clone(), patch.clone(), cx),
                    )
                    .selected(selected),
                );
            }
        }
        choices.push(Choice::new(
            "list-end",
            "While agent is running",
            self.services.prefs.borrow().active_turn.label(),
            Self::pick_behavior,
        ));
        self.picker(tr("Agent configuration"), choices, window, cx);
    }
}
