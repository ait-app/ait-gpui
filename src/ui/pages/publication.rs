use super::*;
use crate::online::{Account, Phase};

impl Desktop {
    pub(in crate::ui) fn load_publication(&mut self) {
        if !self.local() || !self.supports("publication.status") || self.overview.publishing {
            return;
        }
        self.rpc("publication.status", json!({}), |s, data, _, _| {
            if !s.overview.publishing && s.current_machine(&data) {
                s.overview.publication = data;
            }
        });
    }
    fn current_machine(&self, data: &Value) -> bool {
        self.local()
            && self.connection.server.as_ref().is_some_and(|host| {
                !host.instance.is_empty()
                    && data["serverId"] == host.id
                    && data["instanceId"] == host.instance
            })
    }
    pub(super) fn machine_card(&self, p: Palette, cx: &mut Cx) -> Option<Div> {
        let d = &self.overview.publication;
        if !self.current_machine(d) || d["management"]["mode"] != "managed" {
            return None;
        }
        let hub = &d["hub"]["status"];
        let connected = hub["online"] == true;
        let bound =
            d["management"]["binding"].is_object() || connected || hub["connecting"] == true;
        let pending = self.overview.publishing;
        let status = if pending {
            "Updating machine authorization…"
        } else if connected {
            "This host is available through Ait Hub."
        } else if hub["connecting"] == true {
            "Connecting to Ait Hub…"
        } else if let Some(error) = hub["error"].as_str().or(hub["rejected"].as_str()) {
            error
        } else if bound {
            "This host is authorized and currently offline."
        } else {
            "This host is offline. Authorize it to access its workspaces from your other devices."
        };
        let account = self.services.account.borrow();
        let can_authorize = account
            .as_ref()
            .is_some_and(|a| a.snapshot().phase == Phase::Online && a.supports_enrollment());
        let mut content = row()
            .p(px(16.))
            .w_full()
            .gap(px(10.))
            .child(dot(if connected { p.accent } else { p.faint }))
            .child(
                div()
                    .flex_1()
                    .text_size(px(13.))
                    .text_color(p.sub)
                    .child(status.to_owned()),
            );
        if !pending {
            if bound && self.supports("publication.stop") {
                content = content.child(button(
                    "stop-publication",
                    tr("Disconnect…"),
                    cx,
                    Self::stop_publication,
                ));
            } else if can_authorize && self.supports("publication.authorize") {
                content = content.child(button(
                    "authorize-publication",
                    "Authorize…",
                    cx,
                    Self::authorize_machine,
                ));
            }
        }
        Some(section(p, "This computer").child(card(p).child(content)))
    }
    fn stop_publication(&mut self, w: &mut Window, cx: &mut Cx) {
        let machine = self.overview.publication.clone();
        self.confirm(
            "Disconnect this computer?",
            concat!("This revokes the daemon’s machine authorization and closes remote access for all clients. ", "Local sessions keep running. You’ll need to authorize this computer again to bring it online."),
            tr("Disconnect"),
            w,
            cx,
            move |s, _, _| {
                if s.current_machine(&machine) {
                    s.publication_command("publication.stop", json!({}));
                }
            },
        );
    }
    fn publication_command(&mut self, method: &'static str, params: Value) {
        self.overview.publishing = self.request(method, params, move |s, result, _, _| {
            s.overview.publishing = false;
            match checked(result) {
                Ok(d) => {
                    s.overview.publication = d;
                    s.success(if method == "publication.stop" {
                        "Remote access disconnected"
                    } else {
                        "Authorization sent to the local daemon"
                    });
                }
                Err(error) => s.fail(error),
            }
        });
    }
    fn authorize_machine(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(account) = self.services.account.borrow().clone() else {
            return;
        };
        let machine = self.overview.publication.clone();
        let details = format!(
            "Allow {} on {} to access this host’s projects, files, agents and terminals? The daemon will stay authorized after sign-out and restart. Disconnect it here to revoke access.",
            account.snapshot().name,
            account.center
        );
        self.form(
            "Authorize this computer",
            details,
            "Authorize",
            vec![
                Field::new("Display name", "Computer name")
                    .value(format!("Ait on {}", text(&machine, "platform"))),
            ],
            w,
            cx,
            move |s, v, _, cx| {
                let name = v[0].trim();
                if name.is_empty() || name.chars().count() > 320 {
                    return Err("Use a name between 1 and 320 characters.".into());
                }
                if !s.current_machine(&machine)
                    || s.overview.publishing
                    || !s.same_account(&account)
                {
                    return Err(
                        "The account or host changed. Reopen the online service page.".into(),
                    );
                }
                s.send_authorization(account.clone(), machine.clone(), name.into(), cx);
                Ok(())
            },
        );
    }
    pub(super) fn same_account(&self, account: &Account) -> bool {
        self.services
            .account
            .borrow()
            .as_ref()
            .is_some_and(|a| a.same_login(account))
    }
    fn send_authorization(&mut self, account: Account, machine: Value, name: String, cx: &mut Cx) {
        self.overview.publishing = true;
        cx.spawn(async move |view, cx| {
            let result = account
                .authorize_host(text(&machine, "serverId"), text(&machine, "platform"), name)
                .await;
            let _ = view.update(cx, |s, cx| {
                s.overview.publishing = false;
                if !s.current_machine(&machine) || !s.same_account(&account) {
                    s.fail("Host or account changed. Authorization was cancelled.");
                } else {
                    match result {
                        Ok(grant) => s.publication_command(
                            "publication.authorize",
                            json!({"authorization":grant,"mode":"explicit"}),
                        ),
                        Err(error) => s.fail(error.to_string()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
