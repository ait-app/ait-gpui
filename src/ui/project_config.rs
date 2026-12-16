//! Repository configuration is distinct from host-wide daemon settings. The
//! selected project can be different from the workspace currently in view.
use super::*;

impl Desktop {
    pub(super) fn project_settings(&mut self, root: String) {
        let name = self
            .dir
            .projects
            .rows
            .values()
            .find(|p| p.project_root_path == root)
            .map(|p| p.name().to_owned())
            .unwrap_or_else(|| filename(&root).into());
        self.request(
            "project.config.read",
            json!({"repoRoot":root}),
            move |s, response, w, cx| {
                let result = response.and_then(|data| ProjectConfig::read(&data));
                match result {
                    Ok(config) if s.modal.is_none() => {
                        s.config_actions(Rc::new(config), name, w, cx)
                    }
                    Ok(_) => {}
                    Err(error) => s.fail(error),
                }
            },
        );
    }

    pub(super) fn workspace_settings(&mut self, _: &mut Window, _: &mut Cx) {
        if let Some(ws) = self.workspace() {
            self.project_settings(ws.project_root_path.clone());
        }
    }

    fn config_actions(
        &mut self,
        config: Rc<ProjectConfig>,
        name: String,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let mut choices = vec![];
        let source = config.clone();
        choices.push(Choice::new(
            "file-code",
            "View ait.json",
            &config.root,
            move |s, w, cx| {
                let content = serde_json::to_string_pretty(&source.raw).unwrap_or_default();
                s.show_project_json("Project configuration", content, w, cx);
            },
        ));
        if let Some(content) = self.overview.config_recovery.get(&config.root).cloned() {
            choices.push(Choice::new(
                "clock",
                "Recover previous edit",
                "Copy the last unsaved configuration",
                move |s, w, cx| {
                    s.show_project_json("Unsaved configuration", content.clone(), w, cx);
                },
            ));
        }
        if self.supports("project.config.write") {
            let item = config.clone();
            choices.push(Choice::new(
                "git-branch",
                "Worktree commands",
                "Setup and teardown",
                move |s, w, cx| s.edit_lifecycle(item.clone(), w, cx),
            ));
            let item = config.clone();
            choices.push(Choice::new(
                "wand-sparkles",
                "Git instructions",
                "Branches, commits and pull requests",
                move |s, w, cx| s.edit_metadata(item.clone(), w, cx),
            ));
            let item = config.clone();
            choices.push(Choice::new(
                "plus",
                tr("Add script"),
                "Add a command to ait.json",
                move |s, w, cx| s.edit_project_script(item.clone(), None, w, cx),
            ));
            if let Some(scripts) = config.raw["scripts"].as_object() {
                for name in scripts.keys() {
                    let item = config.clone();
                    let script = name.clone();
                    let [command, _, _] = config.script(name);
                    choices.push(Choice::new(
                        "square-terminal",
                        format!("Script · {name}"),
                        label(&command, 90),
                        move |s, w, cx| {
                            s.project_script_actions(item.clone(), script.clone(), w, cx);
                        },
                    ));
                }
            }
        }
        self.picker(format!("Project settings · {name}"), choices, w, cx);
    }

    fn edit_lifecycle(&mut self, config: Rc<ProjectConfig>, w: &mut Window, cx: &mut Cx) {
        let [setup, teardown] = config.lifecycle();
        self.form(
            "Worktree commands",
            "The host can run these commands when creating or removing worktrees. Only save commands you trust. Leave a field empty to remove it.",
            "Save to ait.json",
            vec![Field::new(tr("Setup"), "One command per line").multiline().value(setup), Field::new(tr("Teardown"), "One command per line").multiline().value(teardown)],
            w,
            cx,
            move |s, fields, _, _| {
                let next = config.change_lifecycle(&fields[0], &fields[1]);
                s.save_project_settings(&config, next)
            },
        );
    }
    fn edit_metadata(&mut self, config: Rc<ProjectConfig>, w: &mut Window, cx: &mut Cx) {
        let fields = [tr("Branch name"), "Commit message", tr("Pull request")]
            .into_iter()
            .zip(config.metadata())
            .map(|(name, value)| {
                Field::new(name, "Optional instructions")
                    .multiline()
                    .value(value)
            })
            .collect();
        self.form("Git instructions", "Save generation instructions in the project’s ait.json. They apply to this project on the host.", "Save to ait.json", fields, w, cx, move |s, values, _, _| {
            s.save_project_settings(&config, config.change_metadata(values))
        });
    }
    fn project_script_actions(
        &mut self,
        config: Rc<ProjectConfig>,
        name: String,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let item = config.clone();
        let title = name.clone();
        let edit = Choice::new(
            "pencil",
            "Edit script",
            "Command, type and port",
            move |s, w, cx| {
                s.edit_project_script(item.clone(), Some(title.clone()), w, cx);
            },
        );
        let title = name.clone();
        let remove = Choice::new(
            "trash",
            "Remove script",
            "Remove the definition from ait.json",
            move |s, w, cx| {
                let config = config.clone();
                let name = name.clone();
                s.confirm(
                    format!("Remove “{name}”?"),
                    "Existing runs will continue. The script will be removed from this project.",
                    tr("Remove"),
                    w,
                    cx,
                    move |s, _, _| {
                        if let Err(error) =
                            s.save_project_settings(&config, config.remove_script(&name))
                        {
                            s.fail(error);
                        }
                    },
                );
            },
        )
        .danger();
        self.picker(title, vec![edit, remove], w, cx);
    }
    fn edit_project_script(
        &mut self,
        config: Rc<ProjectConfig>,
        name: Option<String>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let [command, kind, port] = config.script(name.as_deref().unwrap_or_default());
        let title = if name.is_some() {
            "Edit script"
        } else {
            tr("Add script")
        };
        self.form(
            title,
            "The command runs on the connected host when you start the script. Saving only updates ait.json.",
            "Save to ait.json",
            vec![
                Field::new(tr("Script name"), tr("Build")).value(name.clone().unwrap_or_default()),
                Field::new(tr("Command"), "cargo build").value(command).multiline(),
                Field::new("Type", tr("Optional")).value(kind),
                Field::new(tr("Port"), tr("Optional")).value(port),
            ],
            w,
            cx,
            move |s, values, _, _| {
                let next = config.edit_script(name.as_deref(), values)?;
                s.save_project_settings(&config, next)
            },
        );
    }

    fn save_project_settings(&mut self, config: &ProjectConfig, next: Value) -> Result<(), String> {
        if config.raw == next {
            return Ok(());
        }
        if self.views.iter().any(|(id, view)| {
            self.dir
                .workspaces
                .rows
                .get(id)
                .is_some_and(|ws| ws.cwd == config.root)
                && view
                    .editors
                    .get(&Tab::File("ait.json".into()))
                    .is_some_and(|doc| doc.dirty)
        }) {
            return Err(
                "Save or discard your changes to ait.json in the file editor first.".into(),
            );
        }
        let root = config.root.clone();
        let params = config.write(&next);
        let queued = self.request("project.config.write", params, move |s, response, w, cx| {
            let result = response.and_then(|data| ProjectConfig::read(&data));
            match result {
                Ok(_) => {
                    s.overview.config_recovery.remove(&root);
                    s.success("Saved project settings to ait.json");
                    if s.workspace().is_some_and(|ws| ws.project_root_path == root) {
                        s.load_scripts();
                        if s.panel_open && s.panel != Panel::Scripts {
                            s.load_panel();
                        }
                        if s.tab() == &Tab::File("ait.json".into())
                            && s.cwd() == root
                            && !s.has_edits()
                        {
                            s.reload_document(w, cx);
                        }
                    }
                }
                Err(error) => {
                    let content = serde_json::to_string_pretty(&next).unwrap_or_default();
                    s.overview
                        .config_recovery
                        .insert(root.clone(), content.clone());
                    if s.modal.is_none() {
                        s.show_project_json(&error, content, w, cx);
                    } else {
                        s.fail(format!("{error} Recover your edit in Project settings."));
                    }
                }
            }
        });
        if queued {
            Ok(())
        } else {
            Err("Reconnect to save these project settings.".into())
        }
    }
    fn show_project_json(&mut self, heading: &str, content: String, w: &mut Window, cx: &mut Cx) {
        let action = Choice::new("copy", "Copy JSON", "", {
            let content = content.clone();
            move |s, _, cx| s.copy(content.clone(), cx)
        });
        self.reader(
            heading,
            format!("~~~~json\n{content}\n~~~~"),
            vec![action],
            w,
            cx,
        );
    }
}
