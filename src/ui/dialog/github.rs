//! GitHub discovery and checkout both run on the workspace host. The desktop
//! receives repository metadata and progress, never a GitHub credential.
use super::*;

pub(super) fn repositories(data: &Value) -> Vec<Choice> {
    array(data, "repositories")
        .iter()
        .filter_map(|repo| {
            let name = repo["nameWithOwner"].as_str()?.trim().to_owned();
            if name.is_empty() || name.chars().any(char::is_control) {
                return None;
            }
            let protocol = if text(repo, "cloneUrl").starts_with("git@github.com:") {
                "ssh"
            } else {
                "https"
            };
            let description = label(&text(repo, "description"), 110);
            let mut detail = format!("{} · {}", text(repo, "visibility"), protocol.to_uppercase());
            if !description.is_empty() {
                detail.push_str(" · ");
                detail.push_str(&description);
            }
            Some(Choice::new(
                "git-branch",
                name.clone(),
                detail,
                move |s, w, cx| {
                    s.clone_form(&name, protocol, w, cx);
                },
            ))
        })
        .collect()
}

pub(super) struct CloneStatus {
    request_id: u64,
    status: &'static str,
    percent: u64,
}
impl CloneStatus {
    fn new(request_id: u64) -> Self {
        Self {
            request_id,
            status: tr("Starting"),
            percent: 0,
        }
    }

    fn update(&mut self, event: &Value) {
        if event["requestId"]
            .as_str()
            .and_then(|id| id.parse::<u64>().ok())
            != Some(self.request_id)
        {
            return;
        }
        let status = match event["phase"].as_str() {
            Some("starting") => tr("Starting"),
            Some("counting") => tr("Counting objects"),
            Some("compressing") => tr("Compressing objects"),
            Some("receiving") => tr("Receiving objects"),
            Some("resolving") => tr("Resolving deltas"),
            Some("checkout") => tr("Checking out files"),
            Some("registering") => tr("Adding project"),
            _ => return,
        };
        let Some(percent) = event["percent"].as_u64().filter(|&v| v <= 100) else {
            return;
        };
        if percent >= self.percent {
            self.status = status;
            self.percent = percent;
        }
    }

    pub(super) fn view(&self, p: Palette) -> gpui::Div {
        col()
            .px(px(18.))
            .pb(px(21.))
            .gap(px(12.))
            .child(
                row()
                    .child(line(self.status))
                    .child(spacer())
                    .child(muted(p, format!("{}%", self.percent))),
            )
            .child(
                div().rounded_full().bg(p.edge).w_full().h(px(5.)).child(
                    div()
                        .rounded_full()
                        .bg(p.accent)
                        .h_full()
                        .w(gpui::relative(self.percent as f32 / 100.)),
                ),
            )
            .child(muted(
                p,
                "Close this dialog to keep cloning in the background.",
            ))
    }
}

impl Desktop {
    pub(in crate::ui) fn clone_form(
        &mut self,
        repo: &str,
        protocol: &str,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        self.form(
            tr("Clone from GitHub"),
            "The host will create a folder for the repository inside the parent directory. It uses the host’s GitHub credentials.",
            "Clone",
            vec![
                Field::new("Repository", "owner/repository or GitHub URL").value(repo),
                Field::new("Parent directory on host", "~/code"),
                Field::new("Protocol for owner/repository", "https or ssh").value(protocol),
            ], w,cx,
            |s, values, w, cx| {
                let repo = values[0].trim();
                let target = values[1].trim();
                let protocol = values[2].trim().to_ascii_lowercase();
                if !matches!(protocol.as_str(), "https" | "ssh") || repo.len() < 3 || target.is_empty() {
                    return Err("Enter a repository, parent directory and protocol.".into());
                }
                let request_id = s.request_tracked(
                    "project.github.clone", json!({
                        "repo":repo, "targetDirectory":target, "cloneProtocol":protocol, "progress":true,
                    }),
                    Self::clone_complete,
                ).ok_or_else(|| "Could not start the clone. Check the host connection.".to_owned())?;
                s.focus.focus(w, cx);
                s.modal = Some(Modal {
                    title: format!("Cloning {}", label(repo, 55)),
                    contents: Contents::Clone(CloneStatus::new(request_id)),
                    error: None,
                });
                Ok(())
            }
        );
        if !repo.is_empty()
            && let Some(Contents::Form { fields, .. }) =
                self.modal.as_ref().map(|modal| &modal.contents)
        {
            fields[1].1.focus(w, cx);
        }
    }

    pub(in crate::ui) fn clone_progress(&mut self, data: &Value) {
        if let Some(Contents::Clone(status)) = self.modal.as_mut().map(|m| &mut m.contents) {
            status.update(data);
        }
    }

    fn clone_complete(&mut self, request_id: u64, result: Reply, w: &mut Window, cx: &mut Cx) {
        let foreground = matches!(self.modal.as_ref().map(|m| &m.contents),
            Some(Contents::Clone(status)) if status.request_id == request_id);
        if foreground {
            self.dismiss(w, cx);
        }
        let data = match checked(result) {
            Ok(data) => data,
            Err(error) => return self.fail(error),
        };
        self.dir.projects.put(&data["project"]);
        if foreground && let Some(path) = data["checkoutPath"].as_str() {
            self.rpc(
                "workspace.open",
                json!({"cwd":path}),
                Self::workspace_received,
            );
        } else {
            self.success(format!("Cloned {}", text(&data, "repo")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_uses_host_protocol_and_visibility() {
        let rows = repositories(&json!({"repositories":[
            {"nameWithOwner":"team/abc", "visibility":"private","cloneUrl":"git@github.com:team/abc.git",
             "description":"Testing\nGitHub"},
            {"nameWithOwner":"team/public","visibility":"public","cloneUrl":"https://github.com/team/public.git"}
        ]}));
        assert_eq!(rows[0].title, "team/abc");
        assert_eq!(rows[0].detail, "private · SSH · Testing GitHub");
        assert_eq!(rows[1].detail, "public · HTTPS");
    }

    #[test]
    fn progress_is_monotone_and_scoped_to_the_foreground_request() {
        let mut progress = CloneStatus::new(4);
        progress.update(&json!({"requestId":"5", "phase":"counting","percent":20}));
        assert_eq!(progress.percent, 0);
        progress.update(&json!({"requestId":"4", "phase":"receiving","percent":60}));
        progress.update(&json!({"requestId":"4", "phase":"counting","percent":10}));
        assert_eq!(progress.status, "Receiving objects");
        assert_eq!(progress.percent, 60);
    }
}
