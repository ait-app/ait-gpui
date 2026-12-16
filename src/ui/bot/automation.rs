//! Owner-only channel setup. The center issues a secret exactly once.
//! Do not retain the response in the channel directory or show server errors
//! verbatim here. They can contain private setup data.
use super::*;
mod draft;
mod github;
mod receipt;
pub(in crate::ui) use receipt::WebhookReceipt;
use receipt::{ResultKind, issued_url};

const WEBHOOK: &str = "bot.channel.webhook.create";
const ROTATE: &str = "bot.channel.webhook.rotate";
const GITHUB: &str = "bot.channel.github.create";
const CONFIGURE: &str = "bot.channel.github.configure";
const UPDATE: &str = "bot.channel.update";

#[derive(Clone)]
struct Setup {
    host: String,
    workspace: String,
    tab: Uuid,
    builtin: String,
    method: &'static str,
}
impl Setup {
    fn start(s: &mut Desktop, method: &'static str) -> Option<Self> {
        if !protected(&s.connection.target) {
            s.fail(
                "Use a local host, SSH, WSS or your online account to protect channel credentials.",
            );
            return None;
        }
        let setup = Self {
            host: s.host_id().into(),
            workspace: s.workspace.clone(),
            tab: s.bot.id,
            builtin: s.bot.data.channel().into(),
            method,
        };
        setup.valid(s).then_some(setup)
    }

    fn valid(&self, s: &Desktop) -> bool {
        self.host == s.host_id()
            && self.workspace == s.workspace
            && self.tab == s.bot.id
            && self.builtin == s.bot.data.channel()
            && s.on_bot()
            && s.bot.data.active()
            && s.scope() == Scope::Owner
            && s.supports(self.method)
            && protected(&s.connection.target)
    }
}

impl Desktop {
    pub(super) fn automation_options(&self, rows: &mut Vec<Choice>) {
        if self.scope() != Scope::Owner || !self.bot.data.active() {
            return;
        }
        if self.supports(WEBHOOK) {
            rows.push(Choice::new(
                "link",
                tr("Webhook"),
                "Receive events at a new URL",
                |s, w, cx| s.webhook_setup(None, w, cx),
            ));
        }
        if self.supports(CONFIGURE) || self.supports(GITHUB) {
            rows.push(Choice::new(
                "github",
                "GitHub App",
                "Review pull requests for allowed senders",
                |s, w, cx| s.github_start(None, w, cx),
            ));
        }
    }

    pub(super) fn automation_actions(
        &self,
        id: &str,
        config: &Value,
        enabled: bool,
        actions: &mut Vec<Choice>,
    ) {
        let Ok(id) = Uuid::parse_str(id) else { return };
        match config["kind"].as_str() {
            Some("webhook") => {
                if let Some(url) = issued_url(&config["url"]) {
                    actions.push(Choice::new("copy", tr("Copy URL"), "", move |s, _, cx| {
                        s.copy(url.clone(), cx)
                    }));
                    if self.supports(ROTATE) {
                        actions.push(
                            Choice::new("key-round", tr("Rotate secret"), "", move |s, w, cx| {
                                s.webhook_setup(Some(id), w, cx)
                            })
                            .danger(),
                        );
                    }
                }
            }
            Some("github") if self.supports(CONFIGURE) || self.supports(UPDATE) => {
                let config = config.clone();
                actions.push(Choice::new("github", tr("Edit"), "", move |s, w, cx| {
                    s.github_start(Some((id, &config, enabled)), w, cx)
                }));
            }
            _ => {}
        }
    }

    fn webhook_setup(&mut self, channel: Option<Uuid>, w: &mut Window, cx: &mut Cx) {
        let mut params = json!({"workspaceId":self.workspace});
        let (method, action, detail, expected) = match channel {
            Some(id) => {
                params["channelId"] = json!(id);
                (
                    ROTATE,
                    tr("Rotate secret"),
                    "The old secret stops working immediately. Update every sender with the replacement.",
                    ResultKind::Rotated,
                )
            }
            None => (
                WEBHOOK,
                tr("Create webhook"),
                "The Online service will issue a URL and enable this channel. Anyone with the URL and secret can ask the bot to run tools with its current permissions.",
                ResultKind::Webhook,
            ),
        };
        let Some(setup) = Setup::start(self, method) else {
            return;
        };
        let body = format!(
            "{} · {}\n\n{detail}\n\nStay here until you have copied the secret. It is available only once.",
            self.connection.host(),
            self.workspace().map(|ws| ws.branch()).unwrap_or_default()
        );
        self.confirm(action, body, action, w, cx, move |s, w, cx| {
            s.issue_channel(setup.clone(), params.clone(), expected, w, cx)
        })
    }

    fn issue_channel(
        &mut self,
        setup: Setup,
        params: Value,
        expected: ResultKind,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !setup.valid(self) || self.bot.changing || params["workspaceId"] != setup.workspace {
            self.fail("Channel setup changed. Reopen the channel list.");
            return;
        }
        let progress = self.progress(tr("Channels").into(), "The host is saving the channel. Closing this window leaves the request running and discards any one-time secret.", w, cx);
        let tab = setup.tab;
        self.bot.changing = self.request(setup.method, params, move |s, reply, w, cx| {
            if s.bot.id == tab {
                s.bot.changing = false;
            }
            s.issued_channel(setup, progress, expected, reply, w, cx)
        });
        if !self.bot.changing {
            self.dismiss(w, cx);
        }
    }

    fn issued_channel(
        &mut self,
        setup: Setup,
        progress: Uuid,
        expected: ResultKind,
        reply: Reply,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if !self.in_progress(progress) {
            return;
        }
        if !setup.valid(self) {
            self.dismiss(w, cx);
            return;
        }
        match expected.parse(setup, reply.unwrap_or_default()) {
            Ok(Some(receipt)) => self.show_webhook(receipt, cx),
            result => {
                self.dismiss(w, cx);
                if let Err(message) = result {
                    self.fail(message);
                } else {
                    self.success("Channel updated");
                    self.refresh_bot();
                }
            }
        }
    }
}
#[cfg(test)]
mod tests;

#[cfg(all(unix, feature = "ui-smoke"))]
impl Desktop {
    pub(in crate::ui) fn webhook_example(&mut self, stale: bool, w: &mut Window, cx: &mut Cx) {
        let target = Setup::start(self, WEBHOOK).unwrap();
        let progress = self.progress("Webhook".into(), "Offline fixture", w, cx);
        if stale {
            self.dismiss(w, cx)
        }
        let data = json!({"state":"created","channel":{"id":Uuid::new_v4(),"config":{"kind":"webhook","url":"https://service.example/events/offline-example"}},"secret":"offline-webhook-secret"});
        self.issued_channel(target, progress, ResultKind::Webhook, Ok(data), w, cx)
    }
}
