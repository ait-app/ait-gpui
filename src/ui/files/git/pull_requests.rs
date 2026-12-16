//! The connected host resolves the forge, repository and Git credentials.
//! Dialogs, including the pre-merge refresh, expire when the user leaves.
use super::*;

fn link_actions(data: &Value) -> Vec<Choice> {
    let Some(url) = ["url", "detailsUrl"]
        .into_iter()
        .find_map(|key| data[key].as_str().and_then(web_address))
    else {
        return vec![];
    };
    let target = url.clone();
    vec![
        Choice::new(
            "external-link",
            tr("Open in browser"),
            "",
            move |_, _, cx| cx.open_url(&target),
        ),
        Choice::new("copy", tr("Copy URL"), "", move |s, _, cx| {
            s.copy(url.clone(), cx)
        }),
    ]
}

fn return_to_request(pr: &Rc<Value>) -> Choice {
    let pr = pr.clone();
    Choice::new("arrow-left", tr("Pull request"), "", move |s, w, cx| {
        s.show_pull_request(pr.clone(), w, cx)
    })
}

impl Desktop {
    fn read_forge(
        &mut self,
        method: &'static str,
        mut params: Value,
        w: &mut Window,
        cx: &mut Cx,
        done: impl FnOnce(&mut Self, Value, &mut Window, &mut Cx) + 'static,
    ) {
        let workspace = self.workspace.clone();
        if workspace.is_empty() || !self.supports(method) {
            self.fail("This host does not provide the requested repository data.");
            return;
        }
        let cwd = self.cwd().to_string();
        params["cwd"] = json!(cwd);
        let id = self.progress(
            tr("Pull request").to_owned(),
            "Reading repository data…",
            w,
            cx,
        );
        let sent = self.request(method, params, move |s, result, w, cx| {
            if !s.in_progress(id) {
                return;
            }
            s.dismiss(w, cx);
            if s.workspace != workspace || s.cwd() != cwd {
                return;
            }
            match checked(result) {
                Ok(data) => done(s, data, w, cx),
                Err(message) => s.fail(message),
            }
        });
        if !sent && self.in_progress(id) {
            self.dismiss(w, cx);
        }
    }

    pub(super) fn pull_request(&mut self, w: &mut Window, cx: &mut Cx) {
        self.read_forge(
            "checkout.pr.status",
            json!({}),
            w,
            cx,
            |s, mut data, w, cx| {
                if data["status"].is_object() {
                    s.show_pull_request(Rc::new(data["status"].take()), w, cx);
                } else {
                    let auth = text(&data, "authState");
                    if auth.is_empty() || auth == "authenticated" {
                        s.success("No pull request for this branch.")
                    } else {
                        s.fail(format!("Pull requests unavailable · {auth}"))
                    }
                }
            },
        );
    }

    fn show_pull_request(&mut self, pr: Rc<Value>, w: &mut Window, cx: &mut Cx) {
        let mut actions = vec![];
        if !array(&pr, "checks").is_empty() {
            let request = pr.clone();
            actions.push(Choice::new(
                "list-checks",
                tr("Checks"),
                "",
                move |s, w, cx| s.checks(request.clone(), w, cx),
            ));
        }
        if self.supports("checkout.pr.timeline")
            && let Some(target) = forge::timeline_target(&pr)
        {
            let back = pr.clone();
            actions.push(Choice::new(
                "messages-square",
                "Reviews",
                "",
                move |s, w, cx| {
                    let pr = back.clone();
                    s.read_forge(
                        "checkout.pr.timeline",
                        target.clone(),
                        w,
                        cx,
                        move |s, data, w, cx| {
                            let mut options = vec![return_to_request(&pr)];
                            options.extend(link_actions(&pr));
                            s.reader(
                                format!("Reviews  ·  {}", forge::request_name(&pr)),
                                forge::review_summary(&data),
                                options,
                                w,
                                cx,
                            );
                        },
                    );
                },
            ));
        }
        if self.scope() == Scope::Owner
            && forge::open_request(&pr)
            && (self.supports("checkout.pr.merge")
                || self.supports("checkout.forge.set_auto_merge"))
        {
            let request = pr.clone();
            actions.push(Choice::new(
                "git-merge",
                "Merge options…",
                "",
                move |s, w, cx| s.merge_options(request.clone(), w, cx),
            ));
        }
        actions.extend(link_actions(&pr));
        actions.push(Choice::new(
            "refresh-cw",
            tr("Refresh"),
            "",
            Self::pull_request,
        ));
        self.reader(
            forge::request_name(&pr),
            forge::pull_summary(&pr),
            actions,
            w,
            cx,
        );
    }

    fn checks(&mut self, pr: Rc<Value>, w: &mut Window, cx: &mut Cx) {
        let mut choices = vec![return_to_request(&pr)];
        for check in array(&pr, "checks") {
            let back = pr.clone();
            let data = check.clone();
            let detail = [
                text(check, "status"),
                text(check, "workflow"),
                text(check, "duration"),
            ]
            .into_iter()
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join("  ·  ");
            let description = detail.clone();
            let symbol = match check["status"].as_str() {
                Some("failure") => "circle-x",
                Some("success") => "circle-check",
                Some("pending") => "clock",
                _ => "circle-minus",
            };
            let target = forge::check_target(&pr, check);
            choices.push(Choice::new(
                symbol,
                text(check, "name"),
                description,
                move |s, w, cx| {
                    let mut actions = vec![return_to_request(&back)];
                    actions.extend(link_actions(&data));
                    let name = text(&data, "name");
                    if s.supports("checkout.forge.get_check_details")
                        && let Some(target) = &target
                    {
                        s.read_forge(
                            "checkout.forge.get_check_details",
                            target.clone(),
                            w,
                            cx,
                            move |s, reply, w, cx| {
                                if let Some(result) = reply.get("details").filter(|d| d.is_object())
                                {
                                    if actions.len() == 1 {
                                        actions.extend(link_actions(result));
                                    }
                                    s.reader(name, forge::check_summary(result), actions, w, cx);
                                } else {
                                    s.reader(
                                        name,
                                        "No additional check details were returned.",
                                        actions,
                                        w,
                                        cx,
                                    );
                                }
                            },
                        );
                    } else {
                        s.reader(name, detail.clone(), actions, w, cx);
                    }
                },
            ));
        }
        self.picker(tr("Checks"), choices, w, cx);
    }

    fn merge_options(&mut self, pr: Rc<Value>, w: &mut Window, cx: &mut Cx) {
        let mut choices = vec![return_to_request(&pr)];
        let allow_now = pr["isDraft"] != true && pr["mergeable"] != "CONFLICTING";
        for (name, kind) in [
            ("Merge commit", "merge"),
            ("Squash and merge", "squash"),
            ("Rebase and merge", "rebase"),
        ] {
            if allow_now && self.supports("checkout.pr.merge") {
                choices.push(Self::merge_choice(
                    &pr,
                    name.into(),
                    "checkout.pr.merge",
                    json!({"mergeMethod":kind}),
                ));
            }
            if self.supports("checkout.forge.set_auto_merge") {
                choices.push(Self::merge_choice(
                    &pr,
                    format!("Enable auto-merge · {name}"),
                    "checkout.forge.set_auto_merge",
                    json!({"enabled":true,"mergeMethod":kind}),
                ));
            }
        }
        if self.supports("checkout.forge.set_auto_merge") {
            choices.push(Self::merge_choice(
                &pr,
                "Disable auto-merge".into(),
                "checkout.forge.set_auto_merge",
                json!({"enabled":false}),
            ));
        }
        if choices.len() == 1 {
            self.fail("Resolve conflicts and mark the request ready before merging.");
            return;
        }
        self.picker("Merge options", choices, w, cx);
    }

    fn merge_choice(pr: &Rc<Value>, label: String, method: &'static str, params: Value) -> Choice {
        let pr = pr.clone();
        let description = format!(
            "{} → {}",
            text(&pr, "headRefName"),
            text(&pr, "baseRefName")
        );
        Choice::new("git-merge", label.clone(), description.clone(), move |s,w,cx| {
            let workspace = s.workspace.clone();
            let cwd = s.cwd().to_owned();
            let title = format!("{label}?");
            let detail = format!(
                "{}\n{}\n{}\n\nChecks  {}  ·  Review  {}\n\n\
                 This changes the pull request on the remote repository. \
                 Auto-merge can complete immediately if the repository allows it.",
                forge::request_name(&pr),
                text(&pr,"url"),
                description,
                text(&pr,"checksStatus"),
                pr["reviewDecision"].as_str().unwrap_or("—"),
            );
            let pr=pr.clone();
            let params=params.clone();
            s.confirm(title,detail,&label,w,cx,move|s,w,cx|{
                if s.workspace!=workspace || s.cwd()!=cwd || s.scope()!=Scope::Owner || !s.supports(method) {
                    s.fail("The target workspace or permissions changed. Review the pull request again.");
                    return
                }
                let prior=pr.clone();let params=params.clone();
                s.read_forge("checkout.pr.status", json!({}),w,cx,move|s,data,_,cx|{
                    if !forge::same_request(&prior,&data["status"]){
                        s.fail("The pull request changed. Review its latest status before merging.");
                    } else if let Err(message)=s.git_action(method,params,cx){
                        s.fail(message);
                    }
                });
            });
        }).danger()
    }

    pub(super) fn forge_search(&mut self, w: &mut Window, cx: &mut Cx) {
        self.form(
            "Search issues and pull requests",
            "Search the current project with the host’s repository account.",
            tr("Search"),
            vec![Field::new(tr("Search"), "Title or search terms")],
            w,
            cx,
            |s, v, w, cx| {
                let query = v[0].trim();
                s.read_forge(
                    "forge.search",
                    json!({"query":query,"limit":40,"state":"all"}),
                    w,
                    cx,
                    |s, data, w, cx| {
                        let mut choices = vec![Choice::new(
                            "search",
                            "Search again…",
                            "",
                            Self::forge_search,
                        )];
                        for item in array(&data, "items") {
                            let kind = if item["kind"] == "issue" {
                                "circle-dot"
                            } else {
                                "git-pull-request"
                            };
                            let title = forge::request_name(item);
                            let heading = title.clone();
                            let detail =
                                format!("{}  ·  {}", text(item, "state"), text(item, "author"));
                            let labels = array(item, "labels")
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" · ");
                            let body = format!(
                                "{}\n\n{labels}\n\n{}",
                                text(item, "url"),
                                text(item, "body")
                            );
                            let data = item.clone();
                            choices.push(Choice::new(kind, title, detail, move |s, w, cx| {
                                s.reader(heading.clone(), body.clone(), link_actions(&data), w, cx);
                            }));
                        }
                        let header = if choices.len() == 1 {
                            if let Some(auth) =
                                data["authState"].as_str().filter(|v| *v != "authenticated")
                            {
                                s.fail(format!("Repository search unavailable · {auth}"));
                                return;
                            }
                            tr("No results")
                        } else {
                            "Issues and pull requests"
                        };
                        s.picker(header, choices, w, cx);
                    },
                );
                Ok(())
            },
        );
    }
}
