use super::*;

#[derive(Clone)]
struct SkillSelection {
    available: BTreeSet<String>,
    installed: BTreeSet<String>,
    // None follows the bundle, including newly added skills.
    custom: Option<BTreeSet<String>>,
}
fn skill_names(data: &Value, key: &str) -> BTreeSet<String> {
    array(data, key)
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
impl SkillSelection {
    fn from_status(data: &Value) -> Self {
        Self {
            available: skill_names(data, "available"),
            installed: skill_names(data, "installed"),
            custom: (data["selection"]["mode"] == "custom")
                .then(|| skill_names(&data["selection"], "skills")),
        }
    }
    fn contains(&self, name: &str) -> bool {
        self.custom
            .as_ref()
            .map_or(&self.available, |s| s)
            .contains(name)
    }
    fn toggled(&self, name: &str) -> Self {
        let mut next = self.clone();
        let selected = next.custom.get_or_insert_with(|| self.available.clone());
        if !selected.remove(name) {
            selected.insert(name.to_owned());
        }
        next
    }
    fn payload(&self) -> Value {
        match &self.custom {
            Some(selected) => json!({"mode":"custom","skills":selected}),
            None => json!({"mode":"all"}),
        }
    }
}
impl Desktop {
    pub(super) fn manage_skills(&mut self, _: &mut Window, _: &mut Cx) {
        self.rpc("agent.skills.get_status", json!({}), |s, d, w, cx| {
            if s.page != Page::Settings || s.modal.is_some() {
                return;
            }
            let state = SkillSelection::from_status(&d);
            let status = match d["state"].as_str() {
                Some("not-installed") => tr("Not installed"),
                Some("up-to-date") => tr("Up to date"),
                _ => "Changes available",
            };
            let mut actions = vec![];
            let summary = format!("{} installed · {} available", state.installed.len(), state.available.len());
            let installed = state.installed.iter().cloned().collect::<Vec<_>>().join(", ");
            if s.supports("agent.skills.save_selection") {
                actions.push(Choice::new("list-checks", tr("Choose skills"), summary, move |s, w, cx| {
                    s.choose_skills(state.clone(), w, cx);
                }));
            }
            if s.supports("agent.skills.reconcile") {
                let changes = array(&d, "ops").iter().map(|op| format!("{} {}", text(op, "kind"), text(op, "name"))).collect::<Vec<_>>().join("\n");
                let detail = if changes.is_empty() { "Reapply the current skill selection on this host.".into() } else { format!("Apply these changes on this host?\n{changes}") };
                actions.push(Choice::new("refresh-cw", "Install or update selected skills", status, move |s, w, cx| {
                    s.form("Synchronize agent skills", detail.clone(), tr("Apply"), vec![], w, cx, |s, _, _, _| {
                        s.rpc("agent.skills.reconcile", json!({}), |s, _, _, _| s.success("Agent skills synchronized"));
                        Ok(())
                    });
                }));
            }
            if !installed.is_empty() && s.supports("agent.skills.uninstall") {
                actions.push(
                    Choice::new("trash", "Uninstall managed skills", installed.clone(), move |s, w, cx| {
                        let detail = format!("This pauses automatic installation and removes these Ait skills from this host.\n{installed}");
                        s.confirm("Uninstall managed skills?", detail, tr("Uninstall"), w, cx, |s, _, _| {
                            s.rpc("agent.skills.uninstall", json!({}), |s, _, _, _| s.success("Managed skills uninstalled"));
                        });
                    })
                    .danger(),
                );
            }
            s.picker(format!("Agent skills · {status}"), actions, w, cx);
        });
    }
    fn choose_skills(&mut self, state: SkillSelection, w: &mut Window, cx: &mut Cx) {
        let count = state.custom.as_ref().unwrap_or(&state.available).len();
        let mut actions = vec![];
        let selection = state.payload();
        actions.push(Choice::new(
            "check",
            "Save and install",
            format!("{count} selected"),
            move |s, _, _| s.save_skills(selection.clone(), None),
        ));
        let mut all = state.clone();
        all.custom = None;
        actions.push(
            Choice::new(
                "list-checks",
                tr("All skills"),
                "Include future additions to the bundle",
                move |s, w, cx| {
                    s.choose_skills(all.clone(), w, cx);
                },
            )
            .selected(state.custom.is_none()),
        );
        let mut names = state.available.clone();
        if let Some(custom) = &state.custom {
            names.extend(custom.iter().cloned());
        }
        let state = Rc::new(state);
        for name in names {
            let selected = state.contains(&name);
            let status = if !state.available.contains(&name) {
                tr("Unavailable")
            } else if state.installed.contains(&name) {
                tr("Installed")
            } else {
                tr("Available")
            };
            let current = state.clone();
            actions.push(
                Choice::new("sparkles", name.clone(), status, move |s, w, cx| {
                    s.choose_skills(current.toggled(&name), w, cx);
                })
                .selected(selected),
            );
        }
        self.picker(tr("Choose skills"), actions, w, cx);
    }
    fn save_skills(&mut self, selection: Value, removals: Option<Value>) {
        let mut params = json!({"selection":selection});
        if let Some(removals) = removals {
            params["confirmedRemovals"] = removals;
        }
        self.rpc("agent.skills.save_selection", params, move |s, d, w, cx| {
            let request = &d["confirmationRequired"];
            if request.is_null() {
                s.success("Agent skills updated");
                return;
            }
            let removals = skill_names(request, "removals")
                .into_iter()
                .collect::<Vec<_>>();
            if removals.is_empty() {
                s.fail("The host did not specify the required removals.");
                return;
            }
            let detail = format!(
                "Saving this selection will remove these managed skills from this host.\n{}",
                removals.join(", ")
            );
            s.confirm(
                tr("Remove deselected skills?"),
                detail,
                "Remove and save",
                w,
                cx,
                move |s, _, _| {
                    s.save_skills(selection.clone(), Some(json!(removals)));
                },
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editing_does_not_silently_subscribe_to_new_skills() {
        let initial = SkillSelection::from_status(
            &json!({"available":["test","docs"],"installed":["test"],"selection":{"mode":"all"}}),
        );
        let changed = initial.toggled("test");
        assert!(initial.contains("test"));
        assert_eq!(
            changed.payload(),
            json!({"mode":"custom","skills":["docs"]})
        );
        assert_eq!(
            changed.toggled("test").payload(),
            json!({"mode":"custom","skills":["docs","test"]})
        );
    }
}
