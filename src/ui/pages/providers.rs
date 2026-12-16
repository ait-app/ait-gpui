//! Per-provider settings use the host's model catalog and native preset
//! descriptor. The legacy generic provider editor is unavailable in Ait v1.
use super::*;
mod connections;

fn model_name(model: &Value) -> String {
    let label = text(model, "label");
    if label.is_empty() {
        text(model, "id")
    } else {
        label
    }
}

fn model_summary(model: &Value) -> String {
    let mut parts = vec![text(model, "id")];
    if model["isDefault"] == true {
        parts.push(tr("Default").into());
    }
    if model["isSelectable"] == false {
        parts.push(tr("Unavailable").into());
    }
    parts.push(text(model, "description"));
    parts.retain(|p| !p.is_empty());
    parts.join(" · ")
}

impl Desktop {
    pub(super) fn provider_settings(&self, p: Palette, cx: &mut Cx) -> Div {
        let mut group = card(p);
        let providers = array(&self.overview.status, "providers");
        for (i, entry) in providers.iter().enumerate() {
            let id = text(entry, "provider");
            let provider = id.clone();
            let item = self.catalog.get(&id);
            let models = item.map(|v| array(v, "models")).unwrap_or_default();
            let enabled = self.overview.config["providers"][&id]["enabled"]
                .as_bool()
                .or_else(|| item.and_then(|v| v["enabled"].as_bool()))
                .unwrap_or(true);
            let ready = item.map_or(entry["available"] == true, |e| e["status"] == "ready");
            let caption = if !enabled {
                tr("Disabled").into()
            } else if ready {
                let count = models.len();
                let mut summary = match count {
                    0 => tr("Available").to_owned(),
                    1 => "1 model".to_owned(),
                    n => format!("{n} models"),
                };
                if let Some(default) = models.iter().find(|m| m["isDefault"] == true) {
                    summary.push_str(&format!(" · Default {}", model_name(default)));
                }
                summary
            } else if item.is_some_and(|e| e["status"] == "loading") {
                tr("Checking…").into()
            } else {
                item.and_then(|e| e["error"].as_str())
                    .or_else(|| entry["error"].as_str())
                    .unwrap_or(tr("Unavailable"))
                    .to_owned()
            };
            let heading = provider_label(&id).to_owned();
            let action = button(
                format!("provider-{id}"),
                tr("Details…"),
                cx,
                move |s, w, cx| s.provider_details(&provider, enabled, w, cx),
            );
            let entry = row()
                .w_full()
                .flex_shrink_0()
                .gap(px(8.))
                .px(px(15.))
                .h(px(48.))
                .child(dot(if ready && enabled { p.accent } else { p.faint }))
                .child(title(heading).w(px(152.)))
                .child(muted(p, caption).flex_1())
                .child(action.h(px(27.)));
            group = group.when(i != 0, |s| s.child(rule(p))).child(entry);
        }
        group
            .when(!providers.is_empty(), |s| s.child(rule(p)))
            .child(
                super::settings::setting_row(p, "Provider discovery").child(button(
                    "provider-refresh",
                    "Refresh models",
                    cx,
                    |s, _, _| s.load_providers(true),
                )),
            )
    }

    fn provider_details(&mut self, id: &str, enabled: bool, w: &mut Window, cx: &mut Cx) {
        let name = provider_label(id);
        let mut choices = vec![];
        if id == "ait-agent" && self.supports("provider.connection") {
            choices.push(Choice::new(
                "cpu",
                tr("Model providers"),
                "AIT Agent",
                Self::model_connections,
            ));
        }
        let catalog = self.catalog.get(id);
        let models = catalog.map(|e| array(e, "models")).unwrap_or_default();
        if !models.is_empty() {
            let key = id.to_owned();
            choices.push(Choice::new(
                "boxes",
                "Browse models",
                format!("{} models · search by label or ID", models.len()),
                move |s, w, cx| s.provider_models(&key, w, cx),
            ));
        }
        if id != "ait-agent"
            && self.supports("provider.presets.describe")
            && self.supports("provider.presets.list")
        {
            let key = id.to_owned();
            let cwd = self.cwd();
            choices.push(Choice::new(
                "box",
                "Manage model presets",
                if cwd.is_empty() { "Host library" } else { cwd },
                move |s, _, _| s.manage_provider_presets(&key),
            ));
        }
        if self.supports("provider.diagnostic") {
            let key = id.to_owned();
            choices.push(Choice::new(
                "stethoscope",
                "Run diagnostic",
                "Inspect the provider installation on this host",
                move |s, _, _| s.provider_diagnostic(key.clone()),
            ));
        }
        if self.supports("daemon.config.set") && self.overview.config.is_object() {
            if catalog.is_some_and(|v| v["supportsPromptSuggestions"] == true)
                && let Some(allowed) = self.overview.config["promptSuggestions"].as_bool()
            {
                let active = self.overview.config["providers"][id]["promptSuggestions"] != false;
                let key = id.to_string();
                let detail = if !allowed {
                    "The host has disabled all suggestions"
                } else if active {
                    "On · one extra model request per suggestion"
                } else {
                    tr("Off")
                };
                choices.push(Choice::new(
                    "message-square",
                    tr("Prompt suggestions"),
                    detail,
                    move |s, w, cx| s.provider_switch(&key, "promptSuggestions", active, w, cx),
                ));
            }
            let key = id.to_owned();
            choices.push(Choice::new(
                "power",
                if enabled {
                    "Disable provider"
                } else {
                    "Enable provider"
                },
                "Change availability for all clients on this host",
                move |s, w, cx| s.provider_switch(&key, "enabled", enabled, w, cx),
            ));
        }
        let key = id.to_string();
        choices.push(Choice::new(
            "refresh-cw",
            "Refresh models",
            "Repeat discovery on this host",
            move |s, _, _| s.refresh_provider(&key),
        ));
        self.picker(name, choices, w, cx);
    }

    fn provider_switch(
        &mut self,
        provider: &str,
        key: &'static str,
        active: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let action = if active { tr("Disable") } else { tr("Enable") };
        let name = provider_label(provider);
        let title = if key == "enabled" {
            format!("{action} {name}?")
        } else {
            format!("{action} suggestions for {name}?")
        };
        let mut body = "This setting applies to everyone on this host.".to_owned();
        if key == "promptSuggestions" && !active {
            body.push_str(" Each suggestion uses an extra model request.");
            if self.overview.config["promptSuggestions"] == false {
                body.push_str(" The host setting must also be enabled for suggestions to appear.");
            }
        }
        let id = provider.to_owned();
        self.form(title, body, action, vec![], w, cx, move |s, _, _, _| {
            s.set_daemon(json!({"providers":{(id.clone()):{(key):!active}}}));
            Ok(())
        });
    }

    fn refresh_provider(&mut self, id: &str) {
        if !self.supports("provider.snapshot.refresh") {
            self.load_providers(false);
            return;
        }
        let mut params = json!({"providers":[id]});
        if !self.cwd().is_empty() {
            params["cwd"] = json!(self.cwd());
        }
        self.rpc("provider.snapshot.refresh", params, |s, _, _, _| {
            s.load_providers(false);
            s.success("Refreshing models");
        });
    }

    fn provider_models(&mut self, provider: &str, w: &mut Window, cx: &mut Cx) {
        let Some(entry) = self.catalog.get(provider) else {
            self.fail("The catalog has changed. Refresh and try again.");
            return;
        };
        let mut choices = vec![];
        for model in array(entry, "models") {
            let id = text(model, "id");
            let name = model_name(model);
            let detail = model_summary(model);
            let provider = provider.to_string();
            let summary = serde_json::to_string_pretty(model).unwrap_or_default();
            choices.push(Choice::new("box", name.clone(), detail, move |s, w, cx| {
                let key = id.clone();
                let back = provider.clone();
                s.reader(
                    name.clone(),
                    format!("```json\n{summary}\n```"),
                    vec![
                        Choice::new("copy", "Copy model ID", "", move |s, _, cx| {
                            s.copy(key.clone(), cx)
                        }),
                        Choice::new("arrow-left", "Back to models", "", move |s, w, cx| {
                            s.provider_models(&back, w, cx)
                        }),
                    ],
                    w,
                    cx,
                );
            }));
        }
        self.picker(
            format!("{} models", provider_label(provider)),
            choices,
            w,
            cx,
        );
    }

    fn provider_diagnostic(&mut self, provider: String) {
        let name = provider_label(&provider).to_owned();
        self.success(format!("Checking {name}…"));
        self.rpc(
            "provider.diagnostic",
            json!({"provider":provider}),
            move |s, reply, w, cx| {
                if s.page != Page::Settings || s.modal.is_some() {
                    return;
                }
                if reply["provider"] != provider
                    || reply["diagnostic"].as_str().is_none_or(str::is_empty)
                {
                    s.fail("No diagnostic was returned for this provider.");
                    return;
                }
                let report = text(&reply, "diagnostic");
                let body = format!("```text\n{report}\n```");
                s.notice = None;
                s.reader(
                    format!("{name} diagnostic"),
                    body,
                    vec![
                        Choice::new("copy", "Copy report", "", move |s, _, cx| {
                            s.copy(report.clone(), cx)
                        }),
                        Choice::new("refresh-cw", "Run again", "", move |s, _, _| {
                            s.provider_diagnostic(provider.clone())
                        }),
                    ],
                    w,
                    cx,
                );
            },
        );
    }
}
