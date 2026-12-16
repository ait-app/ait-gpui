use super::*;
use draft::{Binding as Repository, GithubDraft, PrivateKey, mention};

impl Desktop {
    pub(super) fn github_start(
        &mut self,
        current: Option<(Uuid, &Value, bool)>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let method = if self.supports(CONFIGURE) {
            CONFIGURE
        } else if current.is_some() {
            UPDATE
        } else {
            GITHUB
        };
        let Some(scope) = Setup::start(self, method) else {
            return;
        };
        match GithubDraft::new(scope, current) {
            Ok(d) => self.github_options(d, w, cx),
            Err(e) => self.fail(e),
        }
    }

    fn github_options(&mut self, d: GithubDraft, w: &mut Window, cx: &mut Cx) {
        if !d.scope.valid(self) {
            return;
        }
        let d = Rc::new(d);
        let mut rows = vec![];
        let draft = d.clone();
        rows.push(Choice::new(
            "github",
            tr("App settings"),
            if d.app.is_empty() {
                "Set the application ID and mention"
            } else {
                &d.app
            },
            move |s, w, cx| s.github_app(&draft, w, cx),
        ));
        for (index, binding) in d.bindings.iter().enumerate() {
            let draft = d.clone();
            let project = self
                .dir
                .projects
                .rows
                .get(&binding.project_id)
                .map(|p| p.name())
                .unwrap_or("Missing project");
            rows.push(Choice::new(
                "git-branch",
                &binding.full_name,
                format!("{project} · {}", binding.allowed_senders.join(", ")),
                move |s, w, cx| s.github_repo_menu(draft.clone(), index, w, cx),
            ))
        }
        let draft = d.clone();
        if d.bindings.len() < 100 {
            rows.push(Choice::new(
                "plus",
                tr("Add repository"),
                "Choose a project and allowed senders",
                move |s, w, cx| s.github_projects(draft.clone(), None, w, cx),
            ));
        }
        let draft = d.clone();
        rows.push(Choice::new(
            "languages",
            tr("Status language"),
            if d.chinese { "简体中文" } else { "English" },
            move |s, w, cx| {
                let mut next = (*draft).clone();
                next.chinese = !next.chinese;
                s.github_options(next, w, cx)
            },
        ));
        rows.push(Choice::new(
            "check",
            tr("Review settings"),
            if d.editing() {
                "Update this channel"
            } else {
                "Create and enable this channel"
            },
            move |s, w, cx| {
                if let Err(err) = d.check(|project| s.dir.projects.rows.contains_key(project)) {
                    s.github_options((*d).clone(), w, cx);
                    s.fail(err);
                } else if d.modern() {
                    s.github_key(d.clone(), w, cx)
                } else {
                    s.github_confirm(d.clone(), None, w, cx)
                }
            },
        ));
        self.picker("GitHub App", rows, w, cx)
    }

    fn github_app(&mut self, d: &GithubDraft, w: &mut Window, cx: &mut Cx) {
        let mut fields = if d.modern() {
            vec![Field::new("Client ID", "Iv…").value(&d.app)]
        } else {
            vec![
                Field::new("App ID", "123456").value(&d.app),
                Field::new("Installation ID", "123456").value(&d.install),
                Field::new(
                    "Key reference",
                    "env:AIT_SERVER_CREDENTIAL_GITHUB_APP_PRIVATE_KEY",
                )
                .value(&d.reference),
            ]
        };
        let auto = d.modern() && !d.editing();
        fields.push(
            Field::new(
                "Mention",
                if auto {
                    "Leave blank to discover the app name"
                } else {
                    "@my-app"
                },
            )
            .value(&d.mention),
        );
        let d = d.clone();
        let hint = if d.modern() {
            "Find the client ID in your GitHub App settings. You can select a private key after adding the repositories."
        } else {
            "Use the IDs from GitHub and a key reference on the host. Keep the key itself on the host."
        };
        self.form(
            tr("App settings"),
            hint,
            tr("Continue"),
            fields,
            w,
            cx,
            move |s, v, w, cx| {
                let mut draft = d.clone();
                draft.app = v[0].trim().to_string();
                if !draft.modern() {
                    draft.install = v[1].trim().to_string();
                    draft.reference = v[2].trim().to_string()
                }
                draft.mention = mention(v.last().unwrap());
                draft.check_app()?;
                s.github_options(draft, w, cx);
                Ok(())
            },
        )
    }

    fn github_repo_menu(&mut self, d: Rc<GithubDraft>, i: usize, w: &mut Window, cx: &mut Cx) {
        let binding = &d.bindings[i];
        let title = binding.full_name.clone();
        let id = binding.project_id.clone();
        let edit = d.clone();
        let project = d.clone();
        let rows = vec![
            Choice::new(
                "pencil",
                tr("Edit"),
                binding.allowed_senders.join(", "),
                move |s, w, cx| s.github_binding(&edit, Some(i), &id, w, cx),
            ),
            Choice::new("folder", tr("Change project"), "", move |s, w, cx| {
                s.github_projects(project.clone(), Some(i), w, cx)
            }),
            Choice::new(
                "trash",
                tr("Remove"),
                "Remove from this draft",
                move |s, w, cx| {
                    let mut next = (*d).clone();
                    next.bindings.remove(i);
                    s.github_options(next, w, cx)
                },
            )
            .danger(),
        ];
        self.picker(title, rows, w, cx)
    }

    fn github_projects(
        &mut self,
        d: Rc<GithubDraft>,
        i: Option<usize>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let mut projects = self.dir.projects.rows.values().collect::<Vec<_>>();
        projects.sort_by_key(|p| p.name().to_lowercase());
        let current = self.workspace().map(|ws| ws.project_id.as_str());
        let rows = projects
            .into_iter()
            .map(|project| {
                let id = project.id.clone();
                let draft = d.clone();
                Choice::new(
                    "folder",
                    project.name(),
                    &project.project_root_path,
                    move |s, w, cx| s.github_binding(&draft, i, &id, w, cx),
                )
                .selected(Some(project.id.as_str()) == current)
            })
            .collect();
        self.picker(tr("Choose project"), rows, w, cx)
    }

    fn github_binding(
        &mut self,
        d: &GithubDraft,
        i: Option<usize>,
        project: &str,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let Some(p) = self.dir.projects.rows.get(project) else {
            self.fail("Choose an existing Ait project.");
            return;
        };
        let mut name = Field::new(tr("Repository"), "owner/repository");
        let mut allow = Field::new(tr("Allowed senders"), "alice, bob");
        if let Some(i) = i {
            name = name.value(&d.bindings[i].full_name);
            allow = allow.value(d.bindings[i].allowed_senders.join(", "));
        }
        let message = format!(
            "{} · {}\n\nOnly the GitHub usernames listed here may request reviews for this repository.",
            p.name(),
            p.project_root_path
        );
        let d = d.clone();
        let id = project.to_string();
        self.form(
            "GitHub",
            message,
            tr("Continue"),
            vec![name, allow],
            w,
            cx,
            move |s, v, w, cx| {
                let row = Repository::new(&id, &v[0], &v[1])?;
                let mut next = d.clone();
                next.add(row, i)?;
                s.github_options(next, w, cx);
                Ok(())
            },
        )
    }

    fn github_key(&mut self, d: Rc<GithubDraft>, w: &mut Window, cx: &mut Cx) {
        if !d.scope.valid(self) {
            return;
        }
        let mut rows = vec![];
        if d.editing() {
            let draft = d.clone();
            rows.push(Choice::new(
                "key-round",
                tr("Keep saved key"),
                "",
                move |s, w, cx| s.github_confirm(draft.clone(), None, w, cx),
            ))
        }
        let draft = d.clone();
        rows.push(Choice::new(
            "file",
            tr("Choose PEM file"),
            "Read one local file, up to 16 KiB",
            move |s, w, cx| s.pick_github_key(draft.clone(), w, cx),
        ));
        let draft = d.clone();
        rows.push(Choice::new(
            "clipboard",
            tr("Paste private key"),
            "Read a PEM key from the system clipboard",
            move |s, w, cx| {
                if !draft.scope.valid(s) {
                    return;
                }
                let value = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .unwrap_or_default();
                s.github_key_selected(draft.clone(), PrivateKey::parse(value), w, cx);
            },
        ));
        rows.push(Choice::new(
            "arrow-left",
            tr("Back"),
            "",
            move |s, w, cx| s.github_options((*d).clone(), w, cx),
        ));
        self.picker("GitHub App · PEM", rows, w, cx)
    }

    fn pick_github_key(&mut self, d: Rc<GithubDraft>, w: &mut Window, cx: &mut Cx) {
        if !d.scope.valid(self) {
            return;
        }
        let progress = self.progress(
            "GitHub App".into(),
            "Choose an app key to review before sending it to the host.",
            w,
            cx,
        );
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Choose PEM file").into()),
        });
        cx.spawn_in(w, async move |view, cx| {
            let result = match paths.await {
                Ok(Ok(Some(paths))) if paths.len() == 1 => Some(
                    cx.background_executor()
                        .spawn(async move { PrivateKey::read(&paths[0]) })
                        .await,
                ),
                Ok(Err(_)) => Some(Err("The file picker could not open.")),
                _ => None,
            };
            let _ = view.update_in(cx, move |s, w, cx| {
                if !s.in_progress(progress) {
                    return;
                }
                s.dismiss(w, cx);
                if !d.scope.valid(s) {
                    return;
                }
                match result {
                    Some(key) => s.github_key_selected(d, key, w, cx),
                    None => s.github_key(d, w, cx),
                }
            });
        })
        .detach();
    }

    fn github_key_selected(
        &mut self,
        d: Rc<GithubDraft>,
        result: Result<PrivateKey, &'static str>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        match result {
            Ok(key) => self.github_confirm(d, Some(key), w, cx),
            Err(reason) => {
                self.github_key(d, w, cx);
                self.fail(reason)
            }
        }
    }

    fn github_confirm(
        &mut self,
        d: Rc<GithubDraft>,
        key: Option<PrivateKey>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !d.scope.valid(self) {
            return;
        }
        let mut body = format!(
            "{} · {}\nGitHub App {}\n\n",
            self.connection.host(),
            self.workspace().map(|ws| ws.branch()).unwrap_or_default(),
            d.app
        );
        if key.is_some() {
            body.push_str("The selected host will receive and store the private key. Only continue if you trust this host.\n\n")
        }
        body.push_str(if d.editing() {
            "This updates access for the existing channel."
        } else {
            "This enables the channel and creates a webhook. Stay here until you copy the secret."
        });
        for row in &d.bindings {
            let Some(project) = self.dir.projects.rows.get(&row.project_id) else {
                self.fail("A project changed. Reopen channel settings.");
                return;
            };
            body.push_str(&format!(
                "\n\n{} → {} · {}\n{} · {}",
                row.full_name,
                project.name(),
                project.project_root_path,
                tr("Allowed senders"),
                row.allowed_senders.join(", ")
            ));
        }
        let key = RefCell::new(key);
        self.confirm(
            "GitHub App",
            body,
            if d.editing() {
                tr("Save")
            } else {
                tr("Create")
            },
            w,
            cx,
            move |s, w, cx| {
                if !d.scope.valid(s) || s.bot.changing {
                    s.fail("Reopen channel settings before applying this change.");
                    return;
                }
                if let Err(message) = d.check(|id| s.dir.projects.rows.contains_key(id)) {
                    s.fail(message);
                    return;
                }
                let key = key.take();
                if d.editing() {
                    s.github_check_changes(d.clone(), key, w, cx)
                } else {
                    s.github_send(&d, key, w, cx)
                }
            },
        );
    }

    // A second owner may have disabled the channel or changed the allowlist
    // since this draft was opened. The host does not accept a revision here.
    fn github_check_changes(
        &mut self,
        d: Rc<GithubDraft>,
        key: Option<PrivateKey>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let progress = self.progress(
            "GitHub App".into(),
            "Checking for newer channel settings…",
            w,
            cx,
        );
        if !self.request(
            "bot.channel.list",
            json!({"workspaceId":d.scope.workspace}),
            move |s, reply, w, cx| {
                if !s.in_progress(progress) {
                    return;
                }
                s.dismiss(w, cx);
                if !d.scope.valid(s) || !reply.is_ok_and(|data| d.matches_current(&data)) {
                    s.fail("The channel changed or could not be verified. Reload its settings.");
                    return;
                }
                s.github_send(&d, key, w, cx)
            },
        ) {
            self.dismiss(w, cx);
        }
    }

    fn github_send(
        &mut self,
        d: &GithubDraft,
        key: Option<PrivateKey>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let expected = if d.editing() {
            ResultKind::Edited(d.id)
        } else {
            ResultKind::Github(d.id)
        };
        match d.params(key) {
            Ok(params) => self.issue_channel(d.scope.clone(), params, expected, w, cx),
            Err(message) => self.fail(message),
        }
    }
}
