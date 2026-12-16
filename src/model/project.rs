//! Edits to a project's ait.json start from the complete versioned document.
//! Unknown keys, nested options and unchanged command lists must survive.
use super::*;

const METADATA_KEYS: [&str; 3] = ["branchName", "commitMessage", "pullRequest"];

pub struct ProjectConfig {
    pub root: String,
    pub raw: Value,
    pub revision: Value,
}

pub fn config_error(response: &Value) -> String {
    match response["error"]["code"].as_str() {
        Some("project_not_found") => "The project is no longer registered on this host.",
        Some("invalid_project_config") => {
            "The host cannot parse ait.json. Open the file to correct it."
        }
        Some("stale_project_config") => {
            "Another editor changed ait.json. Your changes were not written."
        }
        Some("write_failed") => "The host could not write ait.json. Check the file permissions.",
        _ => "The host could not access the project settings.",
    }
    .into()
}

fn set_optional(object: &mut Value, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        if !object.is_object() {
            *object = json!({});
        }
        object[key] = value;
    } else if let Some(map) = object.as_object_mut() {
        map.remove(key);
    }
}

fn remove_empty(object: &mut Value, key: &str) {
    if object[key].is_null() || object[key].as_object().is_some_and(|m| m.is_empty()) {
        set_optional(object, key, None);
    }
}
fn command_text(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.into();
    }
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}
fn update_command(object: &mut Value, key: &str, text: &str) {
    let old = &object[key];
    if command_text(old) == text {
        return;
    }
    let command = if text.trim().is_empty() {
        None
    } else if old.is_array() || (!old.is_string() && text.contains('\n')) {
        Some(json!(
            text.lines()
                .filter(|l| !l.trim().is_empty())
                .collect::<Vec<_>>()
        ))
    } else {
        Some(json!(text))
    };
    set_optional(object, key, command);
}

impl ProjectConfig {
    pub fn read(response: &Value) -> Result<Self, String> {
        if response["ok"] != true {
            return Err(config_error(response));
        }
        let root = text(response, "repoRoot");
        let raw = &response["config"];
        let revision = response["revision"].clone();
        if root.is_empty()
            || !((raw.is_null() && revision.is_null()) || (raw.is_object() && revision.is_object()))
        {
            return Err("Invalid project settings or revision.".into());
        }
        Ok(Self {
            root,
            revision,
            raw: if raw.is_null() {
                json!({})
            } else {
                raw.clone()
            },
        })
    }
    pub fn write(&self, updated: &Value) -> Value {
        json!({"repoRoot":self.root,"config":updated,"expectedRevision":self.revision})
    }

    pub fn lifecycle(&self) -> [String; 2] {
        ["setup", "teardown"].map(|key| command_text(&self.raw["worktree"][key]))
    }
    pub fn change_lifecycle(&self, setup: &str, teardown: &str) -> Value {
        let mut raw = self.raw.clone();
        for (key, text) in [("setup", setup), ("teardown", teardown)] {
            update_command(&mut raw["worktree"], key, text);
        }
        remove_empty(&mut raw, "worktree");
        raw
    }
    pub fn metadata(&self) -> [String; 3] {
        METADATA_KEYS.map(|key| text(&self.raw["metadataGeneration"][key], "instructions"))
    }
    pub fn change_metadata(&self, instructions: &[String]) -> Value {
        let mut raw = self.raw.clone();
        let previous = self.metadata();
        for ((key, old), new) in METADATA_KEYS.into_iter().zip(previous).zip(instructions) {
            if old == *new {
                continue;
            }
            if !raw["metadataGeneration"].is_object() {
                raw["metadataGeneration"] = json!({});
            }
            let base = &mut raw["metadataGeneration"];
            set_optional(
                &mut base[key],
                "instructions",
                (!new.trim().is_empty()).then(|| json!(new)),
            );
            remove_empty(base, key);
        }
        remove_empty(&mut raw, "metadataGeneration");
        raw
    }
    pub fn script(&self, name: &str) -> [String; 3] {
        let item = &self.raw["scripts"][name];
        let port = match &item["port"] {
            Value::String(value) => value.clone(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        };
        [command_text(&item["command"]), text(item, "type"), port]
    }
    pub fn edit_script(&self, original: Option<&str>, fields: &[String]) -> Result<Value, String> {
        let [name, command, kind, port] = fields else {
            return Err("Missing script details.".into());
        };
        let name = name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err("Give the script a name.".into());
        }
        if command.trim().is_empty() {
            return Err("Enter the command to run.".into());
        }
        let mut raw = self.raw.clone();
        if raw["scripts"].is_null() {
            raw["scripts"] = json!({});
        }
        let scripts = raw["scripts"]
            .as_object_mut()
            .ok_or("Invalid scripts section.")?;
        if scripts
            .keys()
            .any(|other| other.trim() == name && Some(other.as_str()) != original)
        {
            return Err("There is already a script with this name.".into());
        }
        let mut entry = original
            .and_then(|key| scripts.remove(key))
            .unwrap_or_else(|| json!({}));
        let [_, old_kind, old_port] = self.script(original.unwrap_or_default());
        update_command(&mut entry, "command", command);
        if kind != &old_kind {
            set_optional(
                &mut entry,
                "type",
                (!kind.trim().is_empty()).then(|| json!(kind.trim())),
            );
        }
        if port != &old_port {
            let port = port.trim();
            let value = if port.is_empty() {
                None
            } else if port.bytes().all(|b| b.is_ascii_digit()) {
                let number = port
                    .parse::<u16>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("Enter a port from 1 to 65535.")?;
                Some(json!(number))
            } else {
                Some(json!(port))
            };
            set_optional(&mut entry, "port", value);
        }
        scripts.insert(name.into(), entry);
        Ok(raw)
    }
    pub fn remove_script(&self, name: &str) -> Value {
        let mut raw = self.raw.clone();
        set_optional(&mut raw["scripts"], name, None);
        remove_empty(&mut raw, "scripts");
        raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> ProjectConfig {
        ProjectConfig::read(&json!({"ok":true,"repoRoot":"/work","revision":{"mtimeMs":1.25,"size":42},
            "config":{
                "unknown":{"version":2},
                "scripts":{"dev":{"command":["echo first\necho second","echo third"],"color":"red","port":"3000"},"release":{"command":"package"}},
                "metadataGeneration":{"branchName":{"instructions":"short","extra":true}},
                "worktree":{"teardown":"printf done","servicePorts":{"range":"5000-5100"}}
            }})).unwrap()
    }
    #[test]
    fn preserves_unknown_keys_and_checked_revision() {
        let c = config();
        let mut changes = c.metadata();
        changes[0].clear();
        changes[1] = "Two sentences".into();
        let written = c.write(&c.change_metadata(&changes));
        assert_eq!(written["expectedRevision"], c.revision);
        let updated = &written["config"];
        assert_eq!(
            updated["metadataGeneration"]["branchName"],
            json!({"extra":true})
        );
        assert_eq!(
            updated["metadataGeneration"]["commitMessage"]["instructions"],
            "Two sentences"
        );
        for key in ["unknown", "worktree", "scripts"] {
            assert_eq!(updated[key], c.raw[key]);
        }
        let next = c.change_lifecycle("build\ntest", "");
        assert_eq!(next["worktree"]["setup"], json!(["build", "test"]));
        assert!(next["worktree"].get("teardown").is_none());
        assert_eq!(
            next["worktree"]["servicePorts"],
            c.raw["worktree"]["servicePorts"]
        );
    }
    #[test]
    fn rename_preserves_original_commands_and_checks_for_collisions() {
        let c = config();
        let mut edits = vec!["test".into()];
        edits.extend(c.script("dev"));
        let changed = c.edit_script(Some("dev"), &edits).unwrap();
        assert_eq!(changed["scripts"]["test"], c.raw["scripts"]["dev"]);
        assert!(changed["scripts"].get("dev").is_none());
        edits[0] = " release ".into();
        assert!(c.edit_script(Some("dev"), &edits).is_err());
        assert_eq!(
            c.remove_script("dev")["scripts"],
            json!({"release":{"command":"package"}})
        );
    }
    #[test]
    fn missing_file_uses_null_revision() {
        let c = ProjectConfig::read(
            &json!({"ok":true,"repoRoot":"/work","revision":null,"config":null}),
        )
        .unwrap();
        let updated = c
            .edit_script(
                None,
                &["build", "build", "task", "4200"].map(str::to_string),
            )
            .unwrap();
        assert_eq!(updated["scripts"]["build"]["port"], 4200);
        assert!(c.write(&updated)["expectedRevision"].is_null());
        assert!(
            ProjectConfig::read(&json!({"ok":true,"repoRoot":"/work","config":{},"revision":null}))
                .is_err()
        );
    }
}
