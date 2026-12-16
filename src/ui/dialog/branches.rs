//! Search the repository belonging to the selected project, even when a
//! different workspace is open. Keep the search result separate from applying it.
use super::*;

type SelectBranch = Rc<dyn Fn(&mut Desktop, &str, &mut Window, &mut Cx)>;

pub(super) struct BranchSearch {
    pub(super) cwd: String,
    current: Option<String>,
    select: SelectBranch,
}

impl Desktop {
    pub(in crate::ui) fn branch_search(
        &mut self,
        title: &str,
        cwd: String,
        w: &mut Window,
        cx: &mut Cx,
        select: impl Fn(&mut Self, &str, &mut Window, &mut Cx) + 'static,
    ) {
        let current = self
            .workspace()
            .filter(|_| self.cwd() == cwd)
            .map(|ws| ws.branch().to_owned());
        let search = BranchSearch {
            cwd,
            current,
            select: Rc::new(select),
        };
        self.begin_picker(
            title.into(),
            Vec::new(),
            Some((Lookup::Branch(Rc::new(search)), "")),
            w,
            cx,
        );
    }
}

fn details(item: &Value) -> String {
    let mut parts = match (item["hasLocal"].as_bool(), item["hasRemote"].as_bool()) {
        (Some(true), Some(true)) => vec![format!("{} + origin", tr("Local"))],
        (Some(true), _) => vec![tr("Local").to_owned()],
        (_, Some(true)) => vec!["origin".to_owned()],
        _ => Vec::new(),
    };
    for (key, arrow) in [("localAhead", "↑"), ("localBehind", "↓")] {
        if let Some(count) = item[key].as_u64().filter(|n| *n > 0) {
            parts.push(format!("{arrow}{count}"));
        }
    }
    if let Some(date) = item["committerDate"]
        .as_i64()
        .and_then(|d| chrono::DateTime::from_timestamp(d, 0))
    {
        parts.push(
            date.with_timezone(&chrono::Local)
                .format("%Y-%m-%d")
                .to_string(),
        );
    }
    parts.join("  ·  ")
}

impl BranchSearch {
    pub(super) fn choices(&self, data: &Value, query: &str) -> Vec<Choice> {
        let mut rows = Vec::new();
        let mut exact = false;
        let metadata = array(data, "branchDetails");
        for (index, name) in array(data, "branches").iter().enumerate() {
            let Some(name) = name
                .as_str()
                .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
            else {
                continue;
            };
            let info = metadata
                .get(index)
                .filter(|item| item["name"] == name)
                .map(details)
                .unwrap_or_default();
            let select = self.select.clone();
            let branch = name.to_owned();
            let choice = Choice::new("git-branch", name, info, move |s, w, cx| {
                select(s, &branch, w, cx)
            })
            .selected(self.current.as_deref() == Some(name));
            if name == query {
                exact = true;
                rows.insert(0, choice);
            } else {
                rows.push(choice);
            }
        }
        // Even a complete name can fall outside the host's result limit
        // when many newer branches use it as a prefix.
        if !exact && !query.is_empty() && !query.chars().any(char::is_control) {
            let name = query.to_string();
            let select = self.select.clone();
            let cwd = self.cwd.clone();
            rows.push(Choice::new(
                "search",
                tr("Check exact branch name"),
                query,
                move |s, w, cx| {
                    if !s.supports("checkout.branch.validate") {
                        return select(s, &name, w, cx);
                    }
                    let token = s.progress(name.clone(), "Checking branch…", w, cx);
                    let select = select.clone();
                    let started = s.request(
                        "checkout.branch.validate",
                        json!({"cwd":cwd,"branchName":name}),
                        move |s, reply, w, cx| {
                            if !s.in_progress(token) {
                                return;
                            }
                            s.dismiss(w, cx);
                            match checked(reply) {
                                Ok(data) => {
                                    if let Some(branch) = data["resolvedRef"]
                                        .as_str()
                                        .filter(|v| data["exists"] == true && !v.is_empty())
                                    {
                                        select(s, branch, w, cx);
                                    } else {
                                        s.fail(tr("No branches found."));
                                    }
                                }
                                Err(e) => s.fail(e),
                            }
                        },
                    );
                    if !started {
                        s.dismiss(w, cx);
                    }
                },
            ));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_uses_selected_project_and_prioritizes_exact_matches() {
        let search = Rc::new(BranchSearch {
            cwd: "/project/b".into(),
            current: Some("topic".into()),
            select: Rc::new(|_, _, _, _| {}),
        });
        let data = json!({
            "branches":["topic/newer","topic","other"],
            "branchDetails":[
                {"name":"topic/newer","hasRemote":true,"hasLocal":false},
                {"name":"topic","hasRemote":true,"hasLocal":true,"localAhead":2,"localBehind":4}
            ]
        });
        let rows = search.choices(&data, "topic");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].title, "topic");
        assert!(rows[0].selected);
        assert!(rows[0].detail.contains("↑2") && rows[0].detail.contains("↓4"));
        assert_eq!(rows[1].detail, "origin");
        assert!(rows[2].detail.is_empty());
        let manual = search.choices(&Value::Null, "origin/main");
        assert_eq!(manual[0].detail, "origin/main");
        let (method, request) = Lookup::Branch(search).request("/project/a", "topic");
        assert_eq!(method, "checkout.branch.suggestions");
        assert_eq!(request["cwd"], "/project/b");
        assert_eq!(request["query"], "topic");
    }
}
