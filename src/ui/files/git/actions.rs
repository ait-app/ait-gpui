use super::*;

fn action_name(method: &str) -> &str {
    match method {
        "checkout.stash.save" => "Stash changes",
        "checkout.stash.pop" => "Apply stash",
        "checkout.commit" => tr("Commit"),
        "checkout.branch.switch" => tr("Switch branch"),
        "checkout.rename_branch" => "Rename branch",
        "checkout.discard_changes" => tr("Discard changes"),
        "checkout.merge" => "Merge into base",
        "checkout.merge_from_base" => "Merge from base",
        "checkout.rebase" => tr("Rebase"),
        "checkout.set_base" => "Change base",
        "checkout.push" => tr("Push"),
        "checkout.pull" => tr("Pull"),
        "checkout.pr.create" => "Create pull request",
        "checkout.pr.merge" => "Merge pull request",
        "checkout.forge.set_auto_merge" => "Auto-merge update",
        _ => tr("Refresh"),
    }
}

impl Desktop {
    pub(super) fn git_action(
        &mut self,
        method: &'static str,
        mut params: Value,
        cx: &Cx,
    ) -> Result<(), String> {
        let wid = self.workspace.clone();
        if self.view().is_none() {
            return Err("Open a workspace to run Git.".into());
        }
        self.checkout_available(cx)?;
        params["cwd"] = json!(self.cwd());
        self.view_mut().git_busy = self.request(method, params, move |s, reply, w, cx| {
            if let Some(view) = s.views.get_mut(&wid) {
                view.git_busy = false;
            }
            let ok = match checked(reply) {
                Ok(data) => data,
                Err(e) => {
                    s.fail(e);
                    return;
                }
            };
            if let Some(url) = ok["url"].as_str() {
                let link = url.to_owned();
                s.reader(
                    "Pull request created",
                    url,
                    vec![Choice::new("copy", tr("Copy URL"), "", move |s, _, cx| {
                        s.copy(link.clone(), cx)
                    })],
                    w,
                    cx,
                );
            } else {
                s.success(format!("{} completed", action_name(method)));
            }
            if s.workspace == wid {
                s.load_changes();
                if s.panel == Panel::Files {
                    s.refresh_files();
                }
            }
        });
        Ok(())
    }

    fn confirm_git(
        &mut self,
        method: &'static str,
        params: Value,
        desc: &str,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let name = action_name(method);
        let workspace = self.workspace.clone();
        let cwd = self.cwd().to_owned();
        let branch = self.workspace().map(|ws| ws.branch().to_owned());
        self.confirm(format!("{name}?"), desc, name, w, cx, move |s, _, cx| {
            if s.workspace != workspace
                || s.cwd() != cwd
                || s.workspace().map(Workspace::branch) != branch.as_deref()
            {
                s.fail("The current checkout changed. Review the action again.");
                return;
            }
            if let Err(e) = s.git_action(method, params.clone(), cx) {
                s.fail(e);
            }
        });
    }
    fn commit_mode(&mut self, all: bool, w: &mut Window, cx: &mut Cx) {
        let branch = self.workspace().map(|ws| ws.branch()).unwrap_or_default();
        let scope = if all {
            "Stage all files and commit all changes"
        } else {
            "Commit only staged files"
        };
        self.form(
            "Commit changes",
            format!("{scope} on {branch}."),
            tr("Commit"),
            vec![Field::new("Commit message", "Describe the changes").multiline()],
            w,
            cx,
            move |s, v, _, cx| {
                if v[0].trim().is_empty() {
                    return Err("Write a commit message.".into());
                }
                s.git_action(
                    "checkout.commit",
                    json!({"message":v[0].trim(),"addAll":all}),
                    cx,
                )
            },
        );
    }
    pub(super) fn commit_form(&mut self, w: &mut Window, cx: &mut Cx) {
        self.commit_mode(true, w, cx);
    }
    pub(super) fn change_menu(&mut self, path: &str, w: &mut Window, cx: &mut Cx) {
        let edit = path.to_owned();
        let copy = edit.clone();
        let discard = edit.clone();
        let mut choices = vec![];
        let change = self
            .view()
            .and_then(|v| v.diff.iter().find(|d| d.path == path));
        if !change.is_some_and(|d| d.deleted) {
            choices.push(self.reference_choice(path));
            choices.push(Choice::new(
                "file-code",
                tr("Open file"),
                "",
                move |s, w, cx| s.open_tab(Tab::File(edit.clone()), w, cx),
            ));
        }
        choices.push(Choice::new(
            "copy",
            tr("Copy path"),
            path,
            move |s, _, cx| s.copy(copy.clone(), cx),
        ));
        if let Some(change) = change
            && !change.lines.is_empty()
        {
            let attachment = Attachment {
                name: format!("Diff · {}", filename(path)),
                image: false,
                file: None,
                payload: json!({"type":"text","mimeType":"text/plain","title":format!("Changes in {path}"),"text":change.patch()}),
            };
            choices.push(Choice::new(
                "message-square-plus",
                "Attach to a new draft",
                "",
                move |s, w, cx| {
                    s.new_agent(w, cx);
                    let draft = s.drafts.entry(s.draft_key.clone()).or_default();
                    draft.attachments.push(attachment.clone());
                    draft.changed();
                },
            ));
        }
        if self.supports("checkout.discard_changes")
            && self
                .view()
                .is_some_and(|v| v.diff_options.mode == Comparison::Uncommitted)
        {
            choices.push(
                Choice::new("undo-2", "Discard file changes", "", move |s, w, cx| {
                    s.confirm_git(
                        "checkout.discard_changes",
                        json!({"paths":[discard]}),
                        &format!(
                            "Discard changes to “{discard}” on the host? This cannot be undone."
                        ),
                        w,
                        cx,
                    );
                })
                .danger(),
            );
        }
        self.picker(filename(path), choices, w, cx);
    }

    pub(in crate::ui) fn git_menu(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(ws) = self.workspace() else { return };
        let branch = ws.branch().to_owned();
        let mut choices = vec![
            Choice::new("git-branch", tr("Switch branch…"), &branch, |s, w, cx| {
                s.branches(false, w, cx)
            }),
            Choice::new(
                "pencil",
                "Rename branch…",
                branch.clone(),
                move |s, w, cx| {
                    s.form(
                        "Rename branch",
                        "Rename the current local branch.",
                        tr("Rename"),
                        vec![Field::new(tr("Branch"), tr("Branch name")).value(&branch)],
                        w,
                        cx,
                        |s, v, _, cx| {
                            if v[0].trim().is_empty() {
                                return Err("Enter a branch name.".into());
                            }
                            s.git_action(
                                "checkout.rename_branch",
                                json!({"branch":v[0].trim()}),
                                cx,
                            )
                        },
                    );
                },
            ),
            Choice::new("git-compare", "Set base branch…", "", |s, w, cx| {
                s.branches(true, w, cx)
            }),
            Choice::new("rotate-ccw-clock", "Browse commits", "", |s, _, _| {
                s.commits()
            }),
            Choice::new(
                "git-commit-horizontal",
                "Commit all changes…",
                "Stage all files",
                Self::commit_form,
            ),
            Choice::new(
                "git-commit-horizontal",
                "Commit staged changes…",
                "Use the index",
                |s, w, cx| s.commit_mode(false, w, cx),
            ),
            Choice::new("archive-restore", "Apply stash…", "", |s, _, _| {
                s.stashes()
            }),
        ];
        for (method, symbol, detail) in [
            (
                "checkout.stash.save",
                "archive",
                "Save outstanding changes to the stash.",
            ),
            (
                "checkout.pull",
                "arrow-down",
                "Pull changes from the configured upstream.",
            ),
            (
                "checkout.push",
                "arrow-up",
                "Publish the current branch to its upstream.",
            ),
            (
                "checkout.merge_from_base",
                "git-merge",
                "Merge the configured base into this checkout.",
            ),
            (
                "checkout.rebase",
                "git-pull-request",
                "Replay the current branch onto its base, rewriting local commits.",
            ),
            (
                "checkout.merge",
                "git-merge",
                "Merge this worktree into its base branch. This changes the target checkout.",
            ),
        ] {
            if self.supports(method) {
                choices.push(Choice::new(
                    symbol,
                    action_name(method),
                    detail,
                    move |s, w, cx| s.confirm_git(method, json!({}), detail, w, cx),
                ));
            }
        }
        if self.supports("checkout.pr.status") {
            choices.push(Choice::new(
                "git-pull-request",
                "Pull request status",
                "",
                Self::pull_request,
            ));
        }
        if self.supports("forge.search") {
            choices.push(Choice::new(
                "search",
                "Search issues and pull requests…",
                "",
                Self::forge_search,
            ));
        }
        if self.supports("checkout.pr.create") {
            choices.push(Choice::new(
                "git-pull-request-create",
                "Create pull request…",
                "",
                |s, w, cx| {
                    s.form(
                        "Create pull request",
                        "Publish a pull request for the current branch.",
                        tr("Create"),
                        vec![
                            Field::new(tr("Title"), "Describe the change"),
                            Field::new("Body", "Optional summary").multiline(),
                            Field::new(tr("Base"), "Use the configured base"),
                        ],
                        w,
                        cx,
                        |s, v, _, cx| {
                            if v[0].trim().is_empty() {
                                return Err("A title is required.".into());
                            }
                            let mut params = json!({"title":v[0].trim(),"body":v[1]});
                            if !v[2].trim().is_empty() {
                                params["baseRef"] = json!(v[2].trim());
                            }
                            s.git_action("checkout.pr.create", params, cx)
                        },
                    );
                },
            ));
        }
        self.picker(tr("Git actions"), choices, w, cx);
    }

    fn branches(&mut self, base: bool, w: &mut Window, cx: &mut Cx) {
        let workspace = self.workspace.clone();
        let cwd = self.cwd().to_owned();
        let title = if base {
            "Set base branch"
        } else {
            tr("Switch branch")
        };
        self.branch_search(title, cwd.clone(), w, cx, move |s, name, w, cx| {
            if s.workspace != workspace || s.cwd() != cwd {
                s.fail("The selected workspace changed. Choose the branch again.");
                return;
            }
            if base {
                if let Err(e) = s.git_action(
                    "checkout.set_base",
                    json!({"workspaceId":workspace,"baseRef":name}),
                    cx,
                ) {
                    s.fail(e);
                }
            } else {
                s.confirm_git(
                    "checkout.branch.switch",
                    json!({"branch":name}),
                    &format!("Switch this checkout to {name}?"),
                    w,
                    cx,
                );
            }
        });
    }

    fn stashes(&mut self) {
        let workspace = self.workspace.clone();
        self.rpc(
            "checkout.stash.list",
            json!({"cwd":self.cwd(),"paseoOnly":false}),
            move |s, d, w, cx| {
                if s.workspace != workspace {
                    return;
                }
                let choices = array(&d, "entries")
                    .iter()
                    .filter_map(|entry| {
                        let i = entry["index"].as_u64()?;
                        Some(Choice::new(
                            "archive-restore",
                            text(entry, "message"),
                            text(entry, "branch"),
                            move |s, w, cx| {
                                s.confirm_git(
                                    "checkout.stash.pop",
                                    json!({"stashIndex":i}),
                                    &format!("Apply stash {i} and remove it if successful?"),
                                    w,
                                    cx,
                                );
                            },
                        ))
                    })
                    .collect::<Vec<_>>();
                if choices.is_empty() {
                    s.success("No saved stashes.")
                } else {
                    s.picker("Apply stash", choices, w, cx);
                }
            },
        );
    }
    pub(super) fn commits(&mut self) {
        let workspace = self.workspace.clone();
        self.rpc(
            "checkout.commits.list",
            json!({"cwd":self.cwd()}),
            move |s, d, w, cx| {
                if s.workspace != workspace {
                    return;
                }
                let choices = array(&d, "commits")
                    .iter()
                    .map(|c| {
                        let commit = c.clone();
                        let detail = format!(
                            "{} · {} · {}",
                            text(c, "shortSha"),
                            text(c, "authorName"),
                            ago(&text(c, "authorDate"))
                        );
                        Choice::new(
                            "git-commit-horizontal",
                            text(c, "subject"),
                            detail,
                            move |s, w, cx| s.commit_files(&commit, w, cx),
                        )
                    })
                    .collect::<Vec<_>>();
                if choices.is_empty() {
                    s.success("No commits found.");
                } else {
                    s.picker(tr("Commits"), choices, w, cx);
                }
            },
        );
    }
    fn commit_files(&mut self, commit: &Value, w: &mut Window, cx: &mut Cx) {
        let sha = text(commit, "sha");
        let id = sha.clone();
        let mut choices = vec![Choice::new(
            "copy",
            "Copy commit SHA",
            sha.clone(),
            move |s, _, cx| s.copy(id.clone(), cx),
        )];
        for file in array(commit, "files") {
            let path = text(file, "path");
            let sha = sha.clone();
            let detail = format!("+{} −{}", file["additions"], file["deletions"]);
            choices.push(Choice::new(
                "file-diff",
                path.clone(),
                detail,
                move |s, _, _| {
                    let name = path.clone();
                    s.rpc(
                        "checkout.commits.file_diff",
                        json!({"cwd":s.cwd(),"sha":sha,"path":path}),
                        move |s, d, w, cx| {
                            let change = Change::from_wire(&d["file"]);
                            if change.lines.is_empty() {
                                s.success("No text changes for this file.");
                                return;
                            }
                            let patch = change.patch();
                            let body = format!("~~~~diff\n{patch}\n~~~~");
                            s.reader(
                                name,
                                body,
                                vec![Choice::new(
                                    "copy",
                                    tr("Copy patch"),
                                    "",
                                    move |s, _, cx| s.copy(patch.clone(), cx),
                                )],
                                w,
                                cx,
                            );
                        },
                    );
                },
            ));
        }
        self.picker(text(commit, "subject"), choices, w, cx);
    }
}
