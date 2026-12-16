//! Never collect credentials here. Manual connections take a reference to an
//! environment variable configured on the host and start disabled.
use super::*;

const REFERENCE_PREFIX: &str = "env:AIT_SERVER_CREDENTIAL_";

pub(super) fn credential_reference(reference: &str) -> Result<&str, String> {
    let reference = reference.trim();
    let key = reference.strip_prefix(REFERENCE_PREFIX).unwrap_or_default();
    if key.is_empty()
        || key.len() > 96
        || key.starts_with("STORED_")
        || key.starts_with("GITHUB_KEY_")
        || !key
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(format!(
            "Use a host reference such as {REFERENCE_PREFIX}MY_BOT. Keep the token or secret on the host."
        ));
    }
    Ok(reference)
}

fn manual_channel(kind: &str, reference: &str, app: &str) -> Result<Value, String> {
    let reference = credential_reference(reference)?;
    match kind {
        "telegram" => Ok(json!({"kind":kind,"tokenRef":reference})),
        "feishu" if !app.trim().is_empty() => {
            Ok(json!({"kind":kind,"secretRef":reference,"appId":app.trim()}))
        }
        "feishu" => Err("Enter the public app ID.".into()),
        _ => Err("This channel requires setup in Ait.".into()),
    }
}

fn channel_name(kind: &str) -> &str {
    match kind {
        "builtin" => "Workspace chat",
        "telegram" => "Telegram",
        "feishu" => "Feishu",
        "lark" => "Lark",
        "qq" => "QQ",
        "weixin" => "WeChat",
        "photon_imessage" => "iMessage",
        "github" => "GitHub",
        "webhook" => "Webhook",
        _ => kind,
    }
}

impl Desktop {
    pub(super) fn bot_channels(&mut self, _: &mut Window, _: &mut Cx) {
        self.bot_query(
            "bot.channel.list",
            json!({"workspaceId":self.workspace}),
            |s, data, w, cx| {
                let mut rows = Vec::new();
                for channel in array(&data, "channels")
                    .iter()
                    .filter(|c| c["deleted"] != true)
                {
                    let id = text(channel, "id");
                    let config = channel["config"].clone();
                    let name = channel_name(&text(&config, "kind")).to_string();
                    let enabled = channel["enabled"] == true;
                    let label = if enabled {
                        tr("Enabled")
                    } else {
                        tr("Disabled")
                    };
                    rows.push(
                        Choice::new(
                            "messages-square",
                            name.clone(),
                            format!("{label} · {id}"),
                            move |s, _, _| {
                                s.inspect_channel(&id, &name, config.clone());
                            },
                        )
                        .selected(enabled),
                    );
                }
                if s.supports("bot.chat.list") {
                    rows.push(Choice::new(
                        "inbox",
                        "Reception settings",
                        "Manage individual chats",
                        Self::reception,
                    ));
                }
                if s.bot.data.active() && s.supports("bot.channel.create") {
                    rows.push(Choice::new(
                        "plus",
                        tr("Add channel"),
                        "Pair an account or use a credential on the host",
                        Self::add_channel,
                    ));
                }
                s.picker("Bot channels", rows, w, cx);
            },
        );
    }

    fn inspect_channel(&mut self, id: &str, name: &str, config: Value) {
        let name = name.to_owned();
        let id = id.to_owned();
        let params = json!({"channelId":id,"workspaceId":self.workspace});
        self.bot_query("bot.channel.status", params, move |s, status, w, cx| {
            if status["channelId"] != id {
                s.fail("Channel changed. Reload its details.");
                return;
            }
            let enabled = status["enabled"] == true;
            let label = if enabled { tr("Enabled") } else { tr("Disabled") };
            let connected = match status["connection"]["state"].as_str() {
                Some("connected") => tr("Connected"),
                Some("connecting") => tr("Connecting"),
                Some("expired") => "Credentials expired",
                Some("failed" | "error") => tr("Connection failed"),
                Some("disconnected") => "Disconnected",
                Some("reconnecting") => tr("Reconnecting"),
                _ => "",
            };
            let mut actions = vec![Choice::new("arrow-left", tr("Channels"), "", Self::bot_channels)];
            if s.scope() == Scope::Owner && s.bot.data.active() && id != s.bot.data.channel() {
                s.automation_actions(&id, &config, enabled, &mut actions);
                let payload = json!({"channelId":id,"enabled":!enabled});
                let action = if enabled { tr("Disable") } else { tr("Enable") };
                let detail = if enabled {
                    "This stops sending and receiving messages on this channel."
                } else {
                    "The host will connect to the external service. People in enabled chats may trigger tools, view bot replies and use your provider quota. Review reception and tool access first."
                };
                let header = format!("{action} {name}?");
                actions.push(Choice::new("power", action, "", move |s, w, cx| {
                    let payload = payload.clone();
                    s.confirm(&header, detail, action, w, cx, move |s, _, _| s.bot_change("bot.channel.update", payload.clone(), "Channel updated"));
                }));
                let remove = json!({"channelId":id});
                actions.push(
                    Choice::new("trash", tr("Remove"), "", move |s, w, cx| {
                        let remove = remove.clone();
                        s.confirm("Remove channel?", "This disconnects this channel from the workspace bot.", tr("Remove"), w, cx, move |s, _, _| s.bot_change("bot.channel.delete", remove.clone(), "Channel removed"));
                    })
                    .danger(),
                );
            }
            s.reader(name, format!("**{label}**  {connected}\n\n{id}"), actions, w, cx);
        });
    }

    fn add_channel(&mut self, _: &mut Window, _: &mut Cx) {
        self.bot_query("bot.channel.types", json!({}), |s, data, w, cx| {
            let references = ["telegram", "feishu"]
                .into_iter()
                .filter(|kind| array(&data, "supported").iter().any(|v| v == kind))
                .map(|kind| {
                    Choice::new("plus", channel_name(kind), "Starts disabled", move |s, w, cx| {
                        let label = if kind == "telegram" { "Token reference" } else { "Secret reference" };
                        let mut fields = vec![Field::new(label, "env:AIT_SERVER_CREDENTIAL_MY_BOT")];
                        if kind == "feishu" {
                            fields.push(Field::new("Public app ID", "cli_…"))
                        }
                        s.form(
                            format!("Add {}", channel_name(kind)),
                            "Enter the name of a credential configured on the host. Keep its value private. The channel stays disabled until you enable it here.",
                            "Add disabled channel",
                            fields,
                            w,
                            cx,
                            move |s, v, _, _| {
                                let config = manual_channel(kind, &v[0], v.get(1).map_or("", String::as_str))?;
                                let params = json!({"config":config,"channelId":Uuid::new_v4().to_string(),"enabled":false});
                                s.bot_change("bot.channel.create", params, "Disabled channel added");
                                Ok(())
                            },
                        );
                    })
                })
                .collect::<Vec<_>>();
            let mut options = s.pairing_options();
            s.automation_options(&mut options);
            options.extend(references);
            s.picker(tr("Add channel"), options, w, cx);
        });
    }

    fn reception(&mut self, _: &mut Window, _: &mut Cx) {
        self.bot_query("bot.chat.list", json!({"workspaceId":self.workspace}), |s, data, w, cx| {
            let rows = array(&data, "chats")
                .iter()
                .map(|chat| {
                    let peer = text(chat, "peer");
                    let channel = text(chat, "channelId");
                    let group = chat["group"] == true;
                    let all = chat["listenAllMessages"] == true;
                    let enabled = chat["enabled"] == true;
                    let label = if !enabled {
                        tr("Disabled")
                    } else if !group {
                        "Direct messages"
                    } else if all {
                        tr("All messages")
                    } else {
                        "Mentions"
                    };
                    let detail = format!("{label} · {channel}");
                    Choice::new("inbox", peer.clone(), detail, move |s, w, cx| {
                        let mut choices = vec![(tr("Disabled"), false, false)];
                        if group {
                            choices.extend([("Mentions", true, false), (tr("All messages"), true, true)]);
                        } else {
                            choices.push(("Direct messages", true, false));
                        }
                        let options = choices
                            .into_iter()
                            .map(|(name, on, listen)| {
                                let params = json!({"channelId":channel,"peer":peer,"enabled":on,"listenAllMessages":listen});
                                let title = format!("Update reception for {peer}?");
                                let warning = if on { "This chat can trigger the bot and use its tools. Only allow chats you trust." } else { "The bot will stop receiving messages from this chat." };
                                Choice::new("bell", name, "", move |s, w, cx| {
                                    let params = params.clone();
                                    s.confirm(&title, warning, tr("Apply"), w, cx, move |s, _, _| s.bot_change("bot.chat.update", params.clone(), "Reception updated"));
                                })
                                .selected(name == label)
                            })
                            .collect();
                        s.picker(&peer, options, w, cx);
                    })
                    .selected(enabled)
                })
                .collect();
            s.picker("Reception settings", rows, w, cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_host_credential_names_are_accepted() {
        for key in [
            "123:raw-token",
            "env:PATH",
            "env:AIT_SERVER_CREDENTIAL_",
            "env:AIT_SERVER_CREDENTIAL_STORED_TOKEN",
            "env:AIT_SERVER_CREDENTIAL_GITHUB_KEY_TEST",
            "env:AIT_SERVER_CREDENTIAL_WITH SPACE",
            "env:AIT_SERVER_CREDENTIAL_lowercase",
        ] {
            assert!(manual_channel("telegram", key, "").is_err());
        }
        let reference = "env:AIT_SERVER_CREDENTIAL_MY_BOT";
        assert_eq!(
            manual_channel("telegram", reference, "").unwrap(),
            json!({"kind":"telegram","tokenRef":reference})
        );
        assert!(manual_channel("feishu", reference, "").is_err());
        assert_eq!(
            manual_channel("feishu", reference, "cli_bot").unwrap()["secretRef"],
            reference
        );
    }
}
