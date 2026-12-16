use super::*;

#[derive(Clone, Copy)]
pub(super) enum ResultKind {
    Webhook,
    Rotated,
    Github(Uuid),
    Edited(Uuid),
}

/// The secret can be copied deliberately. Neither its text nor the server
/// response is included in GPUI labels, logs, preferences or the timeline.
pub(in crate::ui) struct WebhookReceipt {
    id: Uuid,
    setup: Setup,
    url: String,
    secret: String,
    github: bool,
}

pub(super) fn issued_url(value: &Value) -> Option<String> {
    let raw = value.as_str()?;
    if raw.len() > 2048
        || !raw
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"'\"\\<>".contains(&b))
    {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    match (url.scheme(), url.host()?) {
        ("https", _) | ("http", url::Host::Domain("localhost")) => {}
        ("http", url::Host::Ipv4(ip)) if ip.is_loopback() => {}
        ("http", url::Host::Ipv6(ip)) if ip.is_loopback() => {}
        _ => return None,
    }
    Some(url.into())
}

const LOST: &str = "No usable confirmation arrived. Check the channel list before retrying. If a webhook was created, rotate its secret.";

fn failure(reason: &Value) -> &'static str {
    match reason.as_str() {
        Some("centerOffline") => "Connect the host to the Online service first.",
        Some("centerUnsupported") => "The Online service does not support this channel.",
        Some("automationUnavailable") => "Automation is unavailable for this account.",
        Some("limitReached") => "The account has reached its channel limit.",
        Some("invalidPrivateKey") => "Choose a valid GitHub App private key.",
        Some("invalidAppCredentials") => "The GitHub App ID and private key could not be verified.",
        Some("installationNotFound") => "Install the app for all selected repositories first.",
        Some("multipleInstallations") => "Choose repositories covered by one installation.",
        Some("installationChanged") => {
            "The GitHub installation changed. Create a separate channel for the new installation."
        }
        Some("githubUnavailable") => {
            "The host could not reach GitHub. Check the connection and try again."
        }
        _ => LOST,
    }
}

impl ResultKind {
    pub(super) fn parse(
        self,
        setup: Setup,
        mut data: Value,
    ) -> Result<Option<WebhookReceipt>, &'static str> {
        if data["state"] == "failed" {
            return Err(failure(&data["reason"]));
        }
        let channel = &data["channel"];
        let config = &channel["config"];
        let id = channel["id"].as_str().and_then(|s| Uuid::parse_str(s).ok());
        let url = match self {
            Self::Edited(expected)
                if (data["state"] == "updated"
                    || setup.method == UPDATE && data["state"].is_null())
                    && id == Some(expected)
                    && config["kind"] == "github" =>
            {
                return Ok(None);
            }
            Self::Github(expected)
                if data["state"] == "created"
                    && id == Some(expected)
                    && config["kind"] == "github" =>
            {
                &data["url"]
            }
            Self::Rotated if data["state"] == "rotated" => &data["url"],
            Self::Webhook
                if data["state"] == "created" && id.is_some() && config["kind"] == "webhook" =>
            {
                &config["url"]
            }
            _ => return Err(LOST),
        };
        let url = issued_url(url).ok_or(LOST)?;
        let Value::String(secret) = data["secret"].take() else {
            return Err(LOST);
        };
        if secret.is_empty() || secret.len() > 4096 || !secret.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(LOST);
        }
        Ok(Some(WebhookReceipt {
            id: Uuid::new_v4(),
            setup,
            url,
            secret,
            github: matches!(self, Self::Github(_)),
        }))
    }
}

impl WebhookReceipt {
    pub(in crate::ui) fn view(
        &self,
        p: Palette,
        height: gpui::Pixels,
        cx: &Cx,
    ) -> impl IntoElement {
        let id = self.id;
        let detail = if self.github {
            "Paste the URL and secret into the webhook settings for your GitHub App. Use JSON for the content type."
        } else {
            "Give the URL and secret only to trusted senders. Use the secret as a bearer token in the Authorization header."
        };
        col()
            .id("webhook-receipt")
            .max_h(height - px(56.))
            .overflow_y_scroll()
            .gap(px(16.)).px(px(20.)).pb(px(18.))
            .child(div().text_size(px(13.)).line_height(px(19.)).child(detail))
            .child(col().gap(px(6.)).child(title(tr("Webhook URL"))).child(muted(p, self.url.clone())).child(
                button("copy-webhook-url", tr("Copy URL"),cx,move |s,_,cx|s.copy_receipt(id,false,cx))))
            .child(col().gap(px(6.)).child(title(tr("One-time secret"))).child(muted(p,"••••••••••••••••")).child(
                button("copy-webhook-secret",tr("Copy secret"),cx,move |s,_,cx|s.copy_receipt(id,true,cx))))
            .child(div().text_size(px(13.)).text_color(p.sub).line_height(px(19.)).child("Closing this dialog discards the secret. Copying places it on the system clipboard, where other apps and clipboard history may retain it."))
            .child(row().justify_end().child(primary("webhook-done",tr("Done"),cx,Desktop::dismiss)))
    }
}

impl Desktop {
    fn copy_receipt(&mut self, id: Uuid, secret: bool, cx: &mut Cx) {
        if let Some(r) = self.webhook()
            && r.id == id
            && r.setup.valid(self)
        {
            self.copy(
                if secret {
                    r.secret.clone()
                } else {
                    r.url.clone()
                },
                cx,
            )
        }
    }
}
