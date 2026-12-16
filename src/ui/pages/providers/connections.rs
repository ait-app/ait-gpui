//! AIT Agent model providers are stored on the host. Only read the public
//! connection fields. Keep the key in a masked input until the endpoint is
//! fixed, then in the test / save flow, never in the settings model.
use super::*;
use uuid::Uuid;

const METHOD: &str = "provider.connection";
const PROVIDER: &str = "ait-agent";

#[derive(Clone, Copy)]
struct Api {
    id: &'static str,
    name: &'static str,
    url: &'static str,
    requires_models: bool,
}

const APIS: &[Api] = &[
    Api {
        id: "openai-completions",
        name: "OpenAI · Chat Completions",
        url: "https://api.openai.com/v1",
        requires_models: false,
    },
    Api {
        id: "openai-responses",
        name: "OpenAI · Responses",
        url: "https://api.openai.com/v1",
        requires_models: false,
    },
    Api {
        id: "deepseek",
        name: "DeepSeek",
        url: "https://api.deepseek.com",
        requires_models: false,
    },
    Api {
        id: "anthropic-messages",
        name: "Anthropic · Messages",
        url: "https://api.anthropic.com",
        requires_models: false,
    },
    Api {
        id: "azure-openai-responses",
        name: "Azure OpenAI · Responses",
        url: "",
        requires_models: true,
    },
    Api {
        id: "google-generative-ai",
        name: "Google Gemini",
        url: "https://generativelanguage.googleapis.com/v1beta",
        requires_models: false,
    },
    Api {
        id: "google-vertex",
        name: "Vertex AI · Express",
        url: "https://aiplatform.googleapis.com/v1",
        requires_models: true,
    },
    Api {
        id: "bedrock-converse-stream",
        name: "Amazon Bedrock · ConverseStream",
        url: "https://bedrock-runtime.us-east-1.amazonaws.com",
        requires_models: true,
    },
];

#[derive(Clone)]
struct ConnectionForm {
    api: Api,
    name: String,
    base: String,
    models: Vec<String>,
}

fn field(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

fn endpoint(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    let local = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(domain)) => domain == "localhost",
        None => return false,
    };
    field(raw, 2048)
        && !raw.contains(['\\', ' '])
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && (url.scheme() == "https" || (url.scheme() == "http" && local))
}

impl ConnectionForm {
    fn parse(api: Api, values: &[String], other_names: &[String]) -> Result<Self, String> {
        let [name, base, model] = values else {
            return Err("Missing provider fields.".into());
        };
        let name = name.trim();
        let base = base.trim();
        if !field(name, 128) || other_names.contains(&name.to_lowercase()) {
            return Err(tr("Use a unique provider name.").into());
        }
        if !endpoint(base) {
            return Err("Use HTTPS or a loopback URL on the host. Leave out credentials, query parameters and fragments.".into());
        }
        let models = model
            .split([',', '，', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect::<Vec<_>>();
        if api.requires_models && models.is_empty() {
            return Err("Enter the model IDs or deployment names.".into());
        }
        let mut seen = BTreeSet::new();
        for model in &models {
            let google = matches!(api.id, "google-vertex" | "google-generative-ai");
            if !field(model, 512)
                || !seen.insert(model)
                || seen.len() > 4096
                || (google
                    && !model.split('/').all(|part| {
                        !matches!(part, "" | "." | "..")
                            && part
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"._-@".contains(&b))
                    }))
            {
                return Err("Check the model IDs and remove duplicates.".into());
            }
        }
        Ok(Self {
            api,
            name: name.to_owned(),
            base: base.to_owned(),
            models,
        })
    }

    fn payload(&self, key: &str) -> Result<Value, String> {
        let key = key.trim();
        if !field(key, 8192)
            || !key.is_ascii()
            || self
                .models
                .iter()
                .chain([&self.name, &self.base])
                .any(|v| v == key || (key.len() >= 8 && v.contains(key)))
        {
            return Err("Enter the API key only in the masked field.".into());
        }
        let mut data = json!({"name":self.name,"baseUrl":self.base,"api":self.api.id,"apiKey":key});
        if let Some((first, more)) = self.models.split_first() {
            data["model"] = json!(first);
            if !more.is_empty() {
                data["additionalModels"] = json!(more);
            }
        }
        Ok(data)
    }
}

#[derive(Clone)]
struct Saved {
    id: Uuid,
    config: ConnectionForm,
    available: Vec<String>,
}

impl Saved {
    fn parse(data: &Value) -> Option<Self> {
        let api = data.get("api").map_or(Some(APIS[0].id), Value::as_str)?;
        let api = APIS.iter().copied().find(|item| item.id == api)?;
        let name = data["name"].as_str()?;
        let base = data["baseUrl"].as_str()?;
        if !field(name, 128) || !endpoint(base) {
            return None;
        }
        let mut available = array(data, "models")
            .iter()
            .filter_map(Value::as_str)
            .filter(|v| field(v, 512))
            .map(String::from)
            .collect::<Vec<_>>();
        if available.is_empty()
            && let Some(first) = data["model"].as_str().filter(|v| field(v, 512))
        {
            available.push(first.to_owned());
            available.extend(
                array(data, "additionalModels")
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|v| field(v, 512))
                    .map(String::from),
            );
        }
        let models = if data["manual"] == true || api.requires_models {
            available.clone()
        } else {
            vec![]
        };
        Some(Self {
            id: Uuid::parse_str(data["id"].as_str()?).ok()?,
            config: ConnectionForm {
                api,
                name: name.into(),
                base: base.into(),
                models,
            },
            available,
        })
    }
}

impl Desktop {
    pub(in crate::ui) fn model_connections(&mut self, w: &mut Window, cx: &mut Cx) {
        self.model_request(
            self.host_id().to_owned(),
            json!({"type":"list"}),
            w,
            cx,
            Self::connection_list,
        );
    }

    fn model_request(
        &mut self,
        host: String,
        action: Value,
        w: &mut Window,
        cx: &mut Cx,
        done: impl FnOnce(&mut Self, Value, &mut Window, &mut Cx) + 'static,
    ) {
        if !self.supports(METHOD)
            || self.scope() != Scope::Owner
            || host != self.host_id()
            || host.is_empty()
            || !protected(&self.connection.target)
        {
            self.fail("Use a local host, SSH, WSS or a private online host to manage API keys.");
            return;
        }
        let write = matches!(action["type"].as_str(), Some("save" | "refresh" | "delete"));
        let body = if write {
            "The host is updating model providers. Closing this window leaves the request running."
        } else {
            tr("Loading…")
        };
        let token = self.progress(tr("Model providers").into(), body, w, cx);
        // An endpoint may repeat request values inside a failure message.
        // No raw provider response or diagnostic belongs in a toast here.
        if !self.request(
            METHOD,
            json!({"provider":PROVIDER,"action":action}),
            move |s, reply, w, cx| {
                if s.host_id() != host || s.scope() != Scope::Owner {
                    return;
                }
                let ok = checked(reply)
                    .ok()
                    .filter(|v| v["provider"] == PROVIDER && v["connections"].is_array());
                if write && ok.is_some() {
                    s.refresh_provider(PROVIDER);
                }
                if !s.in_progress(token) {
                    return;
                }
                s.dismiss(w, cx);
                if let Some(data) = ok {
                    done(s, data, w, cx);
                } else {
                    s.fail(tr(
                        "Connection failed. Check the URL, model ID and key, or reopen settings.",
                    ));
                }
            },
        ) {
            self.dismiss(w, cx);
        }
    }

    fn connection_list(&mut self, reply: Value, w: &mut Window, cx: &mut Cx) {
        let rows = array(&reply, "connections");
        let names = Rc::new(
            rows.iter()
                .filter_map(|row| row["name"].as_str().map(str::to_lowercase))
                .collect::<Vec<_>>(),
        );
        let mut choices = Vec::new();
        for row in rows {
            let Some(saved) = Saved::parse(row) else {
                self.fail("Some saved connections need a newer client.");
                continue;
            };
            let names = names.clone();
            choices.push(Choice::new(
                "cpu",
                saved.config.name.clone(),
                format!(
                    "{} · {} models",
                    saved.config.api.name,
                    saved.available.len()
                ),
                move |s, w, cx| s.connection_actions(saved.clone(), names.clone(), w, cx),
            ));
        }
        if rows.len() < 64 {
            choices.push(Choice::new(
                "plus",
                tr("Add model provider"),
                "AIT Agent",
                move |s, w, cx| {
                    s.connection_type(None, names.clone(), w, cx);
                },
            ));
        }
        self.picker(tr("Model providers"), choices, w, cx);
    }

    fn connection_actions(
        &mut self,
        saved: Saved,
        names: Rc<Vec<String>>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let id = saved.id;
        let name = &saved.config.name;
        let host = self.host_id().to_owned();
        let original = saved.clone();
        let models = saved.available.join("\n");
        let mut options = vec![
            Choice::new(
                "pencil",
                tr("Edit connection"),
                &saved.config.base,
                move |s, w, cx| s.connection_type(Some(original.clone()), names.clone(), w, cx),
            ),
            Choice::new(
                "boxes",
                tr("Models"),
                format!("{} models", saved.available.len()),
                move |s, w, cx| s.reader(tr("Models"), models.clone(), vec![], w, cx),
            ),
        ];
        if !saved.config.api.requires_models {
            let host = host.clone();
            options.push(Choice::new(
                "refresh-cw",
                tr("Refresh models"),
                "Keep manually entered models",
                move |s, w, cx| {
                    s.model_request(
                        host.clone(),
                        json!({"type":"refresh","id":id}),
                        w,
                        cx,
                        Self::connection_list,
                    );
                },
            ));
        }
        let title = format!("Remove {name}?");
        options.push(
            Choice::new("trash", tr("Remove connection"), "", move |s, w, cx| {
                let host = host.clone();
                s.confirm(
                    &title,
                    tr("Sessions using this connection will need another model."),
                    tr("Remove"),
                    w,
                    cx,
                    move |s, w, cx| {
                        s.model_request(
                            host.clone(),
                            json!({"type":"delete","id":id}),
                            w,
                            cx,
                            Self::connection_list,
                        );
                    },
                );
            })
            .danger(),
        );
        self.picker(name, options, w, cx);
    }

    fn connection_type(
        &mut self,
        original: Option<Saved>,
        names: Rc<Vec<String>>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let options = APIS
            .iter()
            .copied()
            .map(|api| {
                let names = names.clone();
                let previous = original.clone();
                let selected = previous.as_ref().is_some_and(|v| v.config.api.id == api.id);
                Choice::new(
                    "cpu",
                    api.name,
                    if api.requires_models {
                        tr("Enter model ID manually")
                    } else {
                        tr("Fetch models automatically")
                    },
                    move |s, w, cx| {
                        s.connection_fields(api, previous.clone(), names.clone(), w, cx);
                    },
                )
                .selected(selected)
            })
            .collect();
        self.picker(tr("Provider type"), options, w, cx);
    }

    fn connection_fields(
        &mut self,
        api: Api,
        original: Option<Saved>,
        names: Rc<Vec<String>>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let existing = original.as_ref().map(|v| &v.config);
        let name = existing.map_or("", |v| v.name.as_str());
        let id = original.as_ref().map(|v| v.id);
        let same = existing.filter(|v| v.api.id == api.id);
        let url = same.map_or(api.url, |v| v.base.as_str());
        let models = same.map_or_else(String::new, |v| v.models.join(", "));
        let others = names
            .iter()
            .filter(|n| **n != name.to_lowercase())
            .cloned()
            .collect::<Vec<_>>();
        let hint = if api.requires_models {
            "Enter the model IDs or deployment names, separated by commas."
        } else {
            "Leave the model list blank for automatic discovery or enter IDs separated by commas."
        };
        let model_label = if api.id == "azure-openai-responses" {
            tr("Deployment name")
        } else {
            tr("Model ID")
        };
        let host = self.host_id().to_owned();
        self.form(
            api.name,
            hint,
            tr("Continue"),
            vec![
                Field::new(tr("Provider name"), tr("Provider name")).value(name),
                Field::new(tr("Base URL"), "https://…").value(url),
                Field::new(model_label, model_label).value(models),
            ],
            w,
            cx,
            move |s, values, w, cx| {
                let form = ConnectionForm::parse(api, values, &others)?;
                s.connection_key(host.clone(), form, id, w, cx);
                Ok(())
            },
        );
    }

    fn connection_key(
        &mut self,
        host: String,
        form: ConnectionForm,
        id: Option<Uuid>,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if host != self.host_id() || !protected(&self.connection.target) || !self.supports(METHOD) {
            return;
        }
        let notice = if form.models.is_empty() {
            tr("Testing and saving fetch the available models without sending a chat message.")
        } else {
            tr("Testing a manual model sends a short chat request that may incur a charge.")
        };
        let destination = format!("{} · {}\n{}", form.name, form.api.name, form.base);
        let title = tr("Test connection");
        self.form(
            title,
            format!("{destination}\n\n{notice}"),
            title,
            vec![Field::new(tr("API key"), tr("API key")).secret()],
            w,
            cx,
            move |s, values, w, cx| {
                let data = form.payload(&values[0])?;
                let destination = destination.clone();
                let host = host.clone();
                let mut save = json!({"type":"save","connection":data});
                if let Some(id) = id {
                    save["replaceId"] = json!(id);
                }
                s.model_request(
                    host.clone(),
                    json!({"type":"test","connection":data}),
                    w,
                    cx,
                    move |s, _, w, cx| {
                        let mut body = format!(
                            "{}\n\n{destination}\n\n{}",
                            tr("Connection successful"),
                            tr("The host stores the key in a private, unencrypted file.")
                        );
                        if id.is_some() {
                            body.push_str("\n\n");
                            body.push_str(tr(
                                "Sessions using this connection will need another model.",
                            ));
                        }
                        s.form(
                            tr("Model providers"),
                            body,
                            tr("Save"),
                            vec![],
                            w,
                            cx,
                            move |s, _, w, cx| {
                                s.model_request(
                                    host.clone(),
                                    save.clone(),
                                    w,
                                    cx,
                                    Self::connection_list,
                                );
                                Ok(())
                            },
                        )
                    },
                );
                Ok(())
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_endpoints_accept_https_and_loopback_only() {
        for url in [
            "http://localhost:1234/v1",
            "http://127.0.0.1:8222",
            "http://[::1]:7388/v1",
            "https://example.org/v1",
        ] {
            assert!(endpoint(url));
        }
        for url in [
            "https://u:p@foo.example/v1",
            "https://host?key=leak",
            "https://host#fragment",
            "http://localhost.example",
            "http://10.0.0.2",
            "ws://localhost",
            "https://bad example.com",
        ] {
            assert!(!endpoint(url));
        }
    }

    #[test]
    fn all_model_types_check_manual_models_and_keys_before_transport() {
        for api in APIS {
            let mut values = [
                "Work".into(),
                "https://example.org/v1".into(),
                String::new(),
            ];
            assert_eq!(
                ConnectionForm::parse(*api, &values, &[]).is_err(),
                api.requires_models
            );
            values[2] = "a， b".into();
            assert!(ConnectionForm::parse(*api, &values, &["work".into()]).is_err());
            let item = ConnectionForm::parse(*api, &values, &[]).unwrap();
            let payload = item.payload("offline-key").unwrap();
            assert_eq!(payload["additionalModels"], json!(["b"]));
            assert_eq!(payload["model"], "a");
            assert!(item.payload("a").is_err());
            assert!(item.payload("https://example.org/v1").is_err());
            assert!(item.payload("invalid\nkey").is_err());
            values[2] = "a, a".into();
            assert!(ConnectionForm::parse(*api, &values, &[]).is_err());
        }
    }

    #[test]
    fn editing_discovered_models_does_not_pin_the_catalog() {
        let mut entry = json!({"id":Uuid::new_v4(),"name":"Work","baseUrl":"https://example.org","models":["one","two"],"model":"one","manual":false});
        let public = Saved::parse(&entry).unwrap();
        assert!(public.config.models.is_empty());
        assert_eq!(public.available, ["one", "two"]);
        assert!(
            public
                .config
                .payload("dummy")
                .unwrap()
                .get("model")
                .is_none()
        );
        entry["manual"] = json!(true);
        assert_eq!(Saved::parse(&entry).unwrap().config.models, ["one", "two"]);
        entry["api"] = json!("unknown");
        assert!(Saved::parse(&entry).is_none());
    }
}
