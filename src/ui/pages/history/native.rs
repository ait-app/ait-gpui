//! Native discovery is read-only. Keep the selected provider, directory and
//! handle together across preview pages and import only from the final action.
use super::*;

#[derive(Clone)]
struct Source {
    provider: String,
    cwd: String,
    workspace: Option<String>,
}

struct Session {
    source: Source,
    handle: String,
    title: String,
    summary: String,
}

fn usable(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
}

impl Session {
    fn from_entry(entry: &Value, workspace: Option<String>) -> Option<Self> {
        let provider = text(entry, "providerId");
        let handle = text(entry, "providerHandleId");
        let cwd = text(entry, "cwd");
        if !usable(&provider) || !usable(&handle) || cwd.is_empty() || cwd.contains('\0') {
            return None;
        }
        let title = ["title", "firstPromptPreview", "lastPromptPreview"]
            .iter()
            .filter_map(|key| entry[key].as_str())
            .find(|value| !value.trim().is_empty())
            .unwrap_or(tr("Untitled session"));
        let first = text(entry, "firstPromptPreview");
        let last = text(entry, "lastPromptPreview");
        let summary = if last.is_empty() || last == first {
            first
        } else {
            format!("{first}\n\n{last}")
        };
        Some(Self {
            source: Source {
                provider,
                cwd,
                workspace,
            },
            handle,
            title: label(title, 145),
            summary,
        })
    }

    fn info(&self) -> String {
        format!(
            "{}  ·  {}",
            provider_label(&self.source.provider),
            self.source.cwd
        )
    }

    fn request(&self) -> Value {
        json!({"providerId":self.source.provider,"providerHandleId":self.handle,"cwd":self.source.cwd})
    }

    fn import_params(&self) -> Value {
        let mut params = self.request();
        if let Some(wid) = &self.source.workspace {
            params["workspaceId"] = json!(wid);
        }
        params
    }

    fn matches_preview(&self, result: &Value) -> bool {
        result["providerId"] == self.source.provider
            && result["providerHandleId"] == self.handle
            && result["cwd"] == self.source.cwd
    }
}

impl Source {
    fn manual(self, s: &mut Desktop, w: &mut Window, cx: &mut Cx) {
        let info = format!("{}  ·  {}", provider_label(&self.provider), self.cwd);
        s.form(
            tr("Import session"),
            info,
            tr("Continue"),
            vec![Field::new(tr("Session ID"), "Provider session ID")],
            w,
            cx,
            move |s, v, w, cx| {
                let handle = v[0].trim();
                if !usable(handle) {
                    return Err("Enter a valid session ID.".into());
                }
                let session = Session {
                    source: self.clone(),
                    handle: handle.into(),
                    title: label(handle, 120),
                    summary: String::new(),
                };
                s.inspect_native(Rc::new(session), None, w, cx);
                Ok(())
            },
        );
    }

    fn choices(&self, data: &Value, query: &str) -> Vec<Choice> {
        let mut choices = Vec::new();
        for entry in array(data, "entries") {
            let Some(session) = Session::from_entry(entry, self.workspace.clone()) else {
                continue;
            };
            if session.source.provider != self.provider {
                continue;
            }
            let detail = format!(
                "{}  ·  {}",
                friendly_date(&entry["lastActivityAt"]),
                label(&session.summary, 110)
            );
            let session = Rc::new(session);
            choices.push(Choice::new(
                "messages-square",
                session.title.clone(),
                detail,
                move |s, w, cx| s.inspect_native(session.clone(), None, w, cx),
            ));
        }
        let source = self.clone();
        let term = query.to_owned();
        choices.push(Choice::new(
            "search",
            tr("Search native sessions…"),
            provider_label(&self.provider),
            move |s, w, cx| {
                let source = source.clone();
                s.form(
                    tr("Native sessions"),
                    source.cwd.clone(),
                    tr("Search"),
                    vec![Field::new(tr("Search"), "Title, text or session ID").value(term.clone())],
                    w,
                    cx,
                    move |s, v, w, cx| {
                        s.list_native(
                            &source.provider,
                            &source.cwd,
                            source.workspace.clone(),
                            v[0].trim(),
                            w,
                            cx,
                        );
                        Ok(())
                    },
                )
            },
        ));
        let source = self.clone();
        choices.push(Choice::new(
            "keyboard",
            tr("Enter session ID…"),
            "",
            move |s, w, cx| source.clone().manual(s, w, cx),
        ));
        choices
    }
}

impl Desktop {
    pub(in crate::ui) fn list_native(
        &mut self,
        provider: &str,
        cwd: &str,
        workspace: Option<String>,
        query: &str,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let source = Source {
            provider: provider.into(),
            cwd: cwd.into(),
            workspace,
        };
        if !self.supports("provider.sessions.recent.list") {
            source.manual(self, w, cx);
            return;
        }
        let params = json!({"providers":[provider],"cwd":cwd,"query":query,"limit":120});
        let header = format!("{} · {}", tr("Native sessions"), provider_label(provider));
        let token = self.progress(header.clone(), tr("Loading…"), w, cx);
        let term = query.to_owned();
        let started = self.request(
            "provider.sessions.recent.list",
            params,
            move |s, result, w, cx| {
                if !s.in_progress(token) {
                    return;
                }
                s.dismiss(w, cx);
                let result = checked(result);
                let data = match &result {
                    Ok(data) => data,
                    Err(e) => {
                        s.fail(e);
                        &Value::Null
                    }
                };
                let choices = source.choices(data, &term);
                if let Some(error) = array(data, "providerErrors").first() {
                    s.fail(text(error, "message"));
                }
                let title = if choices.len() == 2 {
                    format!("{header} · {}", tr("No results"))
                } else {
                    header
                };
                s.picker(title, choices, w, cx);
            },
        );
        if !started {
            self.dismiss(w, cx);
        }
    }

    pub(super) fn browse_native(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        if let Some(session) = self
            .overview
            .sessions
            .get(index)
            .and_then(|entry| Session::from_entry(entry, None))
        {
            self.inspect_native(Rc::new(session), None, w, cx);
        } else {
            self.fail("This session is missing information. Refresh history.");
        }
    }

    fn inspect_native(
        &mut self,
        session: Rc<Session>,
        cursor: Option<String>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        // A host may expose the preview RPC for only one of its providers.
        let can_preview = self.supports("provider.sessions.preview.get")
            && self.catalog.entries.iter().any(|entry| {
                entry["provider"] == session.source.provider
                    && entry["supportsSessionPreview"] == true
            });
        if !can_preview {
            self.show_native(session, None, w, cx);
            return;
        }
        let mut params = session.request();
        params["limit"] = json!(40);
        if let Some(c) = cursor {
            params["cursor"] = json!(c);
        }
        let token = self.progress(tr("Session preview").into(), tr("Loading…"), w, cx);
        let started = self.request(
            "provider.sessions.preview.get",
            params,
            move |s, result, w, cx| {
                if !s.in_progress(token) {
                    return;
                }
                s.dismiss(w, cx);
                match checked(result) {
                    Ok(data) if session.matches_preview(&data) => {
                        s.show_native(session, Some(&data), w, cx)
                    }
                    Ok(_) => s.fail("The provider returned a different session. Refresh history."),
                    Err(e) => s.fail(e),
                }
            },
        );
        if !started {
            self.dismiss(w, cx);
        }
    }

    fn show_native(
        &mut self,
        session: Rc<Session>,
        data: Option<&Value>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let mut actions = Vec::new();
        if let Some(cursor) = data
            .and_then(|d| d["olderCursor"].as_str())
            .map(str::to_owned)
        {
            let target = session.clone();
            actions.push(Choice::new(
                "rotate-ccw-clock",
                tr("Older messages"),
                "",
                move |s, w, cx| s.inspect_native(target.clone(), Some(cursor.clone()), w, cx),
            ));
        }
        let mut body = data.map(preview).unwrap_or_default();
        if body.trim().is_empty() {
            body = session.summary.clone();
        }
        let active = data.is_some_and(|d| d["active"] != false);
        if active {
            body.push_str("\n\nThis session is still active in the provider.");
        } else if self.supports("agent.import") {
            let target = session.clone();
            actions.push(Choice::new(
                "import",
                tr("Import session"),
                "",
                move |s, w, cx| s.load_native(&target, w, cx),
            ));
        }
        let handle = session.handle.clone();
        actions.push(Choice::new(
            "copy",
            tr("Copy session ID"),
            "",
            move |s, _, cx| s.copy(handle.clone(), cx),
        ));
        self.reader(
            session.title.clone(),
            format!("{}\n\n{body}", session.info()),
            actions,
            w,
            cx,
        );
    }

    fn load_native(&mut self, session: &Session, w: &mut Window, cx: &mut Cx) {
        if session.source.workspace.as_ref().is_some_and(|workspace| {
            workspace != &self.workspace || !self.dir.workspaces.rows.contains_key(workspace)
        }) {
            self.fail("Return to the original workspace to import this session.");
            return;
        }
        let token = self.progress(
            tr("Import session").into(),
            "Importing native history…",
            w,
            cx,
        );
        let started = self.request(
            "agent.import",
            session.import_params(),
            move |s, reply, w, cx| {
                let active = s.in_progress(token);
                if active {
                    s.dismiss(w, cx);
                }
                match checked(reply) {
                    Ok(data) if active => s.receive_agent(data, w, cx),
                    Ok(_) => s.success("Session imported"),
                    Err(message) => s.fail(message),
                }
            },
        );
        if !started {
            self.dismiss(w, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> Value {
        json!({
            "providerId":"codex","providerHandleId":"id-1","cwd":"/work",
            "firstPromptPreview":"Read the guide","lastPromptPreview":"Check spelling"
        })
    }

    #[test]
    fn descriptions_are_available_without_native_reader_support() {
        let mut data = entry();
        let session = Session::from_entry(&data, None).unwrap();
        assert_eq!(session.title, "Read the guide");
        assert_eq!(session.summary, "Read the guide\n\nCheck spelling");
        assert!(session.import_params().get("workspaceId").is_none());
        data["lastPromptPreview"] = data["firstPromptPreview"].clone();
        let session = Session::from_entry(&data, Some("w".into())).unwrap();
        assert_eq!(session.summary, "Read the guide");
        assert_eq!(session.import_params()["workspaceId"], "w");
        assert!(session.request().get("workspaceId").is_none());
        data["providerHandleId"] = json!("invalid\nname");
        assert!(Session::from_entry(&data, None).is_none());
    }

    #[test]
    fn preview_identity_must_match_the_requested_session() {
        let session = Session::from_entry(&entry(), None).unwrap();
        let mut page = session.request();
        page["entries"] = json!([
            {"item":{"type":"user_message","text":"Earlier request"}},
            {"item":{"type":"tool_call","text":"internal"}},
            {"item":{"type":"assistant_message","text":"Earlier reply"}}
        ]);
        assert!(session.matches_preview(&page));
        let body = preview(&page);
        assert!(body.contains("Earlier request") && body.contains("Earlier reply"));
        assert!(!body.contains("internal"));
        for field in ["cwd", "providerId", "providerHandleId"] {
            let mut switched = page.clone();
            switched[field] = json!("other");
            assert!(!session.matches_preview(&switched));
        }
    }

    #[test]
    fn scoped_picker_keeps_manual_import_on_empty_results() {
        let source = Source {
            provider: "codex".into(),
            cwd: "/work".into(),
            workspace: Some("w".into()),
        };
        let mut foreign = entry();
        foreign["providerId"] = json!("other");
        let choices = source.choices(&json!({"entries":[entry(),foreign]}), "term");
        assert_eq!(choices.len(), 3);
        let empty = source.choices(&Value::Null, "");
        assert_eq!(empty.len(), 2);
        assert_eq!(choices.len() - empty.len(), 1);
    }
}
