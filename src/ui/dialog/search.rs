//! Host-ranked results. A query id invalidates the debounce timer and the
//! in-flight reply together, even if the user closes and reopens the picker.
use super::*;
use uuid::Uuid;

#[derive(Clone)]
pub(super) enum Lookup {
    File,
    Folder,
    Repository,
    Branch(Rc<branches::BranchSearch>),
}
impl Lookup {
    pub(super) fn placeholder(&self) -> &'static str {
        match self {
            Self::Branch(_) => tr("Search local and remote branches…"),
            Self::File => tr("Find a file by name or path…"),
            Self::Folder => tr("Search the host or enter a full folder path…"),
            Self::Repository => tr("Search GitHub using the host’s account…"),
        }
    }

    pub(super) fn request(&self, cwd: &str, query: &str) -> (&'static str, Value) {
        match self {
            Self::Branch(search) => (
                "checkout.branch.suggestions",
                json!({"cwd":search.cwd, "query":query,"limit":80}),
            ),
            Self::File => ("directory.suggestions", file_query(cwd, query, false, 80)),
            Self::Folder => (
                "directory.suggestions",
                json!({
                    "query": if query.is_empty() { "~/" } else { query },
                    "includeFiles":false, "includeDirectories":true, "matchMode":"fuzzy","limit":80,
                }),
            ),
            Self::Repository => (
                "workspace.github.search_repositories",
                json!({"query":query,"limit":30}),
            ),
        }
    }
}
pub(super) struct LiveSearch {
    id: Uuid,
    kind: Lookup,
    pub(super) loading: bool,
}

impl LiveSearch {
    pub(super) fn new(kind: Lookup) -> Self {
        Self {
            id: Uuid::nil(),
            kind,
            loading: false,
        }
    }
}

impl Desktop {
    pub(in crate::ui) fn find_file(&mut self, window: &mut Window, cx: &mut Cx) {
        if self.workspace().is_none() {
            self.command_palette(window, cx);
            return;
        }
        self.begin_picker(
            tr("Open file").into(),
            Vec::new(),
            Some((Lookup::File, "")),
            window,
            cx,
        );
    }
    pub(in crate::ui) fn browse_project(&mut self, path: &str, w: &mut Window, cx: &mut Cx) {
        if !self.scope().host_access() {
            return;
        }
        self.begin_picker(
            format!("Open folder on {}", self.connection.host()),
            Vec::new(),
            Some((Lookup::Folder, path)),
            w,
            cx,
        );
    }
    pub(in crate::ui) fn search_github(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.supports("workspace.github.search_repositories") {
            return;
        }
        self.begin_picker(
            tr("Search GitHub").into(),
            Vec::new(),
            Some((Lookup::Repository, "")),
            w,
            cx,
        );
    }

    fn query_active(&self, id: Uuid) -> bool {
        matches!(self.modal.as_ref().map(|m| &m.contents),
            Some(Contents::Picker { live: Some(search), .. }) if search.id == id)
    }

    pub(super) fn update_search(&mut self, window: &mut Window, cx: &mut Cx) {
        let Some(Modal {
            contents:
                Contents::Picker {
                    query,
                    choices,
                    live: Some(search),
                    ..
                },
            error,
            ..
        }) = &mut self.modal
        else {
            return;
        };
        let id = Uuid::new_v4();
        search.id = id;
        search.loading = true;
        let kind = search.kind.clone();
        choices.clear();
        *error = None;
        let query = query.read(cx).value().trim().to_owned();
        let delay = if matches!(kind, Lookup::Repository) {
            350
        } else {
            120
        };
        cx.spawn_in(window, async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            let _ = view.update(cx, |s, cx| {
                if !s.query_active(id) {
                    return;
                }
                let cwd = s.cwd().to_owned();
                let (method, params) = kind.request(&cwd, &query);
                if !s.request(method, params, move |s, result, _, cx| {
                    let result = if matches!(kind, Lookup::File) && s.cwd() != cwd {
                        Err("The active workspace changed. Search again.".to_owned())
                    } else {
                        checked(result)
                    };
                    s.search_complete(id, result, cx);
                }) {
                    s.search_complete(id, Err("Reconnect to search this host.".into()), cx);
                }
            });
        })
        .detach();
    }

    fn search_complete(&mut self, id: Uuid, result: Reply, cx: &mut Cx) {
        let cwd = self.cwd().to_owned();
        let Some(Modal {
            contents:
                Contents::Picker {
                    choices,
                    query,
                    live: Some(search),
                    ..
                },
            error,
            ..
        }) = &mut self.modal
        else {
            return;
        };
        if search.id != id {
            return;
        }
        search.loading = false;
        *choices = match result {
            Err(message) => {
                *error = Some(message);
                Vec::new()
            }
            Ok(data) => match &search.kind {
                Lookup::Branch(branch) => branch.choices(&data, query.read(cx).value().trim()),
                Lookup::File => suggested_paths(&data, &cwd)
                    .filter(|(_, folder)| !*folder)
                    .map(|(path, _)| {
                        let target = path.clone();
                        Choice::new("file", filename(&path).to_owned(), path, move |s, w, cx| {
                            s.open_tab(Tab::File(target.clone()), w, cx)
                        })
                    })
                    .collect(),
                Lookup::Folder => folder_choices(&data, query.read(cx).value().trim()),
                Lookup::Repository => github::repositories(&data),
            },
        };
        cx.notify();
    }

    #[cfg(all(unix, feature = "ui-smoke"))]
    pub(in crate::ui) fn file_result_ready(&self) -> bool {
        matches!(self.modal.as_ref().map(|m| &m.contents),
            Some(Contents::Picker { choices, live:Some(search), .. })
                if !search.loading && !choices.is_empty())
    }
}

// These are paths on the connected host. In particular, never expand "~" or
// resolve a symlink using the local computer's filesystem.
fn full_path(path: &str) -> bool {
    let drive = path.as_bytes();
    !path.chars().any(char::is_control)
        && (path.starts_with('/')
            || path.starts_with("~/")
            || (drive.len() >= 3
                && drive[0].is_ascii_alphabetic()
                && drive[1] == b':'
                && matches!(drive[2], b'/' | b'\\')))
}

fn folder_choices(data: &Value, query: &str) -> Vec<Choice> {
    let mut rows = Vec::new();
    let current = query.trim_end_matches(['/', '\\']);
    let browsing = current.len() < query.len() && full_path(query);
    let mut exact = false;
    for item in array(data, "entries") {
        if item["kind"] != "directory" {
            continue;
        }
        let path = text(item, "path");
        if !full_path(&path) {
            continue;
        }
        if current == path {
            exact = true;
            if browsing {
                continue;
            }
        }
        let next = format!("{path}/");
        rows.push(Choice::new(
            "folder",
            filename(&path).to_owned(),
            path,
            move |s, w, cx| s.browse_project(&next, w, cx),
        ));
    }
    if browsing || (!exact && full_path(query)) {
        let path = query.to_owned();
        let open = Choice::new(
            "folder-open",
            if browsing {
                "Open this folder"
            } else {
                tr("Open this path")
            },
            query,
            move |s, _, _| s.open_project(path.clone()),
        );
        if browsing {
            rows.insert(0, open);
            let parent = current
                .rsplit_once(['/', '\\'])
                .map(|(parent, _)| format!("{parent}/"))
                .filter(|p| full_path(p))
                .unwrap_or_default();
            if !current.is_empty() && current != "~" {
                rows.insert(
                    1,
                    Choice::new(
                        "arrow-up",
                        "Parent folder",
                        parent.clone(),
                        move |s, w, cx| s.browse_project(&parent, w, cx),
                    ),
                );
            }
        } else {
            rows.push(open);
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folders_are_absolute_on_the_host_and_opening_is_explicit() {
        let entries = json!({"entries":[
            {"path":"/home/you/src","kind":"directory"},
            {"path":"/home/you/src/a project","kind":"directory"},
            {"path":"./local","kind":"directory"},
            {"path":"/tmp/bad\npath","kind":"directory"},
            {"path":"/home/you/src/file","kind":"file"}
        ]});
        let (_, request) = Lookup::Folder.request("/unrelated", "");
        assert!(request.get("cwd").is_none());
        assert_eq!(request["query"], "~/");
        assert_eq!(folder_choices(&entries, "").len(), 2);
        let open = folder_choices(&entries, "/home/you/src/");
        assert_eq!(open[0].title, "Open this folder");
        assert_eq!(open[1].detail, "/home/you/");
        assert_eq!(open[2].title, "a project");
        assert_eq!(open.len(), 3);
        let explicit = folder_choices(&Value::Null, "/opt/outside");
        assert_eq!(explicit[0].detail, "/opt/outside");
        assert!(full_path(r"C:\work\repo"));
        assert!(!full_path("../folder"));
    }
}
