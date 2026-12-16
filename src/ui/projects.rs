use super::*;
mod launch;
pub(super) use launch::Launch;

impl Desktop {
    pub(super) fn local(&self) -> bool {
        matches!(self.connection.target, Target::Local)
    }
    pub(super) fn startup_host_label() -> (&'static str, &'static str) {
        if std::env::var_os("AIT_GPUI_URL").is_some() {
            (
                tr("Configured host"),
                tr("Use the connection from AIT_GPUI_URL"),
            )
        } else {
            (tr("Local host"), tr("Use the local daemon"))
        }
    }
    pub(super) fn host_picker(&mut self, window: &mut Window, cx: &mut Cx) {
        let (name, detail) = Self::startup_host_label();
        let mut choices = vec![
            Choice::new("monitor", name, detail, |s, w, cx| {
                s.change_host(Target::startup(), w, cx)
            }),
            Choice::new(
                "cloud",
                tr("Online service"),
                "Sign in and choose an online host",
                Self::show_online,
            ),
            Choice::new(
                "link",
                tr("Direct connection"),
                "Connect with an address and API token",
                Self::direct_host,
            ),
            Choice::new(
                "terminal",
                tr("SSH connection"),
                "Connect through an existing SSH host",
                Self::ssh_host,
            ),
            Choice::new(
                "refresh-cw",
                tr("Reconnect"),
                self.connection.host(),
                Self::connect,
            ),
        ];
        if self.connection.online() && self.scope().page(Page::Host) {
            choices.push(Choice::new(
                "activity",
                tr("Host monitor"),
                "CPU, memory, disk and network",
                |s, w, cx| s.show_page(Page::Host, w, cx),
            ));
        }
        self.saved_host_choices(&mut choices);
        self.picker(tr("Hosts"), choices, window, cx);
    }

    pub(super) fn direct_host(&mut self, window: &mut Window, cx: &mut Cx) {
        self.connection_form(false, window, cx);
    }
    pub(super) fn ssh_host(&mut self, window: &mut Window, cx: &mut Cx) {
        self.connection_form(true, window, cx);
    }
    fn connection_form(&mut self, ssh: bool, window: &mut Window, cx: &mut Cx) {
        let (heading, body, example) = if ssh {
            (
                tr("Connect over SSH"),
                concat!(
                    "Use a known SSH host with key-based access. The remote Ait daemon must be running. ",
                    "Enter the remote daemon’s API token below. It stays in memory."
                ),
                "ssh://user@host:22?daemonPort=7316",
            )
        } else {
            (
                tr("Connect to host"),
                concat!(
                    "Use wss:// for an encrypted connection or ssh:// for SSH. A host and port use plain WebSocket. ",
                    "The API token stays in memory."
                ),
                "127.0.0.1:7316",
            )
        };
        self.form(
            heading,
            body,
            tr("Connect"),
            vec![
                Field::new(tr("Host address"), example),
                Field::new(tr("API token"), "Ait server token").secret(),
            ],
            window,
            cx,
            move |s, v, w, cx| {
                let address = v[0].trim();
                let address = if ssh && !address.contains("://") {
                    format!("ssh://{address}")
                } else {
                    address.to_owned()
                };
                let endpoint = Endpoint::direct(&address, &v[1]).map_err(|e| e.to_string())?;
                if ssh && endpoint.tunnel.is_none() {
                    return Err("Use ssh://user@host or a host from your SSH configuration.".into());
                }
                s.connect_endpoint(endpoint, w, cx);
                Ok(())
            },
        );
    }

    pub(super) fn connect_endpoint(&mut self, endpoint: Endpoint, w: &mut Window, cx: &mut Cx) {
        if endpoint.cleartext_remote() {
            let notice = format!(
                "The connection to {} will send the API token and session data in clear text. Use this only on a trusted network.",
                endpoint.address()
            );
            self.confirm(
                "Connect without encryption?",
                notice,
                tr("Connect"),
                w,
                cx,
                move |s, w, cx| {
                    s.change_host(Target::Direct(endpoint.clone()), w, cx);
                },
            );
        } else {
            self.change_host(Target::Direct(endpoint), w, cx);
        }
    }

    pub(super) fn add_project(&mut self, window: &mut Window, cx: &mut Cx) {
        if !self.scope().host_access() {
            self.host_picker(window, cx);
            return;
        }
        if !self.connection.online() {
            self.host_picker(window, cx);
            return;
        }
        if !self.local() {
            if self.supports("directory.suggestions") {
                self.browse_project("", window, cx);
            } else {
                self.project_path(window, cx);
            }
            return;
        }
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Add project").into()),
        });
        let host = self.host_id().to_owned();
        cx.spawn_in(window, async move |view, cx| {
            let result = picker.await;
            let _ = view.update_in(cx, |s, _, cx| {
                if s.host_id() != host {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            s.open_project(path.to_string_lossy().into_owned());
                        }
                    }
                    Ok(Err(e)) => s.fail(e.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn project_path(&mut self, window: &mut Window, cx: &mut Cx) {
        self.form(
            tr("Open project"),
            format!("Enter an existing directory on {}.", self.connection.host()),
            tr("Open"),
            vec![Field::new(tr("Folder"), "/home/you/code/project")],
            window,
            cx,
            |s, v, _, _| {
                if v[0].trim().is_empty() {
                    return Err("Enter the project directory.".into());
                }
                s.open_project(v[0].trim().to_owned());
                Ok(())
            },
        );
    }

    pub(super) fn open_project(&mut self, cwd: String) {
        self.rpc("project.add", json!({"cwd":cwd}), move |s, value, _, _| {
            s.dir.projects.put(&value["project"]);
            s.rpc(
                "workspace.open",
                json!({"cwd":cwd}),
                Self::workspace_received,
            );
        });
    }

    pub(super) fn workspace_received(&mut self, data: Value, window: &mut Window, cx: &mut Cx) {
        if let Some(id) = self.dir.workspaces.put(&data["workspace"]) {
            self.select_workspace(id, window, cx);
        } else {
            self.fail("The host did not return a workspace.");
        }
    }

    pub(super) fn new_workspace(&mut self, window: &mut Window, cx: &mut Cx) {
        if !self.connection.online() {
            self.host_picker(window, cx);
            return;
        }
        if self.scope() == Scope::Workspace {
            self.fail("Choose another host or a shared project to create workspaces.");
            return;
        }
        let mut choices = vec![
            Choice::new(
                "folder-plus",
                tr("Add project"),
                tr("Open a folder on the host"),
                Self::add_project,
            ),
            Choice::new(
                "folder-open",
                tr("Open by path"),
                "Enter the full directory path",
                Self::project_path,
            ),
            Choice::new(
                "folder-closed",
                tr("Create folder"),
                "Make a new project directory",
                Self::create_folder,
            ),
        ];
        if self.supports("project.github.clone") {
            if self.supports("workspace.github.search_repositories") {
                choices.push(Choice::new(
                    "search",
                    tr("Search GitHub"),
                    "List and search repositories with the host’s GitHub account",
                    Self::search_github,
                ));
            }
            choices.push(Choice::new(
                "git-pull-request",
                tr("Clone from GitHub"),
                "Enter a repository name or URL",
                |s, w, cx| s.clone_form("", "https", w, cx),
            ));
        }
        if !self.scope().host_access() {
            choices.clear();
        }
        self.pending_launches(None, &mut choices);
        let mut projects = self.dir.projects.rows.values().collect::<Vec<_>>();
        projects.sort_by_key(|p| p.name().to_lowercase());
        choices.extend(projects.into_iter().map(|project| {
            let id = project.id.clone();
            Choice::new(
                "folder",
                project.name(),
                &project.project_root_path,
                move |s, w, cx| s.workspace_options(&id, w, cx),
            )
        }));
        self.picker(tr("New workspace"), choices, window, cx);
    }

    fn create_folder(&mut self, window: &mut Window, cx: &mut Cx) {
        self.form(
            tr("Create project folder"),
            "The host will create this folder and open it as a workspace.",
            tr("Create"),
            vec![
                Field::new(tr("Parent directory"), "/home/you/code"),
                Field::new(tr("Folder name"), "project"),
            ],
            window,
            cx,
            |s, v, _, _| {
                if v.iter().any(|x| x.trim().is_empty()) {
                    return Err("Enter a parent directory and name.".into());
                }
                s.rpc(
                    "project.create_directory",
                    json!({"parentPath":v[0],"name":v[1]}),
                    |s, data, _, _| {
                        if let Some(path) = data["directoryPath"].as_str() {
                            s.rpc(
                                "workspace.open",
                                json!({"cwd":path}),
                                Self::workspace_received,
                            );
                        } else {
                            s.fail("The host did not return a directory.");
                        }
                    },
                );
                Ok(())
            },
        );
    }

    pub(super) fn workspace_options(&mut self, id: &str, window: &mut Window, cx: &mut Cx) {
        let Some(project) = self.dir.projects.rows.get(id).cloned() else {
            return;
        };
        let mut choices = Vec::new();
        self.pending_launches(Some(id), &mut choices);
        for (mode, icon, name, detail) in [
            (
                "directory",
                "folder",
                tr("Local directory"),
                "Use the existing checkout",
            ),
            (
                "readonly",
                "lock",
                tr("Read-only"),
                "Restrict agent writes on the host",
            ),
            (
                "branch",
                "git-branch-plus",
                tr("New worktree"),
                "Create a branch from a base ref",
            ),
            (
                "sandbox",
                "shield-check",
                tr("Sandboxed worktree"),
                "Restrict agent writes to the new worktree",
            ),
            (
                "checkout",
                "git-branch",
                tr("Check out a branch"),
                "Open an existing branch in a worktree",
            ),
            (
                "change",
                "git-pull-request",
                tr("Check out a pull or merge request"),
                "Fetch by number with the host’s configured Git forge",
            ),
        ] {
            if (mode == "readonly" && !self.feature("workspace-readonly-v1"))
                || (mode == "sandbox" && !self.feature("workspace-sandbox-v1"))
                || (project.project_kind != "git" && !matches!(mode, "directory" | "readonly"))
            {
                continue;
            }
            let project = project.clone();
            choices.push(Choice::new(icon, name, detail, move |s, w, cx| {
                if mode == "checkout" && s.supports("checkout.branch.suggestions") {
                    let project = project.clone();
                    s.branch_search(
                        tr("Check out a branch"),
                        project.project_root_path.clone(),
                        w,
                        cx,
                        move |s, branch, w, cx| {
                            if s.dir
                                .projects
                                .rows
                                .get(&project.id)
                                .is_some_and(|p| p.project_root_path == project.project_root_path)
                            {
                                s.create_workspace(&project, mode, branch, w, cx);
                            } else {
                                s.fail("The project changed. Choose a branch again.");
                            }
                        },
                    );
                } else {
                    s.create_workspace(&project, mode, "", w, cx);
                }
            }));
        }
        if self.supports("project.config.read") {
            let root = project.project_root_path.clone();
            choices.push(Choice::new(
                "settings",
                tr("Project settings"),
                "Scripts, worktree setup and Git instructions",
                move |s, _, _| s.project_settings(root.clone()),
            ));
        }
        if !self.scope().host_access() {
            self.picker(project.name(), choices, window, cx);
            return;
        }
        if self.supports("project.rename") {
            let pid = id.to_owned();
            let name = project.name().to_owned();
            choices.push(Choice::new("pencil", tr("Rename project"), "Change the display name", move |s, w, cx| {
                let pid = pid.clone();
                s.form(tr("Rename project"), "Leave blank to use the original name.", tr("Save"), vec![Field::new(tr("Name"), tr("Project name")).value(&name)], w, cx, move |s, v, _, _| {
                    let name = v[0].trim();
                    s.rpc("project.rename", json!({"projectId":pid,"customName":(!name.is_empty()).then_some(name)}), |_, _, _, _| {});
                    Ok(())
                });
            }));
        }
        if self.supports("project.icon.set") {
            let pid = id.to_owned();
            choices.push(Choice::new(
                "image",
                tr("Upload project icon…"),
                "Square image up to 1024 px and 512 KiB",
                move |s, w, cx| s.pick_project_icon(pid.clone(), w, cx),
            ));
            if project.project_custom_icon_revision.is_some() {
                let pid = id.to_owned();
                choices.push(Choice::new(
                    "rotate-ccw",
                    tr("Use automatic icon"),
                    "Remove the custom project icon",
                    move |s, w, cx| {
                        let id = pid.clone();
                        s.confirm(
                            "Use automatic icon?",
                            "Ait will remove the uploaded icon for this project on the host.",
                            "Reset icon",
                            w,
                            cx,
                            move |s, _, _| {
                                s.set_project_icon(id.clone(), json!({"type":"automatic"}))
                            },
                        );
                    },
                ));
            }
        }
        if self.supports("project.remove") {
            let pid = id.to_owned();
            choices.push(
                Choice::new("folder-minus", tr("Remove project"), "Archive its workspaces and stop their terminals", move |s, w, cx| {
                    let id = pid.clone();
                    s.confirm(tr("Remove project?"), "This removes the project from Ait, archives its workspaces and stops their terminals. Owned worktrees may be deleted.", tr("Remove"), w, cx, move |s, _, cx| {
                        let workspaces = s.dir.workspaces.rows.values().filter(|ws| ws.project_id == id).map(|ws| ws.id.clone()).collect::<BTreeSet<_>>();
                        if s.can_archive(&workspaces, cx) {
                            s.rpc("project.remove", json!({"projectId":id}), |s, _, _, _| s.success("Project removed"));
                        }
                    });
                })
                .danger(),
            );
        }
        self.picker(project.name(), choices, window, cx);
    }

    fn create_workspace(
        &mut self,
        project: &Project,
        mode: &'static str,
        branch: &str,
        window: &mut Window,
        cx: &mut Cx,
    ) {
        let mut fields = vec![Field::new(tr("Workspace title"), tr("Optional"))];
        let local = matches!(mode, "directory" | "readonly");
        if local {
            fields.push(
                Field::new(tr("Directory"), tr("Existing folder"))
                    .value(&project.project_root_path),
            );
        } else if mode == "checkout" {
            fields.push(Field::new(tr("Branch"), "Existing branch name").value(branch));
        } else if mode == "change" {
            fields.push(Field::new("Pull or merge request number", "123"));
        } else {
            fields.extend([
                Field::new(tr("New branch"), "Generated if empty"),
                Field::new(tr("Base branch"), "Default branch if empty"),
            ]);
        }
        let pid = project.id.clone();
        let root = project.project_root_path.clone();
        let name = project.name().to_owned();
        self.form(
            tr("New workspace"),
            project.name(),
            tr("Continue"),
            fields,
            window,
            cx,
            move |s, v, w, cx| {
                let mut source = json!({"projectId":pid});
                if local {
                    if v[1].trim().is_empty() {
                        return Err("Enter a directory.".into());
                    }
                    source["kind"] = json!("directory");
                    source["path"] = json!(v[1].trim());
                    if mode == "readonly" {
                        source["sandbox"] = json!("read_only");
                    }
                } else {
                    source["kind"] = json!("worktree");
                    if mode == "checkout" {
                        if v[1].trim().is_empty() {
                            return Err("Enter a branch name.".into());
                        }
                        source["action"] = json!("checkout");
                        source["refName"] = json!(v[1].trim());
                    } else if mode == "change" {
                        let number = v[1]
                            .trim()
                            .trim_start_matches(['#', '!'])
                            .parse::<u64>()
                            .ok()
                            .filter(|n| (1..=9_007_199_254_740_991).contains(n))
                            .ok_or("Enter a positive request number.")?;
                        source["action"] = json!("checkout");
                        source["checkoutSource"] = json!({"kind":"change_request","number":number});
                    } else {
                        source["action"] = json!("branch-off");
                        if !v[1].trim().is_empty() {
                            source["branchName"] = json!(v[1].trim());
                        }
                        if !v[2].trim().is_empty() {
                            source["baseBranch"] = json!(v[2].trim());
                        }
                        if mode == "sandbox" {
                            source["sandbox"] = json!("worktree_writes");
                        }
                    }
                }
                s.launch_options(WorkspacePlan::new(source, &v[0], &root, &name), w, cx);
                Ok(())
            },
        );
    }

    pub(super) fn workspace_menu(&mut self, id: &str, window: &mut Window, cx: &mut Cx) {
        let Some(ws) = self.dir.workspaces.rows.get(id).cloned() else {
            return;
        };
        let pinned = ws.pinned_at.is_some();
        let wid = ws.id.clone();
        let to_open = wid.clone();
        let rename = ws.clone();
        let mark = wid.clone();
        let archive = wid.clone();
        let path = ws.cwd.clone();
        let pid = ws.project_id.clone();
        let settings = wid.clone();
        let mut choices = vec![
            Choice::new(
                "panels-top-left",
                tr("Open in new window"),
                "",
                move |s, _, cx| s.new_window(Some(to_open.clone()), cx),
            ),
            Choice::new(
                "settings",
                tr("Workspace settings"),
                "Access, sharing and bot",
                move |s, w, cx| {
                    s.select_workspace_tab(settings.clone(), Some(Tab::WorkspaceSettings), w, cx);
                },
            ),
        ];
        if self.supports("workspace.title.set") {
            choices.push(Choice::new(
                "pencil",
                tr("Rename workspace"),
                "",
                move |s, w, cx| {
                    let id = rename.id.clone();
                    s.form(
                        tr("Rename workspace"),
                        "Clear the title to restore the automatic name.",
                        tr("Save"),
                        vec![Field::new(tr("Title"), tr("Workspace name")).value(rename.title())],
                        w,
                        cx,
                        move |s, v, _, _| {
                            s.rpc(
                                "workspace.title.set",
                                json!({"workspaceId":id,"title":v[0].trim()}),
                                |_, _, _, _| {},
                            );
                            Ok(())
                        },
                    );
                },
            ));
        }
        if self.supports("workspace.pin.set") {
            choices.push(Choice::new(
                "pin",
                if pinned {
                    tr("Unpin workspace")
                } else {
                    tr("Pin workspace")
                },
                self.key_hint(Binding::PinWorkspace),
                move |s, _, _| s.toggle_pin(&wid),
            ));
        }
        if self.supports("workspace.label.assignment.set") {
            let id = ws.id.clone();
            choices.push(Choice::new(
                "tags",
                tr("Workspace labels"),
                ws.labels.join(", "),
                move |s, w, cx| s.workspace_labels(&id, w, cx),
            ));
        }
        choices.extend([
            Choice::new("mail", tr("Mark unread"), "", move |s, _, _| {
                s.rpc(
                    "workspace.mark_unread",
                    json!({"workspaceId":mark}),
                    |_, _, _, _| {},
                )
            }),
            Choice::new("copy", tr("Copy path"), &ws.cwd, move |s, _, cx| {
                s.copy(path.clone(), cx)
            }),
        ]);
        if self.scope() != Scope::Workspace {
            choices.push(Choice::new(
                "folder-plus",
                tr("Project options"),
                ws.project_display_name.clone(),
                move |s, w, cx| s.workspace_options(&pid, w, cx),
            ));
        }
        choices.extend(self.editor_choice(&ws.cwd, None));
        if self.local() {
            let path = ws.cwd.clone();
            choices.push(Choice::new(
                "folder-open",
                tr("Reveal in file manager"),
                "",
                move |_, _, cx| cx.reveal_path(std::path::Path::new(&path)),
            ));
        }
        if self.supports("workspace.archive") {
            choices.push(
                Choice::new(
                    "archive",
                    tr("Archive workspace"),
                    self.key_hint(Binding::ArchiveWorkspace),
                    move |s, w, cx| s.ask_archive(&archive, w, cx),
                )
                .danger(),
            );
        }
        self.picker(ws.title(), choices, window, cx);
    }

    pub(super) fn toggle_pin(&mut self, id: &str) {
        let Some(ws) = self.dir.workspaces.rows.get(id) else {
            return;
        };
        if self.supports("workspace.pin.set") {
            self.rpc(
                "workspace.pin.set",
                json!({"workspaceId":id,"pinned":ws.pinned_at.is_none()}),
                |_, _, _, _| {},
            );
        }
    }

    pub(super) fn ask_archive(&mut self, id: &str, w: &mut Window, cx: &mut Cx) {
        let Some(ws) = self.dir.workspaces.rows.get(id) else {
            return;
        };
        if !self.supports("workspace.archive") {
            return;
        }
        let id = id.to_owned();
        let warning = "Agents and terminals will stop. Ait may remove the owned worktree and uncommitted changes.";
        self.confirm(
            format!("Archive “{}”?", label(ws.title(), 42)),
            warning,
            tr("Archive"),
            w,
            cx,
            move |s, _, cx| {
                if s.dir.workspaces.rows.contains_key(&id)
                    && s.can_archive(&BTreeSet::from([id.clone()]), cx)
                {
                    s.rpc(
                        "workspace.archive",
                        json!({"workspaceId":id}),
                        |s, _, _, _| s.success(tr("Workspace archived")),
                    );
                }
            },
        );
    }

    fn has_work_in(&self, ids: &BTreeSet<String>) -> bool {
        let draft_has_work =
            |key: String| self.drafts.get(&key).is_some_and(Draft::has_transient_work);
        ids.iter().any(|id| {
            self.views.get(id).is_some_and(|view| {
                !view.reviews.is_empty()
                    || view.unsaved_bot_memory.is_some()
                    || view.editors.values().any(|doc| doc.dirty)
            }) || draft_has_work(format!("new:{id}"))
                || self.drafts.iter().any(|(k, d)| {
                    (k.starts_with(&format!("bot:{id}:")) && d.sending)
                        || (k.starts_with(&format!("new:{id}:")) && d.has_transient_work())
                })
        }) || self.dir.agents.rows.values().any(|agent| {
            agent
                .workspace_id
                .as_ref()
                .is_some_and(|id| ids.contains(id))
                && draft_has_work(format!("agent:{}", agent.id))
        })
    }

    pub(super) fn can_archive(&mut self, ids: &BTreeSet<String>, cx: &Cx) -> bool {
        if self.on_any_window(cx, |s| s.has_work_in(ids)) {
            self.fail("Save edits, resolve unsaved bot memory and finish or clear pending messages, review comments, attachments and agent instructions in all affected windows first.");
            return false;
        }
        true
    }
}
