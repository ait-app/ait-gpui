//! Shared settings for agents launched by this host. Always patch just
//! the chosen field, so another client's unrelated preferences survive.
use super::*;

fn selection_label(selection: &Value) -> String {
    if let Some(provider) = selection["provider"].as_str() {
        let mut label = provider_label(provider).to_owned();
        if let Some(model) = selection["model"].as_str() {
            label.push_str(" · ");
            label.push_str(model);
        }
        label
    } else {
        tr("Automatic").into()
    }
}

impl Desktop {
    pub(super) fn metadata_picker(&mut self, w: &mut Window, cx: &mut Cx) {
        let old = &self.overview.config["metadataGeneration"]["providers"];
        let mut options = vec![
            Choice::new(
                "wand-sparkles",
                tr("Automatic"),
                "Let the host pick an available model",
                |s, w, cx| s.select_metadata(None, w, cx),
            )
            .selected(old[0].is_null()),
        ];
        for provider in &self.catalog.entries {
            if provider["enabled"] == false || provider["status"] != "ready" {
                continue;
            }
            let key = text(provider, "provider");
            for model in array(provider, "models")
                .iter()
                .filter(|m| m["isSelectable"] != false)
            {
                let id = text(model, "id");
                if key.is_empty() || id.is_empty() {
                    continue;
                }
                let selected = old[0]["provider"] == key && old[0]["model"] == id;
                let choice = json!({"provider":key,"model":id});
                let label = model["label"].as_str().unwrap_or(&id);
                options.push(
                    Choice::new(
                        "box",
                        format!("{} · {label}", provider_label(&key)),
                        id,
                        move |s, w, cx| s.select_metadata(Some(choice.clone()), w, cx),
                    )
                    .selected(selected),
                );
            }
        }
        options.push(Choice::new(
            "refresh-cw",
            "Refresh models",
            "Check providers on this host",
            |s, _, _| s.load_providers(true),
        ));
        self.picker("Model for generated titles and messages", options, w, cx);
    }

    fn select_metadata(&mut self, selection: Option<Value>, w: &mut Window, cx: &mut Cx) {
        let current = self.overview.config["metadataGeneration"]["providers"].clone();
        let label = selection_label(selection.as_ref().unwrap_or(&Value::Null));
        let mut info = format!(
            "Use {label} for workspace titles, branch names, commit messages and pull request drafts on this host. If unavailable, the host can choose another model."
        );
        if current.as_array().is_some_and(|a| a.len() > 1) {
            info.push_str(" This will replace the existing list of preferred models.");
        }
        let providers = selection.into_iter().collect::<Vec<_>>();
        self.form(
            "Change metadata generation?",
            info,
            tr("Apply"),
            vec![],
            w,
            cx,
            move |s, _, _, _| {
                if s.overview.config["metadataGeneration"]["providers"] != current {
                    return Err(
                        "This setting changed on the host. Reopen it to see the current selection."
                            .into(),
                    );
                }
                s.set_daemon(json!({"metadataGeneration":{"providers":providers}}));
                Ok(())
            },
        );
    }

    pub(super) fn host_prompt(&mut self, w: &mut Window, cx: &mut Cx) {
        let current = text(&self.overview.config, "appendSystemPrompt");
        let info = concat!(
            "Save instructions for all agents on this host. Leave blank to clear. ",
            "Support depends on the daemon and provider. Ait 0.3.16 saves this setting but omits it when starting Codex. ",
            "For that version, use System prompt on an individual new agent."
        );
        self.form(
            "Host system prompt",
            info,
            tr("Save"),
            vec![
                Field::new("Instructions", "Instructions for agents on this host")
                    .value(&current)
                    .multiline(),
            ],
            w,
            cx,
            move |s, values, _, _| {
                if text(&s.overview.config, "appendSystemPrompt") != current {
                    return Err(
                        "The instructions changed on the host. Reopen to see the latest version."
                            .into(),
                    );
                }
                s.set_daemon(json!({"appendSystemPrompt":values[0]}));
                Ok(())
            },
        );
    }

    pub(super) fn metadata_settings(&self, p: Palette, cx: &mut Cx) -> Div {
        let config = &self.overview.config;
        let selected = &config["metadataGeneration"]["providers"][0];
        let mut panel = col().w_full().flex_shrink_0();
        if config["metadataGeneration"].is_object() {
            panel = panel.child(rule(p)).child(
                super::settings::setting_row(p, tr("Metadata generation"))
                    .child(muted(p, label(&selection_label(selected), 36)))
                    .child(button(
                        "metadata-model",
                        "Choose…",
                        cx,
                        Self::metadata_picker,
                    )),
            );
        }
        if let Some(prompt) = config["appendSystemPrompt"].as_str() {
            panel = panel.child(rule(p)).child(
                super::settings::setting_row(p, "Host system prompt")
                    .child(muted(
                        p,
                        if prompt.is_empty() {
                            tr("None")
                        } else {
                            "Configured"
                        },
                    ))
                    .child(button(
                        "host-instructions",
                        tr("Edit…"),
                        cx,
                        Self::host_prompt,
                    )),
            );
        }
        if let Some(enabled) = config["mcp"]["injectIntoAgents"].as_bool() {
            let switch = super::settings::switch(
                "inject-mcp",
                tr("Offer Ait MCP tools to agents"),
                enabled,
                p,
                cx,
                move |s, w, cx| {
                    let description = if enabled {
                        "Agents may lose access to Ait tools. This setting affects all clients connected to this host."
                    } else {
                        "Supported agents will be offered Ait tools, which may include starting other agents and operating workspaces. Only enable for agents you trust."
                    };
                    s.form(
                        "Change access to Ait tools?",
                        description,
                        if enabled { tr("Disable") } else { tr("Enable") },
                        vec![],
                        w,
                        cx,
                        move |s, _, _, _| {
                            s.set_daemon(json!({"mcp":{"injectIntoAgents":!enabled}}));
                            Ok(())
                        },
                    );
                },
            );
            panel = panel.child(rule(p)).child(
                super::settings::setting_row(p, tr("Offer Ait MCP tools to agents")).child(switch),
            );
        }
        panel
    }
}
