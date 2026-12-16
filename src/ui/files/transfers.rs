use super::*;
use crate::transport::Download;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::oneshot;
use uuid::Uuid;

pub(in crate::ui) struct Transfer {
    id: Uuid,
    name: String,
    size: Option<u64>,
    progress: Arc<AtomicU64>,
    cancel: Option<oneshot::Sender<()>>,
}

#[derive(Clone)]
pub(in crate::ui) enum Source {
    File(String),
    Export {
        agent: String,
        format: &'static str,
        scope: &'static str,
    },
}
impl Source {
    fn name(&self) -> String {
        match self {
            Self::File(path) => filename(path).to_owned(),
            Self::Export { format, scope, .. } => {
                let stamp = chrono::Local::now().format("%Y-%m-%d-%H%M%S");
                let extension = if *format == "html" { "html" } else { "md" };
                format!("ait-{scope}-{stamp}.{extension}")
            }
        }
    }
    fn request(&self, cwd: &str) -> (&'static str, Value) {
        match self {
            Self::File(path) => ("fs.file.download_token", json!({"cwd":cwd,"path":path})),
            Self::Export {
                agent,
                format,
                scope,
            } => (
                "agent.timeline.export",
                json!({"agentId":agent,"format":format,"scope":scope}),
            ),
        }
    }
    fn grant(&self, reply: &Value) -> anyhow::Result<Download> {
        let grant = Download::grant(reply)?;
        if let Self::Export {
            agent,
            format,
            scope,
        } = self
        {
            anyhow::ensure!(
                grant.size <= 16 * 1024 * 1024
                    && reply["source"] == "persisted_timeline"
                    && reply["agentId"] == *agent
                    && reply["format"] == *format
                    && reply["scope"] == *scope,
                "The host returned an unexpected conversation export."
            );
        }
        Ok(grant)
    }
    fn release(&self, s: &mut Desktop, reply: &Value) {
        if let Self::Export { agent, .. } = self
            && let Some(token) = reply["token"].as_str()
            && s.supports("agent.timeline.export.cancel")
        {
            s.request(
                "agent.timeline.export.cancel",
                json!({"agentId":agent,"token":token}),
                |_, _, _, _| {},
            );
        }
    }
}

impl Desktop {
    pub(in crate::ui) fn export_choice(&self, id: &str) -> Option<Choice> {
        if !self.supports("agent.timeline.export") || !self.supports("agent.timeline.export.cancel")
        {
            return None;
        }
        let agent = id.to_owned();
        Some(Choice::new(
            "download",
            "Export conversation…",
            "Markdown or HTML file",
            move |s, w, cx| {
                let mut choices = vec![];
                for (scope, what) in [("conversation", "Messages"), ("timeline", "Full timeline")] {
                    for (format, label) in [("markdown", "Markdown"), ("html", "HTML")] {
                        let source = Source::Export {
                            agent: agent.clone(),
                            format,
                            scope,
                        };
                        let detail = if scope == "timeline" {
                            "Includes tool output, which may contain private data"
                        } else {
                            "Saved conversation on the host"
                        };
                        choices.push(Choice::new(
                            "file-text",
                            format!("{what} · {label}"),
                            detail,
                            move |s, w, cx| {
                                s.destination(source.clone(), w, cx);
                            },
                        ));
                    }
                }
                s.picker("Export conversation", choices, w, cx);
            },
        ))
    }

    pub(super) fn save_copy(&mut self, path: &str, window: &mut Window, cx: &mut Cx) {
        self.destination(Source::File(path.into()), window, cx);
    }

    fn destination(&mut self, source: Source, window: &mut Window, cx: &mut Cx) {
        if self.transfer.is_some() {
            self.fail("Finish or cancel this window’s download first.");
            return;
        }
        let Some(home) = std::env::home_dir() else {
            self.fail("Could not locate your home directory.");
            return;
        };
        let downloads = home.join("Downloads");
        let dir = if downloads.is_dir() { downloads } else { home };
        let proposed = source.name();
        let valid = !matches!(proposed.as_str(), "" | "." | "..")
            && !proposed.chars().any(|c| c.is_control());
        let ask = cx.prompt_for_new_path(&dir, valid.then_some(proposed.as_str()));
        let cwd = self.cwd().to_owned();
        let host = self.host_id().to_owned();
        cx.spawn_in(window, async move |view, cx| {
            let selection = ask.await;
            let _ = view.update_in(cx, |s, _, cx| {
                if s.host_id() != host || s.cwd() != cwd {
                    s.fail("The workspace changed. Start the download again.");
                } else {
                    match selection {
                        Ok(Ok(Some(dest))) => s.download_to(source, dest),
                        Ok(Ok(None)) => {}
                        _ => s.fail("The destination picker could not open."),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::ui) fn download_to(&mut self, source: Source, dest: PathBuf) {
        if self.transfer.is_some() {
            return self.fail("Another download is running.");
        }
        if dest.exists() {
            return self.fail("Choose a new filename to avoid replacing an existing file.");
        }
        let id = Uuid::new_v4();
        let name = source.name();
        let (method, params) = source.request(self.cwd());
        let sent = self.request(method, params, move |s, reply, w, cx| {
            let active = s.transfer.as_ref().is_some_and(|t| t.id == id);
            let grant = match checked(reply) {
                Ok(value) => value,
                Err(error) => {
                    if active {
                        s.transfer = None;
                        s.fail(error);
                    }
                    return;
                }
            };
            if !active {
                source.release(s, &grant);
                return;
            }
            let download = match source.grant(&grant) {
                Ok(transfer) => transfer,
                Err(error) => {
                    s.transfer = None;
                    source.release(s, &grant);
                    s.fail(error.to_string());
                    return;
                }
            };
            let (cancel, stop) = oneshot::channel();
            if let Some(t) = s.transfer.as_mut() {
                t.size = Some(download.size);
                t.progress = download.received.clone();
                t.cancel = Some(cancel);
            }
            let daemon = s.services.daemon.clone();
            let target = s.connection.target.clone();
            let host = s.host_id().to_owned();
            let task = s.services.runtime.spawn(async move {
                tokio::select! {
                    biased;
                    _=stop=>Ok(None),
                    result=download.save(daemon,target,&dest)=>result.map(|_|Some(dest)),
                }
            });
            cx.spawn_in(w, async move |view, cx| {
                let outcome = task.await.map_err(anyhow::Error::from).and_then(|r| r);
                let _ = view.update(cx, |s, cx| {
                    if host == s.host_id() && !matches!(outcome, Ok(Some(_))) {
                        source.release(s, &grant);
                    }
                    if s.transfer.as_ref().is_none_or(|t| t.id != id) {
                        return;
                    }
                    s.transfer = None;
                    match outcome {
                        Ok(Some(path)) => s.success(format!("Saved to {}", path.display())),
                        Ok(None) => s.success("Download canceled"),
                        Err(e) => s.fail(format!("Download failed. {e}")),
                    }
                    cx.notify();
                });
            })
            .detach();
        });
        if sent {
            self.transfer = Some(Transfer {
                id,
                name,
                size: None,
                progress: Default::default(),
                cancel: None,
            });
        }
    }

    fn cancel_download(&mut self) {
        if let Some(t) = self.transfer.as_mut() {
            if let Some(cancel) = t.cancel.take() {
                let _ = cancel.send(());
            } else if t.size.is_none() {
                self.transfer = None;
                self.success("Download canceled");
            }
        }
    }

    pub(in crate::ui) fn download_progress(&self, p: Palette, cx: &mut Cx) -> Option<Div> {
        let t = self.transfer.as_ref()?;
        let done = t.progress.load(Ordering::Relaxed);
        let state = t.size.map_or_else(
            || "Preparing…".to_owned(),
            |size| {
                let pct = done.saturating_mul(100).checked_div(size).unwrap_or(0);
                format!("{pct}%")
            },
        );
        Some(
            row()
                .gap(px(5.))
                .flex_shrink_0()
                .text_color(p.accent)
                .child(icon("download", 12.))
                .child(line(format!("{} · {state}", label(&t.name, 22))))
                .child(
                    tool("cancel-transfer", "x", "Cancel download", cx, |s, _, _| {
                        s.cancel_download();
                    })
                    .size(px(17.)),
                ),
        )
    }
}
