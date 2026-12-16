//! A GitHub channel draft contains public settings only. Key material enters
//! a request at the final confirmation step.
use super::*;
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};

const MAX_KEY: usize = 16 * 1024;
const INVALID_KEY: &str = "Select a PEM private key for your GitHub App, up to 16 KiB.";
const INVALID_APP: &str = "Check the GitHub App ID and installation settings.";
pub(super) struct PrivateKey(String);

impl PrivateKey {
    pub fn read(path: &Path) -> Result<Self, &'static str> {
        if !path.is_file() {
            return Err(INVALID_KEY);
        }
        let file = std::fs::File::open(path).map_err(|_| INVALID_KEY)?;
        let mut value = String::new();
        file.take(MAX_KEY as u64 + 1)
            .read_to_string(&mut value)
            .map_err(|_| INVALID_KEY)?;
        Self::parse(value)
    }

    // Check the envelope locally. The host verifies the actual key and
    // that one installation covers all repositories.
    pub fn parse(value: String) -> Result<Self, &'static str> {
        if value.len() <= MAX_KEY {
            for kind in ["RSA PRIVATE KEY", "PRIVATE KEY"] {
                if let Some(key) = value
                    .trim()
                    .strip_prefix(&format!("-----BEGIN {kind}-----"))
                    .and_then(|body| body.strip_suffix(&format!("-----END {kind}-----")))
                    && key.starts_with(['\r', '\n'])
                    && key.ends_with('\n')
                    && !key.trim().is_empty()
                    && key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"+/=\r\n".contains(&b))
                {
                    return Ok(Self(value));
                }
            }
        }
        Err(INVALID_KEY)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Binding {
    pub full_name: String,
    pub project_id: String,
    pub allowed_senders: Vec<String>,
}

fn part(s: &str) -> bool {
    !s.is_empty()
        && !matches!(s, "." | "..")
        && s.len() <= 100
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn login(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn numeric(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
}

pub(super) fn mention(value: &str) -> String {
    let value = value.trim();
    let value = value.strip_prefix('@').unwrap_or(value);
    if value.to_ascii_lowercase().ends_with("[bot]") {
        value[..value.len() - 5].to_string()
    } else {
        value.to_string()
    }
}

impl Binding {
    pub fn new(project_id: &str, full_name: &str, senders: &str) -> Result<Self, &'static str> {
        let row = Self {
            full_name: full_name.trim().into(),
            project_id: project_id.into(),
            allowed_senders: senders
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
        };
        row.check()?;
        Ok(row)
    }
    fn check(&self) -> Result<(), &'static str> {
        if !self
            .full_name
            .split_once('/')
            .is_some_and(|(a, b)| part(a) && part(b))
        {
            return Err("Use a GitHub repository name such as owner/repository.");
        }
        if self.project_id.trim().is_empty() || self.project_id.chars().any(char::is_control) {
            return Err("Choose a project on this host.");
        }
        if !(1..=256).contains(&self.allowed_senders.len())
            || !self.allowed_senders.iter().all(|s| login(s))
        {
            return Err("List 1 to 256 GitHub usernames, separated by commas or spaces.");
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct GithubDraft {
    pub scope: Setup,
    pub id: Uuid,
    pub previous: Option<Value>,
    pub enabled: bool,
    pub app: String,
    pub install: String,
    pub mention: String,
    pub reference: String,
    pub chinese: bool,
    pub bindings: Vec<Binding>,
}

impl GithubDraft {
    pub fn new(scope: Setup, current: Option<(Uuid, &Value, bool)>) -> Result<Self, &'static str> {
        let (id, config, enabled) = current.unwrap_or_else(|| (Uuid::new_v4(), &Value::Null, true));
        let bindings = if current.is_some() {
            serde_json::from_value(config["repositories"].clone())
                .map_err(|_| "Reload GitHub settings on this host.")?
        } else {
            Vec::new()
        };
        Ok(Self {
            scope,
            id,
            enabled,
            previous: current.map(|(_, v, _)| v.clone()),
            app: text(config, "appId"),
            install: text(config, "installationId"),
            mention: text(config, "mention"),
            reference: text(config, "privateKeyRef"),
            chinese: config["statusLanguage"] == "zh-cn",
            bindings,
        })
    }
    pub fn modern(&self) -> bool {
        self.scope.method == CONFIGURE
    }
    pub fn editing(&self) -> bool {
        self.previous.is_some()
    }
    pub fn check_app(&self) -> Result<(), String> {
        if !self.mention.is_empty() && !login(&self.mention) {
            return Err("Enter the app’s GitHub mention without spaces.".into());
        }
        if self.modern() {
            let valid = self.app.len() <= 128
                && self.app.bytes().any(|b| b.is_ascii_alphabetic())
                && self
                    .app
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
            if !valid && !(self.editing() && numeric(&self.app)) {
                return Err("Enter the client ID from the GitHub App settings.".into());
            }
            if self.editing() && self.mention.is_empty() {
                return Err("Enter the existing app’s GitHub mention.".into());
            }
        } else {
            if !numeric(&self.app) || !numeric(&self.install) || self.mention.is_empty() {
                return Err(INVALID_APP.into());
            }
            if !self
                .previous
                .as_ref()
                .is_some_and(|p| p["privateKeyRef"] == self.reference)
            {
                channels::credential_reference(&self.reference)?;
            }
        }
        Ok(())
    }
    pub fn add(&mut self, row: Binding, replace: Option<usize>) -> Result<(), &'static str> {
        row.check()?;
        if self.bindings.iter().enumerate().any(|(n, other)| {
            Some(n) != replace && row.full_name.eq_ignore_ascii_case(&other.full_name)
        }) {
            return Err("This repository is already listed.");
        }
        if let Some(i) = replace {
            *self
                .bindings
                .get_mut(i)
                .ok_or("Reload the repository list.")? = row;
        } else if self.bindings.len() < 100 {
            self.bindings.push(row)
        } else {
            return Err("Each channel supports up to 100 repositories.");
        }
        Ok(())
    }
    pub fn check(&self, exists: impl Fn(&str) -> bool) -> Result<(), String> {
        self.check_app()?;
        if !(1..=100).contains(&self.bindings.len()) {
            return Err("Select at least one repository and at most 100.".into());
        }
        let mut seen = BTreeSet::new();
        for row in &self.bindings {
            row.check()?;
            if !seen.insert(row.full_name.to_ascii_lowercase()) {
                return Err("Check for duplicate repositories.".into());
            }
            if !exists(&row.project_id) {
                return Err(
                    "A project is no longer on this host. Choose a different project.".into(),
                );
            }
        }
        Ok(())
    }
    pub fn matches_current(&self, data: &Value) -> bool {
        let id = self.id.to_string();
        array(data, "channels").iter().any(|row| {
            row["id"] == id
                && row["deleted"] != true
                && row["enabled"] == self.enabled
                && self.previous.as_ref() == Some(&row["config"])
        })
    }
    pub fn params(&self, key: Option<PrivateKey>) -> Result<Value, &'static str> {
        let mut request =
            json!({"workspaceId":self.scope.workspace,"channelId":self.id,"enabled":self.enabled});
        let mut settings = json!({"repositories":self.bindings});
        if self.chinese {
            settings["statusLanguage"] = json!("zh-cn")
        }
        if !self.mention.is_empty() {
            settings["mention"] = json!(self.mention)
        }
        if self.modern() {
            request["clientId"] = json!(self.app);
            request["editing"] = json!(self.editing());
            if let Some(key) = key {
                request["privateKey"] = Value::String(key.0)
            } else if !self.editing() {
                return Err(INVALID_KEY);
            }
            request
                .as_object_mut()
                .unwrap()
                .append(settings.as_object_mut().unwrap());
        } else {
            if key.is_some() {
                return Err(INVALID_APP);
            }
            settings["kind"] = json!("github");
            settings["appId"] = json!(self.app);
            settings["installationId"] = json!(self.install);
            settings["privateKeyRef"] = json!(self.reference);
            settings["webhookSecretRef"] = match &self.previous {
                Some(config) => config["webhookSecretRef"].clone(),
                None => json!(format!(
                    "env:AIT_SERVER_CREDENTIAL_STORED_{}",
                    self.id.simple().to_string().to_ascii_uppercase()
                )),
            };
            request["config"] = settings
        }
        Ok(request)
    }
}
