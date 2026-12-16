//! Owner-initiated setup only. Secrets are sent once to the selected host.
//! Status polling carries a short-lived request ID. Closing the prompt
//! cancels the pending request and late replies cannot reopen the dialog.
use super::*;
use std::{io::Cursor, sync::Arc};
mod protocol;
use protocol::{Kind, OPTIONS, failure};

#[derive(Clone)]
struct ScopeKey {
    workspace: String,
    host: String,
    bot: Uuid,
    kind: Kind,
}

impl ScopeKey {
    fn valid(&self, s: &Desktop) -> bool {
        self.host == s.host_id()
            && self.workspace == s.workspace
            && self.bot == s.bot.id
            && s.scope() == Scope::Owner
            && s.on_bot()
            && s.bot.data.active()
            && self.kind.supported(s)
    }
    fn cancel(&self, s: &mut Desktop, id: Uuid) {
        if self.host == s.host_id()
            && s.connection.online()
            && s.scope() == Scope::Owner
            && let Some([_, _, cancel]) = self.kind.flow()
        {
            s.request(
                cancel,
                self.kind.follow(&self.workspace, id),
                |_, _, _, _| {},
            );
        }
    }
}

/// Neither serializable nor printable. The QR or link carries one-time
/// access to this pairing, so no clipboard, preference or log hooks.
pub(in crate::ui) struct Pairing {
    key: ScopeKey,
    id: Uuid,
    location: String,
    instruction: String,
    image: Arc<gpui::Image>,
    expires: Instant,
    next: Instant,
    checking: bool,
}
fn qr(value: &str) -> Option<Arc<gpui::Image>> {
    let code = qrcode::QrCode::new(value.as_bytes()).ok()?;
    let edge = code.width();
    let colors = code.into_colors();
    // Four white modules form the quiet zone even in dark mode.
    let size = (edge as u32 + 8) * 5;
    let bitmap = image::GrayImage::from_fn(size, size, |x, y| {
        let (x, y) = ((x / 5) as usize, (y / 5) as usize);
        let dark = (4..edge + 4).contains(&x)
            && (4..edge + 4).contains(&y)
            && colors[(y - 4) * edge + x - 4] == qrcode::Color::Dark;
        image::Luma([if dark { 0u8 } else { 255 }])
    });
    let mut bytes = Cursor::new(Vec::new());
    bitmap.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
    Some(Arc::new(gpui::Image::from_bytes(
        gpui::ImageFormat::Png,
        bytes.into_inner(),
    )))
}

impl Pairing {
    fn from_start(key: ScopeKey, data: &Value) -> Option<Self> {
        let id = key.kind.id(data)?;
        let (location, instruction) = key.kind.destination(data)?;
        let lifetime = data["expiresInSeconds"].as_u64()?.min(1800);
        if lifetime == 0 {
            return None;
        }
        let image = qr(&location)?;
        let now = Instant::now();
        Some(Self {
            key,
            id,
            location,
            instruction,
            image,
            expires: now + Duration::from_secs(lifetime),
            next: now + Duration::from_secs(2),
            checking: false,
        })
    }
    pub(in crate::ui) fn view(
        &self,
        p: Palette,
        height: gpui::Pixels,
        cx: &Cx,
    ) -> impl IntoElement {
        let left = self
            .expires
            .saturating_duration_since(Instant::now())
            .as_secs();
        let image = self.image.clone();
        let key = self.id;
        let side = (height - px(235.)).clamp(px(142.), px(251.));
        col()
            .id("pairing-screen")
            .overflow_y_scroll()
            .max_h(height - px(55.))
            .items_center()
            .gap(px(12.))
            .px(px(20.))
            .pb(px(16.))
            .child(
                gpui::img(image)
                    .size(side)
                    .flex_shrink_0()
                    .object_fit(gpui::ObjectFit::Contain),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_center()
                    .flex_shrink_0()
                    .child(self.instruction.clone()),
            )
            .child(muted(
                p,
                format!(
                    "{} · {}:{:02}",
                    tr("Waiting for confirmation"),
                    left / 60,
                    left % 60
                ),
            ))
            .child(
                row()
                    .gap(px(10.))
                    .flex_shrink_0()
                    .child(button("cancel-pairing", tr("Cancel"), cx, Desktop::dismiss))
                    .when(self.key.kind != Kind::IMessage, |r| {
                        r.child(primary(
                            "open-pairing",
                            tr("Open link"),
                            cx,
                            move |s, _, cx| {
                                if let Some(pair) = s.pairing()
                                    && pair.id == key
                                    && pair.expires > Instant::now()
                                {
                                    cx.open_url(&pair.location);
                                }
                            },
                        ))
                    }),
            )
    }
}

impl Desktop {
    pub(super) fn pairing_options(&self) -> Vec<Choice> {
        if self.scope() != Scope::Owner || !self.bot.data.active() {
            return vec![];
        }
        OPTIONS
            .into_iter()
            .filter(|k| k.supported(self))
            .map(|k| {
                let title = if k.flow().is_some() {
                    format!("{} · {}", tr("Pair"), k.name())
                } else {
                    format!("{} · {}", tr("Connect"), k.name())
                };
                Choice::new(
                    if k.flow().is_some() {
                        "qr-code"
                    } else {
                        "key-round"
                    },
                    title,
                    k.mode(),
                    move |s, w, cx| s.begin_pairing(k, w, cx),
                )
            })
            .collect()
    }
    fn begin_pairing(&mut self, kind: Kind, w: &mut Window, cx: &mut Cx) {
        if !protected(&self.connection.target) {
            self.fail(
                "Use a local host, SSH, WSS or your online account to protect pairing credentials.",
            );
            return;
        }
        let key = ScopeKey {
            workspace: self.workspace.clone(),
            host: self.host_id().to_owned(),
            bot: self.bot.id,
            kind,
        };
        if !key.valid(self) {
            return;
        }
        if matches!(
            kind,
            Kind::Feishu
                | Kind::FeishuApp
                | Kind::LarkApp
                | Kind::Telegram
                | Kind::Qq
                | Kind::QqApp
        ) {
            let mut choices = Vec::new();
            for groups in [false, true] {
                let target = key.clone();
                choices.push(Choice::new(
                    if groups { "users" } else { "user" },
                    if groups {
                        tr("Include group chats")
                    } else {
                        tr("Direct messages")
                    },
                    if groups {
                        "Group members can also send requests to this bot."
                    } else {
                        "Leave group access off."
                    },
                    move |s, w, cx| s.pairing_form(target.clone(), groups, w, cx),
                ))
            }
            self.picker(
                format!("{} · {}", kind.name(), tr("Message access")),
                choices,
                w,
                cx,
            );
        } else {
            self.pairing_form(key, false, w, cx)
        }
    }
    fn pairing_form(&mut self, key: ScopeKey, groups: bool, w: &mut Window, cx: &mut Cx) {
        let kind = key.kind;
        let (fields, notes, button) = match kind {
            Kind::Telegram => (
                vec![Field::new("BotFather token", "Paste the full bot token").secret()],
                "Create a bot in BotFather. Other messages sent to the bot during pairing will be discarded.",
                tr("Start pairing"),
            ),
            Kind::IMessage => (
                vec![
                    Field::new("Photon project ID", "pho_prj_…"),
                    Field::new("Photon API key", "pho_sk_…").secret(),
                    Field::new("Your iMessage identity", "Phone with country code or email"),
                ],
                "Photon assigns a shared line and handles message content. Deleting the channel leaves the line assigned. Older Ait hosts may no longer open this data.",
                tr("Start pairing"),
            ),
            Kind::QqApp | Kind::LarkApp | Kind::FeishuApp => (
                vec![
                    Field::new("App ID", "Public application ID"),
                    Field::new("App secret", "Paste the app secret").secret(),
                ],
                "The host verifies the app and enables the channel immediately on success.",
                tr("Connect"),
            ),
            _ => (
                vec![],
                "Scan the code and approve in the service to activate the channel.",
                tr("Show QR code"),
            ),
        };
        let access = if groups {
            "Group access will be enabled."
        } else {
            "Group access is off."
        };
        let body = format!(
            "{} · {}\n\n{notes}\n\nThe host stores the channel credentials. Once enabled, anyone who can message this bot may request work using its current tool permissions. {access}",
            self.connection.host(),
            self.workspace().map(|ws| ws.branch()).unwrap_or_default()
        );
        self.form(
            format!("{} · {}", kind.name(), kind.mode()),
            body,
            button,
            fields,
            w,
            cx,
            move |s, v, w, cx| {
                if !key.valid(s) || !protected(&s.connection.target) {
                    return Err("Host or workspace changed. Reopen channel settings.".into());
                }
                let data = kind.start_data(&key.workspace, v, groups)?;
                let progress = s.progress(
                    kind.name().into(),
                    if kind.flow().is_some() { "Contacting the service through the workspace host…" } else {
                    "Verifying credentials on the host. Closing this dialog leaves verification and activation running."
                },
                    w,
                    cx,
                );
                let request = key.clone();
                if !s.request(kind.start(), data, move |s, result, w, cx| {
                    s.pairing_started(request, progress, result, w, cx)
                }) {
                    s.dismiss(w, cx)
                }
                Ok(())
            },
        )
    }

    fn pairing_started(
        &mut self,
        key: ScopeKey,
        progress: Uuid,
        result: Reply,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let kind = key.kind;
        let data = result.unwrap_or_default();
        if !self.in_progress(progress) || !key.valid(self) {
            if let Some(id) = kind.id(&data) {
                key.cancel(self, id)
            }
            if self.in_progress(progress) {
                self.dismiss(w, cx)
            }
            return;
        }
        if data["state"] != "failed"
            && let Some(pair) = Pairing::from_start(key.clone(), &data)
        {
            self.show_pairing(kind.name().into(), pair, cx);
            return;
        }
        if let Some(id) = kind.id(&data) {
            key.cancel(self, id)
        }
        self.dismiss(w, cx);
        if kind.flow().is_none() && data["channel"]["id"].is_string() {
            self.success("Channel connected");
            self.refresh_bot()
        } else {
            self.fail(failure(&data["reason"]))
        }
    }
    pub(in crate::ui) fn cancel_pairing(&mut self) {
        if let Some(p) = self.pairing() {
            let (key, id) = (p.key.clone(), p.id);
            key.cancel(self, id);
        }
    }
    pub(in crate::ui) fn pairing_tick(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(pair) = self.pairing() else { return };
        let now = Instant::now();
        cx.notify();
        if now >= pair.expires {
            self.dismiss(w, cx);
            self.fail("The code expired. Check the channel list before restarting.");
            return;
        }
        let key = pair.key.clone();
        let id = pair.id;
        if pair.checking || pair.next > now {
            return;
        }
        pair.checking = true;
        if !key.valid(self) {
            self.dismiss(w, cx);
            return;
        }
        let [_, method, _] = key.kind.flow().unwrap();
        let params = key.kind.follow(&key.workspace, id);
        if !self.request(method, params, move |s, result, w, cx| {
            if s.pairing()
                .is_some_and(|p| p.id == id && p.key.kind == key.kind)
            {
                if !key.valid(s) {
                    s.dismiss(w, cx);
                    return;
                }
                s.pairing_status(result, w, cx)
            }
        }) {
            self.dismiss(w, cx)
        }
    }
    fn pairing_status(&mut self, result: Reply, w: &mut Window, cx: &mut Cx) {
        let Some(pair) = self.pairing() else { return };
        let data = result.unwrap_or_default();
        match data["state"].as_str() {
            Some("waiting") => {
                pair.checking = false;
                pair.next = Instant::now() + Duration::from_secs(2);
            }
            Some("complete") => {
                self.modal = None;
                self.focus_active_tab(w, cx);
                self.success("Channel connected");
                self.refresh_bot();
            }
            _ => {
                self.dismiss(w, cx);
                self.fail(failure(&data["reason"]));
            }
        }
        cx.notify();
    }
}

#[cfg(all(unix, feature = "ui-smoke"))]
impl Desktop {
    /// Local fixture only. No start request goes to a messaging service.
    pub(in crate::ui) fn pairing_example(&mut self, stale: bool, w: &mut Window, cx: &mut Cx) {
        let key = ScopeKey {
            workspace: self.workspace.clone(),
            host: self.host_id().to_owned(),
            bot: self.bot.id,
            kind: Kind::Telegram,
        };
        let progress = self.progress("Telegram".into(), "Offline fixture", w, cx);
        if stale {
            self.dismiss(w, cx);
        }
        let data = json!({"state":"waiting","pairingId":Uuid::new_v4(),"url":"https://t.me/example_fixture?start=offline","botUsername":"example_fixture","expiresInSeconds":200});
        self.pairing_started(key, progress, Ok(data), w, cx);
        if let Some(pair) = self.pairing() {
            pair.checking = true;
        }
    }
    pub(in crate::ui) fn pairing_example_status(
        &mut self,
        state: &str,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if state == "expire" {
            self.pairing().unwrap().expires = Instant::now();
            self.pairing_tick(w, cx);
        } else {
            self.pairing_status(Ok(json!({"state":state,"reason":"denied"})), w, cx)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_route_required_to_pair() {
        let token = "a".repeat(40);
        for (uri, expected) in [
            ("ws://remote.example", false),
            ("ws://127.0.0.1:8000", true),
            ("ssh://owner@dev", true),
            ("wss://remote.example", true),
        ] {
            assert_eq!(
                protected(&Target::Direct(Endpoint::direct(uri, &token).unwrap())),
                expected
            )
        }
    }
    #[test]
    fn generated_code_and_lifetime_are_bounded() {
        let key = ScopeKey {
            workspace: "w".into(),
            host: "h".into(),
            bot: Uuid::new_v4(),
            kind: Kind::Feishu,
        };
        let mut data = json!({"scanId":Uuid::new_v4(),"url":"https://accounts.feishu.cn/qr","expiresInSeconds":0});
        assert!(Pairing::from_start(key.clone(), &data).is_none());
        data["expiresInSeconds"] = json!(99999);
        let pair = Pairing::from_start(key, &data).unwrap();
        assert!(pair.expires.duration_since(Instant::now()) <= Duration::from_secs(1800));
        assert!(qr(&"z".repeat(20_000)).is_none());
    }
}
