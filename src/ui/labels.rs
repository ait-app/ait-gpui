use super::*;
use gpui::Div;

const COLORS: [(&str, u32); 10] = [
    ("violet", 0x8853c1),
    ("sky", 0x2386bf),
    ("emerald", 0x309166),
    ("orange", 0xc86b2d),
    ("pink", 0xd34e8a),
    ("indigo", 0x7069dd),
    ("teal", 0x268e92),
    ("red", 0xd45050),
    ("amber", 0xb58528),
    ("blue", 0x4285cf),
];

fn normalize(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Desktop {
    pub(super) fn label_color(&self, name: &str) -> Hsla {
        let color = self.dir.labels.get(name).map(String::as_str);
        rgb(COLORS
            .iter()
            .find(|c| Some(c.0) == color)
            .map_or(0x92929c, |c| c.1))
        .into()
    }
    pub(super) fn label_chip(&self, name: &str) -> Div {
        let color = self.label_color(name);
        row()
            .rounded(px(5.))
            .px(px(7.))
            .h(px(21.))
            .max_w(px(128.))
            .gap(px(5.))
            .bg(color.opacity(0.12))
            .child(dot(color))
            .child(line(name.to_owned()).text_size(px(11.5)))
    }
    pub(super) fn workspace_labels(&mut self, wid: &str, w: &mut Window, cx: &mut Cx) {
        let Some(ws) = self.dir.workspaces.rows.get(wid) else {
            return;
        };
        let mut choices = Vec::new();
        for (name, color) in &self.dir.labels {
            let assigned = ws.labels.contains(name);
            let id = wid.to_owned();
            let label = json!({"name":name,"color":color});
            let verb = if assigned { tr("Remove") } else { "Assign" };
            choices.push(
                Choice::new("tag", name, format!("{verb} · {color}"), move |s, _, _| {
                    s.set_label(&id, label.clone(), !assigned);
                })
                .selected(assigned),
            );
        }
        let id = wid.to_owned();
        choices.push(Choice::new(
            "tag-plus",
            "Create and assign a label",
            "",
            move |s, w, cx| s.edit_label(&id, None, w, cx),
        ));
        if !self.dir.labels.is_empty() && self.supports("workspace.label.update") {
            let id = wid.to_owned();
            choices.push(Choice::new(
                "pencil",
                tr("Manage labels"),
                "All host workspaces",
                move |s, w, cx| s.manage_labels(&id, w, cx),
            ));
        }
        self.picker(format!("Labels · {}", ws.title()), choices, w, cx);
    }
    fn set_label(&mut self, id: &str, label: Value, assigned: bool) {
        let id = id.to_owned();
        self.rpc(
            "workspace.label.assignment.set",
            json!({"workspaceId":id,"label":label,"assigned":assigned}),
            move |s, d, _, _| {
                if let Some(ws) = s.dir.workspaces.rows.get_mut(&id) {
                    ws.labels = array(&d, "workspaceLabels")
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                }
                s.success(if assigned {
                    "Label assigned"
                } else {
                    "Label removed"
                });
            },
        );
    }
    fn manage_labels(&mut self, wid: &str, w: &mut Window, cx: &mut Cx) {
        let choices = self
            .dir
            .labels
            .iter()
            .map(|(name, color)| {
                let id = wid.to_owned();
                let name = name.clone();
                Choice::new("tag", name.clone(), color, move |s, w, cx| {
                    let edit = name.clone();
                    let remove = name.clone();
                    let id = id.clone();
                    s.picker(
                        name.clone(),
                        vec![
                            Choice::new(
                                "pencil",
                                tr("Edit label"),
                                "Rename or change color",
                                move |s, w, cx| s.edit_label(&id, Some(edit.clone()), w, cx),
                            ),
                            Choice::new(
                                "trash",
                                "Delete label",
                                "Remove from all workspaces",
                                move |s, _, _| s.inspect_label_delete(&remove),
                            )
                            .danger(),
                        ],
                        w,
                        cx,
                    );
                })
            })
            .collect();
        self.picker("Manage host labels", choices, w, cx);
    }
    fn edit_label(&mut self, wid: &str, old: Option<String>, w: &mut Window, cx: &mut Cx) {
        let id = wid.to_owned();
        let (title, description) = if old.is_some() {
            (
                tr("Edit label"),
                "Changes apply to every workspace that uses this label.",
            )
        } else {
            (
                tr("Create label"),
                "This label will be available on all workspaces on this host.",
            )
        };
        self.form(
            title,
            description,
            "Choose color",
            vec![Field::new(tr("Name"), tr("Label name")).value(old.clone().unwrap_or_default())],
            w,
            cx,
            move |s, v, w, cx| {
                let name = normalize(&v[0]);
                if name.is_empty() {
                    return Err("Enter a name for this label.".into());
                }
                if s.dir
                    .labels
                    .keys()
                    .any(|n| Some(n) != old.as_ref() && n.to_lowercase() == name.to_lowercase())
                {
                    return Err("A label with that name already exists.".into());
                }
                let selected = old.as_ref().and_then(|n| s.dir.labels.get(n));
                let choices = COLORS
                    .iter()
                    .map(|&(color, _)| {
                        let (name, old, id) = (name.clone(), old.clone(), id.clone());
                        Choice::new("palette", color, "", move |s, _, _| {
                            if let Some(old) = &old {
                                s.rpc(
                                    "workspace.label.update",
                                    json!({"name":old,"newName":name,"color":color}),
                                    |s, _, _, _| s.success("Label updated"),
                                );
                            } else {
                                s.set_label(&id, json!({"name":name,"color":color}), true);
                            }
                        })
                        .selected(selected.is_some_and(|old| old == color))
                    })
                    .collect();
                s.picker(format!("Color for {name}"), choices, w, cx);
                Ok(())
            },
        );
    }
    fn inspect_label_delete(&mut self, name: &str) {
        let name = name.to_owned();
        self.rpc(
            "workspace.label.delete.inspect",
            json!({"name":name}),
            move |s, d, w, cx| {
                let count = d["affectedWorkspaceCount"].as_u64().unwrap_or_default();
                s.confirm(
                    format!("Delete “{name}”?"),
                    format!(
                        "This removes the label from all {count} affected workspaces on this host."
                    ),
                    tr("Delete"),
                    w,
                    cx,
                    move |s, _, _| {
                        s.rpc(
                            "workspace.label.delete",
                            json!({"name":name}),
                            |s, _, _, _| s.success("Label deleted"),
                        );
                    },
                );
            },
        );
    }
}
