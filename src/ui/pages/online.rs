use super::*;
use crate::online::{Account, DEFAULT_CENTER, GLOBAL_CENTER, Phase, normalize};

impl Desktop {
    pub(in crate::ui) fn show_online(&mut self, w: &mut Window, cx: &mut Cx) {
        self.show_page(Page::Online, w, cx);
    }
    fn sign_in(&mut self, center: String, cx: &mut Cx) {
        if self.services.account.borrow().is_some() {
            return;
        }
        let installation = self.services.prefs.borrow().installation.clone();
        let (account, urls) = Account::login(&self.services.runtime, center, installation);
        *self.services.account.borrow_mut() = Some(account.clone());
        let shared = self.services.account.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(url) = urls.recv().await {
                cx.update(|cx| {
                    if shared.borrow().as_ref().is_some_and(|a| {
                        a.same_login(&account) && a.snapshot().phase == Phase::SigningIn
                    }) {
                        cx.open_url(&url);
                    }
                });
            }
        })
        .detach();
        self.persist(cx);
        cx.refresh_windows();
    }
    fn custom_service(&mut self, w: &mut Window, cx: &mut Cx) {
        self.form(
            "Sign in to a custom service",
            "Use the HTTPS API base of a service you trust. Your browser will open that service.",
            "Open browser",
            vec![Field::new("Account service URL", "https://example.org/api")],
            w,
            cx,
            |s, v, _, cx| {
                if v[0].trim().is_empty() {
                    return Err("Enter your service URL.".into());
                }
                let center = normalize(&v[0]).map_err(|e| e.to_string())?;
                s.sign_in(center, cx);
                Ok(())
            },
        );
    }
    fn sign_out(&mut self, w: &mut Window, cx: &mut Cx) {
        if let Some(account) = self.services.account.borrow_mut().take() {
            account.logout();
        }
        self.overview.invitation = None;
        for window in self
            .services
            .windows
            .borrow()
            .iter()
            .filter_map(|v| v.upgrade())
        {
            if window.entity_id() != cx.entity_id() {
                window.update(cx, |s, _| s.overview.invitation = None);
            }
        }
        if matches!(self.connection.target, Target::Online(_)) && !self.has_edits() {
            self.change_host(Target::startup(), w, cx);
        }
        cx.refresh_windows();
    }
    fn login_choices(&self, p: Palette, cx: &mut Cx) -> Div {
        let info = concat!(
            "Choose an Ait service. Sign-in credentials stay in memory until you sign out or quit. ",
            "You can connect to your online hosts and manage remote access to this computer."
        );
        let sign_in = card(p)
            .p(px(24.))
            .gap(px(14.))
            .child(icon("cloud", 26.).text_color(p.accent))
            .child(title("Sign in with your browser").text_size(px(18.)))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(p.sub)
                    .max_w(px(570.))
                    .child(info),
            )
            .child(
                row()
                    .gap(px(9.))
                    .flex_wrap()
                    .child(primary("signin-default", tr("Sign in"), cx, |s, _, cx| {
                        s.sign_in(DEFAULT_CENTER.into(), cx)
                    }))
                    .child(button("signin-global", "Global service", cx, |s, _, cx| {
                        s.sign_in(GLOBAL_CENTER.into(), cx)
                    }))
                    .child(button(
                        "signin-custom",
                        "Custom service…",
                        cx,
                        Self::custom_service,
                    )),
            );
        let option = || row().px(px(15.)).min_h(px(58.)).gap(px(10.));
        let (name, detail) = Self::startup_host_label();
        let other = card(p)
            .child(
                option()
                    .child(icon("link", 15.))
                    .child(line("Connect with an address and API token").flex_1())
                    .child(button(
                        "online-direct",
                        tr("Connect…"),
                        cx,
                        Self::direct_host,
                    )),
            )
            .child(rule(p))
            .child(
                option()
                    .child(icon("terminal", 15.))
                    .child(line("Connect through OpenSSH").flex_1())
                    .child(button("online-ssh", "SSH…", cx, Self::ssh_host)),
            )
            .child(rule(p))
            .child(
                option()
                    .child(icon("monitor", 15.))
                    .child(line(detail).flex_1())
                    .child(button("online-local", name, cx, |s, w, cx| {
                        s.change_host(Target::startup(), w, cx)
                    })),
            );
        col()
            .gap(px(12.))
            .child(sign_in)
            .children(self.machine_card(p, cx))
            .child(section(p, "Other connection options").child(other))
    }
    pub(super) fn online_view(&self, p: Palette, cx: &mut Cx) -> Div {
        let mut body = col().gap(px(12.));
        let Some(account) = self.services.account.borrow().clone() else {
            return self.login_choices(p, cx);
        };
        let snapshot = account.snapshot();
        let name = if snapshot.name.is_empty() {
            "Ait account".into()
        } else {
            snapshot.name
        };
        let (status, color, cancel) = match snapshot.phase.clone() {
            Phase::SigningIn => (
                "Finish signing in in your browser.".to_owned(),
                p.blue,
                true,
            ),
            Phase::Connecting => ("Connecting to Ait Hub…".into(), p.blue, false),
            Phase::Online => (tr("Connected").into(), p.accent, false),
            Phase::Retrying(e) => (format!("{e} Retrying…"), p.orange, false),
            Phase::Failed(e) => (e, p.danger, true),
            Phase::SignedOut => ("Signed out".into(), p.sub, true),
        };
        let logout = button(
            "logout",
            if cancel {
                tr("Dismiss")
            } else {
                tr("Sign out")
            },
            cx,
            move |s, w, cx| {
                if cancel {
                    s.sign_out(w, cx);
                } else {
                    let detail = "Online connections in all windows will close. Authorized machines will stay online.";
                    s.confirm(
                        "Sign out of Ait?",
                        detail,
                        tr("Sign out"),
                        w,
                        cx,
                        Self::sign_out,
                    );
                }
            },
        );
        let summary = card(p)
            .p(px(18.))
            .gap(px(9.))
            .child(
                row()
                    .gap(px(8.))
                    .child(dot(color))
                    .child(title(name).flex_1())
                    .child(logout),
            )
            .child(line(account.center.clone()).text_color(p.sub))
            .child(div().text_color(color).child(status));
        body = body.child(summary).children(self.machine_card(p, cx));
        if snapshot.phase == Phase::Online {
            let mut hosts = card(p);
            if snapshot.hosts.is_empty() {
                let detail = "Sign in on the computer that runs your agents and authorize its daemon to connect.";
                hosts =
                    hosts.child(empty(p, "monitor", "No hosts registered", detail).min_h(px(198.)));
            }
            for (i, host) in snapshot.hosts.into_iter().enumerate() {
                if i > 0 {
                    hosts = hosts.child(rule(p));
                }
                let online = host.online();
                let host_id = host.host_id.clone();
                let current = matches!(&self.connection.target,Target::Online(remote) if remote.owns(&host_id));
                let subtitle = [host.platform.as_deref(), host.app_version.as_deref()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · ");
                let label = if host.name.is_empty() {
                    "Ait host".into()
                } else {
                    host.name.clone()
                };
                let remote = account.remote(host.clone());
                let new = remote.clone();
                hosts = hosts.child(
                    row()
                        .w_full()
                        .px(px(15.))
                        .min_h(px(67.))
                        .gap(px(9.))
                        .child(dot(if online { p.accent } else { p.faint }))
                        .child(col().flex_1().child(title(label)).child(muted(p, subtitle)))
                        .when(!online, |s| s.child(muted(p, host.state)))
                        .when(online, |s| {
                            s.child(button(
                                ("switch-online", i),
                                if current {
                                    tr("Reconnect")
                                } else {
                                    tr("Connect")
                                },
                                cx,
                                move |s, w, cx| {
                                    s.change_host(Target::Online(remote.clone()), w, cx)
                                },
                            ))
                            .child(tool(
                                ("open-online", i),
                                "panels-top-left",
                                tr("Open in new window"),
                                cx,
                                move |s, _, cx| {
                                    s.services.open(Target::Online(new.clone()), None, cx)
                                },
                            ))
                        }),
                );
            }
            body = body.child(section(p, tr("Your hosts")).child(hosts));
            if !snapshot.shares.is_empty() {
                let mut shared = card(p);
                for (i, share) in snapshot.shares.into_iter().enumerate() {
                    let label = share.display_name.clone();
                    let subtitle = format!(
                        "{} · {} · {}",
                        share.resource_kind,
                        share.owner(),
                        share.host_name
                    );
                    let online = share.state == "online";
                    let remote = account.shared(share);
                    shared = shared.when(i > 0, |s| s.child(rule(p))).child(
                        row()
                            .w_full()
                            .px(px(15.))
                            .min_h(px(67.))
                            .gap(px(9.))
                            .child(icon("users", 15.).text_color(p.sub))
                            .child(col().flex_1().child(title(label)).child(muted(p, subtitle)))
                            .when(!online, |s| s.child(muted(p, tr("Reconnecting…"))))
                            .when(online, |s| {
                                s.child(button(
                                    ("open-share", i),
                                    tr("Open in new window"),
                                    cx,
                                    move |s, _, cx| {
                                        s.services.open(Target::Online(remote.clone()), None, cx);
                                    },
                                ))
                            }),
                    );
                }
                body = body.child(section(p, "Shared with you").child(shared));
            }
        }
        body
    }
}
