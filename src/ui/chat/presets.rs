use super::*;

/// Provider and agent scope must stay fixed across the descriptor/list
/// requests, even if the user switches workspaces while a host is busy.
#[derive(Clone)]
struct Library {
    provider: String,
    cwd: String,
    agent: Option<String>,
    manage: bool,
    descriptor: Value,
}
impl Library {
    fn active(&self, s: &Desktop) -> bool {
        if s.modal.is_some() || self.cwd != s.cwd() {
            return false;
        }
        if self.manage {
            return s.page == Page::Settings;
        }
        s.page == Page::Workspace
            && self.agent.as_deref() == s.agent_id()
            && self.provider == s.current_selection().provider
            && matches!(s.tab(), Tab::Agent(_) | Tab::New | Tab::Draft(_))
    }
    fn params(&self) -> Value {
        let mut params = json!({"provider":self.provider});
        if !self.cwd.is_empty() {
            params["cwd"] = json!(self.cwd);
        }
        params
    }
}

fn preset_summary(p: &Value) -> String {
    ["source", "model", "thinkingOptionId"]
        .into_iter()
        .map(|k| text(p, k))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}
impl Desktop {
    pub(super) fn model_presets(&mut self, _: &mut Window, _: &mut Cx) {
        self.browse_presets(self.current_selection().provider, false)
    }
    pub(in crate::ui) fn manage_provider_presets(&mut self, provider: &str) {
        self.browse_presets(provider.to_owned(), true);
    }
    fn browse_presets(&mut self, provider: String, manage: bool) {
        let mut library = Library {
            cwd: self.cwd().to_owned(),
            provider,
            manage,
            agent: if manage {
                None
            } else {
                self.agent_id().map(str::to_owned)
            },
            descriptor: Value::Null,
        };
        self.rpc(
            "provider.presets.describe",
            library.params(),
            move |s, d, _, _| {
                if !library.active(s) {
                    return;
                }
                library.descriptor = d["descriptor"].clone();
                let (method, params) = if let Some(id) = &library.agent {
                    ("agent.model_preset.context", json!({"agentId":id}))
                } else {
                    ("provider.presets.list", library.params())
                };
                s.rpc(method, params, move |s, list, w, cx| {
                    if library.active(s) {
                        s.preset_library(library, list, w, cx);
                    }
                });
            },
        );
    }
    fn preset_library(&mut self, library: Library, list: Value, w: &mut Window, cx: &mut Cx) {
        let current = if library.manage {
            self.catalog
                .get(&library.provider)
                .map(Selection::for_provider)
                .unwrap_or_default()
        } else {
            self.current_selection()
        };
        let mut choices = vec![];
        if list["selectedModelPreset"].is_object() && list["selectedAvailable"] == false {
            choices.push(Choice::new(
                "circle-alert",
                format!(
                    "{} is unavailable",
                    text(&list["selectedModelPreset"], "name")
                ),
                "Choose a model to leave this preset",
                Self::pick_model,
            ));
        }
        for entry in array(&list, "presets") {
            let selected = if library.agent.is_some() {
                let selected = &list["selectedModelPreset"];
                selected["name"] == entry["name"] && selected["source"] == entry["source"]
            } else {
                current
                    .preset
                    .as_ref()
                    .is_some_and(|p| entry["name"] == p.name && entry["source"] == p.source)
            };
            let name = text(entry, "name");
            let lib = library.clone();
            let preset = entry.clone();
            choices.push(
                Choice::new("box", name, preset_summary(&preset), move |s, w, cx| {
                    s.preset_actions(&lib, &preset, w, cx);
                })
                .selected(selected),
            );
        }
        if library.agent.is_none() && current.preset.is_some() {
            choices.push(Choice::new(
                "x",
                "Clear preset",
                "Restore previous role and reasoning settings",
                |s, _, cx| {
                    let mut next = s.current_selection();
                    next.clear_preset();
                    s.apply_config(next, json!({}), cx);
                },
            ));
        }
        if library.descriptor["canCreate"] == true {
            let lib = library.clone();
            let preset = current.as_preset();
            choices.push(Choice::new(
                "plus",
                if library.manage {
                    tr("New model preset")
                } else {
                    "Save as model preset"
                },
                preset_summary(&preset),
                move |s, w, cx| {
                    s.preset_form(&lib, &preset, false, w, cx);
                },
            ));
        }
        if choices.is_empty() {
            let reason = library.descriptor["reason"]
                .as_str()
                .unwrap_or("No model presets are available for this provider.");
            self.fail(reason);
            return;
        }
        self.picker(
            format!("{} model presets", provider_label(&library.provider)),
            choices,
            w,
            cx,
        );
    }
    fn preset_actions(&mut self, library: &Library, entry: &Value, w: &mut Window, cx: &mut Cx) {
        let allowed = entry["editable"] == true;
        let mut actions = vec![];
        let lib = library.clone();
        let preset = entry.clone();
        if !library.manage
            && matches!(
                preset["source"].as_str(),
                Some("ait" | "global" | "project")
            )
        {
            actions.push(Choice::new(
                "check",
                "Use this preset",
                preset_summary(&preset),
                move |s, _, cx| {
                    if !lib.active(s) {
                        return;
                    }
                    if let Some(id) = &lib.agent {
                        let params =
                            json!({"agentId":id,"source":preset["source"],"name":preset["name"]});
                        let id = id.clone();
                        s.rpc("agent.model_preset.select", params, move |s, _, _, _| {
                            if s.agent_id() == Some(id.as_str()) {
                                s.reload_agent();
                            }
                            s.success("Model preset applied");
                        });
                    } else {
                        let mut next = s.current_selection();
                        next.apply_preset(&lib.cwd, &preset);
                        s.apply_config(next, json!({}), cx);
                    }
                },
            ));
        }
        if allowed && library.descriptor["canEdit"] == true {
            let lib = library.clone();
            let preset = entry.clone();
            actions.push(Choice::new("pencil", "Edit preset", "", move |s, w, cx| {
                s.preset_form(&lib, &preset, true, w, cx)
            }));
        }
        if allowed && library.descriptor["canDelete"] == true {
            let mut params = library.params();
            params["name"] = entry["name"].clone();
            let name = text(entry, "name");
            actions.push(
                Choice::new(
                    "trash",
                    "Delete preset",
                    "Remove from the provider library",
                    move |s, w, cx| {
                        let params = params.clone();
                        s.confirm(
                            format!("Delete “{name}”?"),
                            "This affects all clients. Agents using this preset will need a new model or preset before their next message.",
                            tr("Delete"),
                            w,
                            cx,
                            move |s, _, _| {
                                s.rpc("provider.presets.delete", params.clone(), |s, d, _, cx| {
                                    if s.selection
                                        .preset
                                        .as_ref()
                                        .is_some_and(|p| p.name == d["deleted"])
                                        && d["provider"] == s.selection.provider
                                    {
                                        s.selection.clear_preset();
                                        s.remember_workspace(cx);
                                    }
                                    s.success("Preset deleted");
                                });
                            },
                        );
                    },
                )
                .danger(),
            );
        }
        if library.manage || actions.is_empty() {
            let name = text(entry, "name");
            let body = serde_json::to_string_pretty(entry).unwrap_or_default();
            actions.push(Choice::new(
                "eye",
                "View preset",
                preset_summary(entry),
                move |s, w, cx| {
                    s.reader(name.clone(), format!("```json\n{body}\n```"), vec![], w, cx);
                },
            ));
        }
        self.picker(text(entry, "name"), actions, w, cx);
    }
    fn preset_form(
        &mut self,
        library: &Library,
        preset: &Value,
        edit: bool,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let mut params = library.params();
        let rename = !edit || library.descriptor["canRename"] == true;
        let name = text(preset, "name");
        if edit {
            params["original"] = json!(name);
        }
        let roles = preset["featureValues"].clone();
        let title = if edit {
            format!("Edit preset · {name}")
        } else {
            "Save as model preset".into()
        };
        let mut fields = vec![];
        if rename {
            fields.push(Field::new(tr("Name"), tr("Preset name")).value(&name));
        }
        fields.push(Field::new(tr("Model"), tr("Model ID")).value(text(preset, "model")));
        fields.push(
            Field::new(tr("Reasoning"), "Thinking option ID (optional)")
                .value(text(preset, "thinkingOptionId")),
        );
        let backend = if library.descriptor["backend"] == "native" {
            "the provider’s native library"
        } else {
            "Ait’s library on this host"
        };
        let body = format!(
            "Saved to {backend}. The preset keeps model roles and fallbacks. Permissions are separate."
        );
        self.form(title, body, tr("Save"), fields, w, cx, move |s, v, _, _| {
            let name = if rename { v[0].trim() } else { &name };
            let model = v[usize::from(rename)].trim();
            let thinking = v[usize::from(rename) + 1].trim();
            if name.is_empty() || name.chars().count() > 256 {
                return Err("Use a name between 1 and 256 characters.".into());
            }
            if model.is_empty() || model.chars().count() > 16 * 1024 {
                return Err("Enter a model ID between 1 and 16,384 characters.".into());
            }
            if thinking.chars().count() > 256 {
                return Err("The reasoning option ID can be up to 256 characters.".into());
            }
            let mut data = params.clone();
            data["preset"] = json!({"name":name,"model":model});
            if roles.is_object() {
                data["preset"]["featureValues"] = roles.clone();
            }
            if !thinking.is_empty() {
                data["preset"]["thinkingOptionId"] = json!(thinking);
            }
            s.rpc("provider.presets.save", data, |s, _, _, _| {
                s.success("Model preset saved")
            });
            Ok(())
        });
    }
}
