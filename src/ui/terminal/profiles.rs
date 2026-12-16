use super::*;

fn command_args(profile: &Value) -> String {
    shlex::try_join(array(profile, "args").iter().filter_map(Value::as_str)).unwrap_or_default()
}
fn parse_profile(profile: &Value, values: &[String]) -> Result<Value, String> {
    let [name, command, args] = values else {
        return Err("Incomplete terminal profile.".into());
    };
    if name.trim().is_empty() || command.trim().is_empty() {
        return Err("Enter a profile name and an executable.".into());
    }
    if command.contains(['\0', '\n', '\r']) || args.contains('\0') {
        return Err("Invalid executable or arguments.".into());
    }
    let args = shlex::split(args).ok_or("Close any open quotes in the arguments.")?;
    let mut next = profile.clone();
    next["name"] = json!(name.trim());
    next["command"] = json!(command.trim());
    next["args"] = json!(args);
    Ok(next)
}

impl Desktop {
    pub(in crate::ui) fn manage_terminal_profiles(&mut self, _: &mut Window, _: &mut Cx) {
        self.terminal_profiles(true);
    }
    pub(in crate::ui) fn launch_terminal_profile(&mut self, _: &mut Window, _: &mut Cx) {
        self.terminal_profiles(false);
    }
    fn terminal_profiles(&mut self, manage: bool) {
        let workspace = self.workspace.clone();
        let page = self.page;
        self.rpc("daemon.config.get", json!({}), move |s, d, w, cx| {
            if s.page != page || s.workspace != workspace || s.modal.is_some() {
                return;
            }
            let mut choices = Vec::new();
            if !manage {
                choices.push(Choice::new(
                    "terminal",
                    "Default shell",
                    s.cwd(),
                    Self::new_terminal,
                ));
            }
            for p in array(&d["config"], "terminalProfiles") {
                let profile = p.clone();
                let label = format!("{} {}", text(p, "command"), command_args(p));
                choices.push(Choice::new(
                    "terminal",
                    text(p, "name"),
                    label,
                    move |s, w, cx| {
                        if manage {
                            s.terminal_profile_menu(&profile, w, cx);
                        } else {
                            s.confirm_terminal(&profile, w, cx);
                        }
                    },
                ));
            }
            if s.supports("daemon.config.set") {
                choices.push(Choice::new(
                    "plus",
                    "New terminal profile",
                    "Save a command on this host",
                    |s, w, cx| s.terminal_profile_form(None, w, cx),
                ));
                if !manage {
                    choices.push(Choice::new(
                        "settings",
                        tr("Manage profiles"),
                        "",
                        Self::manage_terminal_profiles,
                    ));
                }
            }
            s.picker(
                if manage {
                    tr("Terminal profiles")
                } else {
                    tr("Open terminal with profile")
                },
                choices,
                w,
                cx,
            );
        });
    }
    fn confirm_terminal(&mut self, p: &Value, w: &mut Window, cx: &mut Cx) {
        let command = text(p, "command");
        let name = text(p, "name");
        let args = array(p, "args");
        let Ok(display) = shlex::try_join(
            std::iter::once(command.as_str()).chain(args.iter().filter_map(Value::as_str)),
        ) else {
            self.fail("Invalid terminal command.");
            return;
        };
        let params = json!({"command":command,"name":name,"args":args});
        let details = format!(
            "Run this command in {} on {}?\n\n{display}",
            self.cwd(),
            self.connection.host()
        );
        self.form(
            format!("Open {name}"),
            details,
            tr("Run"),
            vec![],
            w,
            cx,
            move |s, _, _, _| {
                s.create_terminal(params.clone());
                Ok(())
            },
        );
    }
    fn terminal_profile_menu(&mut self, profile: &Value, w: &mut Window, cx: &mut Cx) {
        let name = text(profile, "name");
        let edit = profile.clone();
        let delete = profile.clone();
        self.picker(
            name.clone(),
            vec![
                Choice::new("pencil", tr("Edit profile"), "", move |s, w, cx| {
                    s.terminal_profile_form(Some(edit.clone()), w, cx)
                }),
                Choice::new(
                    "trash",
                    "Delete profile",
                    "Existing terminals will keep running",
                    move |s, w, cx| {
                        let old = delete.clone();
                        s.confirm(
                            format!("Delete “{name}”?"),
                            "Remove this profile from the host.",
                            tr("Delete"),
                            w,
                            cx,
                            move |s, _, _| {
                                s.save_host_profile("terminalProfiles", Some(old.clone()), None);
                            },
                        );
                    },
                )
                .danger(),
            ],
            w,
            cx,
        );
    }
    fn terminal_profile_form(&mut self, old: Option<Value>, w: &mut Window, cx: &mut Cx) {
        let p = old
            .clone()
            .unwrap_or_else(|| json!({"id":uuid::Uuid::new_v4().to_string()}));
        self.form(
            "Terminal profile",
            "Enter the program separately from its arguments. Use quotes for arguments containing spaces.",
            tr("Save"),
            vec![Field::new(tr("Name"), "Login shell").value(text(&p, "name")), Field::new("Executable on host", "/bin/zsh").value(text(&p, "command")), Field::new(tr("Arguments"), "-l").value(command_args(&p))],
            w,
            cx,
            move |s, v, _, _| {
                let next = parse_profile(&p, v)?;
                s.save_host_profile("terminalProfiles", old.clone(), Some(next));
                Ok(())
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_and_arguments_roundtrip_without_shell_expansion() {
        let p = json!({"id":"profile","name":"name","command":"/a b","args":["-c","foo bar","$HOME","*",""]});
        let fields = ["name".into(), "/a b".into(), command_args(&p)];
        assert_eq!(parse_profile(&p, &fields).unwrap(), p);
        assert!(parse_profile(&p, &["name".into(), "/a".into(), "'unclosed".into()]).is_err());
    }
}
