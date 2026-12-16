//! Client commands share a namespace with provider builtins, extensions and
//! skills. A fresh catalog decides where an invocation should go.
use super::{Value, array, text};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shortcut {
    Archive,
    Clear,
    Aside,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CommandOwner {
    Client,
    Provider,
    Ambiguous,
    Unknown,
}

impl Shortcut {
    pub const ALL: [Self; 3] = [Self::Aside, Self::Clear, Self::Archive];

    pub fn names(self) -> &'static [&'static str] {
        match self {
            Self::Archive => &["exit", "quit", "q"],
            Self::Clear => &["clear", "new"],
            Self::Aside => &["btw"],
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Self::Archive => "Archive this agent",
            Self::Clear => "Archive and open a fresh draft",
            Self::Aside => "Ask a side question or see side conversations",
        }
    }

    pub fn parse(raw: &str, files: bool) -> Option<(Self, &str)> {
        let name = raw.trim().strip_prefix('/')?;
        if let Some(rest) = name.strip_prefix("btw")
            && (rest.is_empty() || rest.starts_with(':') || rest.starts_with(char::is_whitespace))
        {
            return Some((Self::Aside, "btw"));
        }
        if files {
            return None;
        }
        Self::ALL
            .into_iter()
            .find(|k| k.names().contains(&name))
            .map(|k| (k, name))
    }
    pub fn question(raw: &str) -> &str {
        raw.trim()
            .strip_prefix("/btw")
            .unwrap_or_default()
            .trim_start_matches(|c: char| c == ':' || c.is_whitespace())
    }

    pub fn owner(self, name: &str, catalog: &Value) -> CommandOwner {
        use CommandOwner::*;
        if catalog["ownershipApplicable"] == false {
            return Client;
        }
        if catalog["ownershipApplicable"] != true
            || catalog["ownershipComplete"] != true
            || !catalog["commands"].is_array()
        {
            return Unknown;
        }
        let mut builtin = false;
        let mut extension = false;
        let mut native = false;
        for c in array(catalog, "commands") {
            let normalized = |s: &str| {
                s.trim_start_matches('/')
                    .trim_end_matches(':')
                    .eq_ignore_ascii_case(name)
            };
            let canonical = text(c, "name");
            if !normalized(&canonical)
                && !array(c, "aliases")
                    .iter()
                    .any(|v| v.as_str().is_some_and(normalized))
            {
                continue;
            }
            match c["source"].as_str() {
                Some("builtin") => {
                    builtin = true;
                    native |= self == Self::Aside
                        || c["menuVisible"] != false
                        || !self
                            .names()
                            .iter()
                            .any(|s| s.eq_ignore_ascii_case(&canonical));
                }
                Some(
                    "extension" | "skill" | "custom" | "file" | "project" | "template" | "prompt",
                ) => extension = true,
                _ if self == Self::Aside => return Ambiguous,
                _ => extension = true,
            }
        }
        if builtin && extension {
            Ambiguous
        } else if native || extension {
            Provider
        } else {
            Client
        }
    }
}

pub fn visible_commands(data: &Value) -> Vec<&Value> {
    let mut names = std::collections::BTreeMap::<String, usize>::new();
    let mut visible: Vec<&Value> = Vec::new();
    for c in array(data, "commands")
        .iter()
        .filter(|c| c["menuVisible"] != false)
    {
        let name = text(c, "name").to_lowercase();
        if name.is_empty() {
            continue;
        }
        if let Some(&index) = names.get(&name) {
            if visible[index]["source"] == "builtin" && c["source"] != "builtin" {
                visible[index] = c;
            }
        } else {
            names.insert(name, visible.len());
            visible.push(c);
        }
    }
    visible
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_complete_standalone_commands_are_candidates() {
        for input in [
            "/q args",
            "/btw/src",
            "/btwhatever",
            "/quit/",
            "/CLEAR",
            "before /exit",
        ] {
            assert_eq!(Shortcut::parse(input, false), None);
        }
        assert_eq!(Shortcut::parse("/clear", true), None);
        assert_eq!(
            Shortcut::parse(" /new ", false),
            Some((Shortcut::Clear, "new"))
        );
        assert_eq!(
            Shortcut::parse("/btw: 確認", true),
            Some((Shortcut::Aside, "btw"))
        );
        assert_eq!(Shortcut::question("/btw: 確認"), "確認");
    }
    #[test]
    fn ownership_never_turns_a_provider_alias_into_an_archive() {
        use CommandOwner::*;
        let mut data = json!({"ownershipApplicable":true,"ownershipComplete":true,"commands":[
            {"name":"exit","aliases":["Q:"],"source":"builtin","menuVisible":false},
            {"name":"another","aliases":["exit"],"source":"project"},
            {"name":"btw","source":"builtin","menuVisible":false},
            {"name":"clear","source":"builtin"},{"name":"Clear","source":"custom"}
        ]});
        assert_eq!(Shortcut::Archive.owner("q", &data), Client);
        assert_eq!(Shortcut::Archive.owner("exit", &data), Ambiguous);
        assert_eq!(Shortcut::Aside.owner("btw", &data), Provider);
        assert_eq!(Shortcut::Clear.owner("clear", &data), Ambiguous);
        let visible = visible_commands(&data);
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[1]["source"], "custom");
        data["ownershipComplete"] = json!(false);
        assert_eq!(Shortcut::Archive.owner("q", &data), Unknown);
        data["ownershipApplicable"] = json!(false);
        assert_eq!(Shortcut::Archive.owner("q", &data), Client);
    }
}
