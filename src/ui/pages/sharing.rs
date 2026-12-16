use super::*;

impl Desktop {
    pub(in crate::ui) fn load_shares(&mut self) {
        self.overview_request("share.list", json!({}), |s, d| {
            s.overview.shares = array(&d, "shares").to_vec();
            if s.overview.invitation.as_ref().is_some_and(|(_, id, _, _)| {
                !s.overview
                    .shares
                    .iter()
                    .any(|r| r["shareId"] == id.to_string() && r["state"] == "accepted")
            }) {
                s.overview.invitation = None;
            }
            s.overview.groups = array(&d, "groups").to_vec();
        });
    }
    pub(super) fn new_share(&mut self, w: &mut Window, cx: &mut Cx) {
        let mut options = vec![];
        for workspace in self.dir.sorted() {
            let params = json!({"resourceKind":"workspace","resourceKey":workspace.id,"displayName":workspace.title(),"projectName":workspace.project_display_name});
            options.push(Choice::new(
                "folder",
                workspace.title(),
                format!("Workspace · {}", workspace.project_display_name),
                move |s, w, cx| s.share_audience(params.clone(), w, cx),
            ));
        }
        for project in self.dir.projects.rows.values() {
            let params = json!({"resourceKind":"project","resourceKey":project.id,"displayName":project.name()});
            options.push(Choice::new(
                "folders",
                project.name(),
                "Entire project",
                move |s, w, cx| s.share_audience(params.clone(), w, cx),
            ));
        }
        options.push(Choice::new("server", "Entire host", self.connection.host(), |s, w, cx| s.share_audience(json!({"resourceKind":"node","resourceKey":"","displayName":s.connection.host()}), w, cx)));
        self.picker("Choose what to share", options, w, cx);
    }
    pub(super) fn share_audience(&mut self, resource: Value, w: &mut Window, cx: &mut Cx) {
        let mut direct = resource.clone();
        direct["audience"] = json!("people");
        let mut options = vec![Choice::new(
            "user-plus",
            "Direct invitation",
            "People who accept your invitation",
            move |s, w, cx| {
                s.confirm_share(direct.clone(), "people who accept the invitation", w, cx)
            },
        )];
        for group in &self.overview.groups {
            let name = text(group, "name");
            let mut params = resource.clone();
            params["groupId"] = group["groupId"].clone();
            params["audience"] = json!("group");
            let label = name.clone();
            options.push(Choice::new(
                "users",
                name,
                "Everyone in this group",
                move |s, w, cx| {
                    s.confirm_share(
                        params.clone(),
                        &format!("the entire group “{label}”"),
                        w,
                        cx,
                    )
                },
            ));
        }
        self.picker("Share with", options, w, cx);
    }
    fn confirm_share(&mut self, mut params: Value, audience: &str, w: &mut Window, cx: &mut Cx) {
        let name = text(&params, "displayName");
        params["permission"] = json!("operate");
        let kind = if params["resourceKind"] == "node" {
            "entire host"
        } else {
            params["resourceKind"].as_str().unwrap_or_default()
        };
        self.form("Grant access?", format!("Allow {audience} to operate the {kind} “{name}”. This includes running agents and changing files."), "Share", vec![], w, cx, move |s, _, _, _| {
            s.rpc("share.set", params.clone(), |s, d, _, _| {
                s.success(if d["share"]["audience"] == "people" { "Share saved. Select it to create an invitation link." } else { "Share setting saved" });
                s.load_shares();
            });
            Ok(())
        });
    }
    fn share_actions(&mut self, index: usize, w: &mut Window, cx: &mut Cx) {
        let Some(share) = self.overview.shares.get(index) else {
            return;
        };
        let mut params =
            json!({"resourceKind":share["resourceKind"],"resourceKey":share["resourceKey"]});
        if share["groupId"].is_string() {
            params["groupId"] = share["groupId"].clone();
        }
        let mut actions = vec![];
        if share["audience"] == "people"
            && share["state"] == "accepted"
            && let Some(id) = share["shareId"]
                .as_str()
                .and_then(|v| uuid::Uuid::try_parse(v).ok())
        {
            let title = text(share, "displayName");
            actions.push(Choice::new(
                "link",
                "Create an invitation link",
                "One recipient, by username or email",
                move |s, w, cx| {
                    s.invitation_form(id, title.clone(), w, cx);
                },
            ));
        }
        if let Some(code) = share["code"].as_str() {
            actions.push(Choice::new("info", "Share status", code, |s, _, _| {
                s.load_shares()
            }));
        }
        let heading = text(share, "displayName");
        actions.push(
            Choice::new(
                "user-minus",
                "Revoke access",
                "Remove this share",
                move |s, w, cx| {
                    let params = params.clone();
                    s.confirm(
                        "Revoke access?",
                        "People using this share will lose access.",
                        "Revoke",
                        w,
                        cx,
                        move |s, _, _| {
                            s.rpc("share.remove", params.clone(), |s, _, _, _| s.load_shares());
                        },
                    );
                },
            )
            .danger(),
        );
        self.picker(heading, actions, w, cx);
    }
    fn invitation_form(&mut self, id: uuid::Uuid, resource: String, w: &mut Window, cx: &mut Cx) {
        let Some(account) = self
            .services
            .account
            .borrow()
            .clone()
            .filter(|a| a.registered(self.host_id()))
        else {
            self.reader("Sign in as the host owner", "Use the online account that owns this computer and wait for the host to come online.", vec![Choice::new("cloud", tr("Online service"), "", Self::show_online)], w, cx);
            return;
        };
        let info = format!(
            "Create a one-time link for someone to operate “{resource}”. This can include running agents and editing files. You choose how to send the link."
        );
        self.form(
            "Invite a person",
            info,
            "Create link",
            vec![Field::new("Recipient", "Username or email address")],
            w,
            cx,
            move |s, value, _, cx| {
                let contact = value[0].trim();
                if contact.is_empty() || contact == "@" {
                    return Err("Enter a username or email address.".into());
                }
                if !s.same_account(&account) || !account.registered(s.host_id()) {
                    return Err("The host or account changed. Reopen sharing.".into());
                }
                s.issue_invitation(account.clone(), id, contact.to_owned(), cx);
                Ok(())
            },
        );
    }
    fn issue_invitation(
        &mut self,
        account: crate::online::Account,
        id: uuid::Uuid,
        contact: String,
        cx: &mut Cx,
    ) {
        let host = self.host_id().to_owned();
        let requester = account.clone();
        let receiver = contact.clone();
        let task = self
            .services
            .runtime
            .spawn(async move { requester.invite(&host, id, &receiver).await });
        let server = self.host_id().to_owned();
        cx.spawn(async move |view, cx| {
            let result = task.await.map_err(anyhow::Error::from).and_then(|v| v);
            let _ = view.update(cx, |s, cx| {
                if !s.same_account(&account) || s.host_id() != server {
                    return;
                }
                match result {
                    Ok(url) => {
                        s.overview.invitation = Some((account, id, contact, url));
                        s.success("Invitation created. Copy the one-time link from Sharing.");
                    }
                    Err(e) => s.fail(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn sharing(&self, p: Palette, cx: &mut Cx) -> Div {
        let o = &self.overview;
        let mut body = col().gap(px(10.));
        if let Some((account, id, contact, _)) = &o.invitation
            && self.same_account(account)
            && account.registered(self.host_id())
            && o.shares
                .iter()
                .any(|share| share["shareId"] == id.to_string() && share["state"] == "accepted")
        {
            body = body.child(
                card(p).child(
                    row()
                        .gap(px(10.))
                        .p(px(14.))
                        .child(icon("link", 15.).text_color(p.accent))
                        .child(line(format!("Invitation for {contact}")).flex_1())
                        .child(button("copy-invite", "Copy link", cx, |s, _, cx| {
                            if let Some((account, _, _, url)) = &s.overview.invitation
                                && s.same_account(account)
                                && account.registered(s.host_id())
                            {
                                s.copy(url.clone(), cx);
                            }
                        }))
                        .child(tool("close-invite", "x", "Hide link", cx, |s, _, _| {
                            s.overview.invitation = None
                        })),
                ),
            );
        }
        if o.shares.is_empty() {
            body = body.child(blank_page(
                p,
                "users",
                if o.loading {
                    "Loading shares…"
                } else {
                    "Nothing shared"
                },
                "Choose a workspace, project, or host to share.",
            ))
        } else {
            body = body.child(
                card(p).children(o.shares.iter().enumerate().map(|(i, share)| {
                    let group = o.groups.iter().find(|g| g["groupId"] == share["groupId"]);
                    let audience = group
                        .and_then(|g| g["name"].as_str())
                        .unwrap_or("Direct invitation");
                    let name = share["displayName"]
                        .as_str()
                        .or(share["resourceKey"].as_str())
                        .unwrap_or("Resource");
                    clickable(
                        ("share", i),
                        format!("{name} · {audience}"),
                        cx,
                        move |s, w, cx| s.share_actions(i, w, cx),
                    )
                    .w_full()
                    .h(px(66.))
                    .rounded_none()
                    .px(px(13.))
                    .gap(px(10.))
                    .hover(move |s| s.bg(p.raised))
                    .when(i > 0, |s| s.border_t_1().border_color(p.edge))
                    .child(icon("users", 16.).text_color(p.sub))
                    .child(
                        col()
                            .flex_1()
                            .gap(px(4.))
                            .child(title(name.to_owned()))
                            .child(muted(
                                p,
                                format!("{audience} · {}", text(share, "resourceKind")),
                            )),
                    )
                    .child(muted(p, text(share, "state")))
                    .child(icon("ellipsis", 14.).text_color(p.sub))
                })),
            );
        }
        if !o.groups.is_empty() {
            body = body.child(
                section(p, "Groups").child(
                    card(p).children(
                        o.groups
                            .iter()
                            .map(|g| field_row(p, text(g, "name"), text(g, "myRole"))),
                    ),
                ),
            );
        }
        body
    }
}
