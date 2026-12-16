use super::*;

fn profile_caption(p: &Value) -> String {
    [
        provider_label(p["provider"].as_str().unwrap_or_default()).to_owned(),
        text(p, "model"),
        text(p, "thinkingOptionId"),
        text(p, "modeId"),
        text(p, "notes"),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}

// The host currently accepts only whole profile arrays. Re-read before
// writing, preserving unrelated edits and unknown fields from newer clients.
fn updated_profiles(
    config: &Value,
    field: &str,
    old: Option<&Value>,
    replacement: Option<&Value>,
) -> Result<Vec<Value>, String> {
    if !config[field].is_null() && !config[field].is_array() {
        return Err("The host sent an unknown profile format.".into());
    }
    let mut entries = array(config, field).to_vec();
    if let Some(old) = old {
        let Some(i) = entries.iter().position(|p| p["id"] == old["id"]) else {
            return Err("This profile was deleted on the host.".into());
        };
        if &entries[i] != old {
            return Err(
                "The profile changed on the host. Reopen it to see the latest version.".into(),
            );
        }
        if let Some(p) = replacement {
            entries[i] = p.clone();
        } else {
            entries.remove(i);
        }
    } else if let Some(p) = replacement {
        if entries.iter().any(|item| p["id"] == item["id"]) {
            return Err("A profile with this identifier already exists.".into());
        }
        entries.push(p.clone());
    }
    Ok(entries)
}
impl Desktop {
    pub(in crate::ui) fn manage_profiles(&mut self, _: &mut Window, _: &mut Cx) {
        self.list_profiles(true);
    }
    pub(super) fn list_profiles(&mut self, manage: bool) {
        let key = self.draft_key.clone();
        let page = self.page;
        self.rpc("daemon.config.get", json!({}), move |s, d, w, cx| {
            if s.page != page || s.modal.is_some() || !manage && s.draft_key != key {
                return;
            }
            let profiles = array(&d["config"], "agentProfiles");
            let current = s.current_selection();
            let mut choices = vec![];
            for p in profiles {
                if !manage && s.agent_id().is_some() && p["provider"] != current.provider {
                    continue;
                }
                let entry = p.clone();
                choices.push(Choice::new(
                    "bookmark",
                    text(p, "name"),
                    profile_caption(p),
                    move |s, w, cx| {
                        if manage {
                            s.profile_actions(&entry, w, cx);
                        } else {
                            s.use_profile(&entry, w, cx);
                        }
                    },
                ));
            }
            if manage {
                choices.push(Choice::new(
                    "plus",
                    tr("New profile"),
                    "Start from the default model of a provider",
                    Self::new_profile,
                ));
            } else {
                if !current.provider.is_empty() && s.supports("daemon.config.set") {
                    choices.push(Choice::new(
                        "plus",
                        "Save current configuration",
                        profile_caption(&current.profile()),
                        move |s, w, cx| {
                            s.profile_form(current.profile(), false, w, cx);
                        },
                    ));
                }
                if s.supports("daemon.config.set") {
                    choices.push(Choice::new(
                        "settings",
                        tr("Manage profiles"),
                        "Edit profiles on this host",
                        Self::manage_profiles,
                    ));
                }
            }
            s.picker(
                if manage {
                    "Manage agent profiles"
                } else {
                    "Apply an agent profile"
                },
                choices,
                w,
                cx,
            );
        });
    }
    fn use_profile(&mut self, profile: &Value, w: &mut Window, cx: &mut Cx) {
        let provider = text(profile, "provider");
        let mut next = if let Some(agent) = self.agent() {
            if provider != agent.provider || !agent.writable() {
                self.fail("This profile cannot be applied to this session.");
                return;
            }
            Selection::from_agent(agent)
        } else {
            let Some(entry) = self
                .catalog
                .get(&provider)
                .filter(|e| e["status"] == "ready" && e["enabled"] != false)
            else {
                self.fail(format!(
                    "{} is unavailable on this host.",
                    provider_label(&provider)
                ));
                return;
            };
            Selection::for_provider(entry)
        };
        let patch = next.apply_profile(profile);
        if self.agent().is_some() && patch == json!({}) {
            self.success("This profile contains no changes for this agent.");
            return;
        }
        let (mode, danger) = self.mode_label(&next);
        let detail = format!(
            "{}\nPermission mode will be “{mode}”.",
            profile_caption(profile)
        );
        let name = format!("Apply “{}”?", text(profile, "name"));
        if danger || next.mode != self.current_selection().mode {
            self.confirm(name, detail, tr("Apply"), w, cx, move |s, _, cx| {
                s.apply_config(next.clone(), patch.clone(), cx)
            });
        } else {
            self.apply_config(next, patch, cx);
        }
    }
    fn new_profile(&mut self, w: &mut Window, cx: &mut Cx) {
        let choices = self
            .catalog
            .entries
            .iter()
            .filter(|e| e["enabled"] != false)
            .map(|entry| {
                let profile = Selection::for_provider(entry).profile();
                Choice::new(
                    "cpu",
                    provider_label(&text(entry, "provider")),
                    text(&profile, "model"),
                    move |s, w, cx| {
                        s.profile_form(profile.clone(), false, w, cx);
                    },
                )
            })
            .collect();
        self.picker("Profile provider", choices, w, cx);
    }
    fn profile_actions(&mut self, profile: &Value, w: &mut Window, cx: &mut Cx) {
        let edit = profile.clone();
        let remove = profile.clone();
        let name = text(profile, "name");
        self.picker(
            name.clone(),
            vec![
                Choice::new(
                    "pencil",
                    tr("Edit profile"),
                    profile_caption(profile),
                    move |s, w, cx| s.profile_form(edit.clone(), true, w, cx),
                ),
                Choice::new(
                    "trash",
                    "Delete profile",
                    "Remove from this host",
                    move |s, w, cx| {
                        let old = remove.clone();
                        s.confirm(
                            format!("Delete “{name}”?"),
                            "Existing agents keep their settings.",
                            tr("Delete"),
                            w,
                            cx,
                            move |s, _, _| {
                                s.save_profile(Some(old.clone()), None);
                            },
                        );
                    },
                )
                .danger(),
            ],
            w,
            cx,
        );
    }
    fn profile_form(&mut self, profile: Value, edit: bool, w: &mut Window, cx: &mut Cx) {
        let provider = text(&profile, "provider");
        self.form(
            if edit {
                tr("Edit agent profile")
            } else {
                "Save agent profile"
            },
            format!(
                "{} · Saved on this host. Leave optional fields blank to inherit defaults.",
                provider_label(&provider)
            ),
            tr("Save"),
            vec![
                Field::new(tr("Name"), "Example profile").value(text(&profile, "name")),
                Field::new(tr("Model"), tr("Model ID")).value(text(&profile, "model")),
                Field::new(tr("Reasoning"), "Thinking option ID")
                    .value(text(&profile, "thinkingOptionId")),
                Field::new(tr("Permission mode"), "Mode ID").value(text(&profile, "modeId")),
                Field::new("Notes", "When should agents use this profile?")
                    .multiline()
                    .value(text(&profile, "notes")),
            ],
            w,
            cx,
            move |s, v, _, _| {
                if v[0].trim().is_empty() {
                    return Err("Enter a profile name.".into());
                }
                let mut next = profile.clone();
                for (k, value) in ["name", "model", "thinkingOptionId", "modeId", "notes"]
                    .iter()
                    .zip(v)
                {
                    if value.trim().is_empty() {
                        next.as_object_mut().unwrap().remove(*k);
                    } else {
                        next[*k] = json!(value.trim());
                    }
                }
                s.save_profile(edit.then(|| profile.clone()), Some(next));
                Ok(())
            },
        );
    }
    fn save_profile(&mut self, old: Option<Value>, replacement: Option<Value>) {
        self.save_host_profile("agentProfiles", old, replacement);
    }
    pub(in crate::ui) fn save_host_profile(
        &mut self,
        field: &'static str,
        old: Option<Value>,
        replacement: Option<Value>,
    ) {
        self.rpc(
            "daemon.config.get",
            json!({}),
            move |s, d, _, _| match updated_profiles(
                &d["config"],
                field,
                old.as_ref(),
                replacement.as_ref(),
            ) {
                Ok(profiles) => s.set_daemon(json!({(field):profiles})),
                Err(error) => s.fail(error),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_concurrent_profile_changes_and_detects_conflicts() {
        let first = json!({"id":"f","name":"one","future":true});
        let later = json!({"id":"other","name":"changed elsewhere"});
        let config = json!({"agentProfiles":[first,later]});
        let mut renamed = first.clone();
        renamed["name"] = "renamed".into();
        let updated =
            updated_profiles(&config, "agentProfiles", Some(&first), Some(&renamed)).unwrap();
        assert_eq!(updated[0]["future"], true);
        assert_eq!(updated[1], later);
        assert!(updated_profiles(&config, "agentProfiles", Some(&renamed), None).is_err());
    }
}
