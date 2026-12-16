//! Bot-channel setup is negotiated separately from the deliberately small
//! legacy channel list. A scan or pairing has a server-generated, expiring ID.
use super::*;
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Telegram,
    Feishu,
    WeChat,
    Qq,
    IMessage,
    FeishuApp,
    LarkApp,
    QqApp,
}

pub(super) const OPTIONS: [Kind; 8] = [
    Kind::Telegram,
    Kind::Feishu,
    Kind::WeChat,
    Kind::Qq,
    Kind::IMessage,
    Kind::FeishuApp,
    Kind::LarkApp,
    Kind::QqApp,
];

macro_rules! flow {
    ($name:literal) => {
        [
            concat!("bot.channel.", $name, ".start"),
            concat!("bot.channel.", $name, ".status"),
            concat!("bot.channel.", $name, ".cancel"),
        ]
    };
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Telegram => "Telegram",
            Self::Feishu | Self::FeishuApp => "Feishu",
            Self::LarkApp => "Lark",
            Self::WeChat => "WeChat",
            Self::Qq | Self::QqApp => "QQ",
            Self::IMessage => "iMessage · Photon",
        }
    }
    pub fn flow(self) -> Option<[&'static str; 3]> {
        Some(match self {
            Self::Telegram => flow!("telegram.pair"),
            Self::Feishu => flow!("feishu.scan"),
            Self::WeChat => flow!("weixin.scan"),
            Self::Qq => flow!("qq.scan"),
            Self::IMessage => flow!("imessage.pair"),
            Self::FeishuApp | Self::LarkApp | Self::QqApp => return None,
        })
    }
    pub fn start(self) -> &'static str {
        match self {
            Self::FeishuApp => "bot.channel.feishu.connect",
            Self::LarkApp => "bot.channel.lark.connect",
            Self::QqApp => "bot.channel.qq.connect",
            _ => self.flow().unwrap()[0],
        }
    }
    pub fn supported(self, s: &Desktop) -> bool {
        self.flow().map_or_else(
            || s.supports(self.start()),
            |methods| methods.iter().all(|m| s.supports(m)),
        )
    }
    pub fn mode(self) -> &'static str {
        match self {
            Self::IMessage => "Photon project and API key",
            Self::Telegram => "BotFather token and QR code",
            Self::Feishu | Self::WeChat | Self::Qq => tr("Scan QR code"),
            _ => tr("App ID and secret"),
        }
    }
    pub fn start_data(
        self,
        workspace: &str,
        values: &[String],
        groups: bool,
    ) -> Result<Value, String> {
        let field = |n: usize| {
            values
                .get(n)
                .map(|v| v.trim())
                .filter(|v| {
                    !v.is_empty() && v.len() <= 1024 && v.bytes().all(|b| b.is_ascii_graphic())
                })
                .ok_or_else(|| "Check the required fields. Spaces are not allowed.".to_string())
        };
        let mut data = json!({"workspaceId":workspace,"allowGroups":groups});
        match self {
            Self::Telegram => {
                let token = field(0)?;
                if !token.split_once(':').is_some_and(|(id, key)| {
                    !id.is_empty() && id.bytes().all(|d| d.is_ascii_digit()) && !key.is_empty()
                }) {
                    return Err("Enter the complete token from BotFather.".into());
                }
                data["token"] = json!(token)
            }
            Self::IMessage => {
                let (project, key, handle) = (field(0)?, field(1)?, field(2)?);
                if !project.starts_with("pho_prj_")
                    || !key.starts_with("pho_sk_")
                    || !(handle.contains('@') || phone(handle))
                {
                    return Err(
                        "Check the Photon project ID, API key and iMessage phone number or email."
                            .into(),
                    );
                }
                data = json!({"workspaceId":workspace,"projectId":project,"apiKey":key,"handle":handle})
            }
            Self::FeishuApp | Self::LarkApp | Self::QqApp => {
                data["channelId"] = json!(Uuid::new_v4());
                data["appId"] = json!(field(0)?);
                data["appSecret"] = json!(field(1)?);
            }
            Self::WeChat => data["allowGroups"] = json!(false),
            _ => (),
        }
        Ok(data)
    }
    fn key(self) -> &'static str {
        if matches!(self, Self::Telegram | Self::IMessage) {
            "pairingId"
        } else {
            "scanId"
        }
    }
    pub fn id(self, data: &Value) -> Option<Uuid> {
        Uuid::parse_str(data[self.key()].as_str()?).ok()
    }
    pub fn follow(self, workspace: &str, id: Uuid) -> Value {
        json!({"workspaceId":workspace,(self.key()):id})
    }
    // Treat even a trusted host's reply as untrusted input. A QR code can
    // launch an app on another device. Never encode arbitrary URLs.
    pub fn destination(self, data: &Value) -> Option<(String, String)> {
        let raw = data["url"].as_str()?;
        if raw.is_empty()
            || raw.len() > 2048
            || raw
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        {
            return None;
        }
        if self == Self::IMessage {
            let number = data["phoneNumber"].as_str()?;
            let code = data["code"].as_str()?;
            let hex = code.strip_prefix("ait-")?;
            return (phone(number)&&hex.len()==32&&hex.bytes().all(|b|b.is_ascii_hexdigit())&&raw==format!("sms:{number}&body={code}"))
                .then(|| (raw.into(),format!("Use iMessage to send {code} to {number} from the identity you entered. Check that it uses iMessage before sending.")));
        }
        let parsed = Url::parse(raw).ok()?;
        if parsed.scheme() != "https"
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.port().is_some()
        {
            return None;
        }
        let host = parsed.host_str()?;
        let hint = match self {
            Self::Feishu if host == "feishu.cn" || host.ends_with(".feishu.cn") => {
                "Scan with Feishu, review the requested permissions and confirm on your phone."
            }
            Self::WeChat if host == "weixin.qq.com" || host.ends_with(".weixin.qq.com") => {
                "Scan with WeChat and confirm on your phone."
            }
            Self::Qq if host == "q.qq.com" && parsed.path() == "/qqbot/openclaw/connect.html" => {
                "Scan with QQ and confirm on your phone."
            }
            Self::Telegram if host == "t.me" => {
                let name = data["botUsername"].as_str()?;
                if name.is_empty()
                    || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    || parsed.path() != format!("/{name}")
                    || !parsed
                        .query_pairs()
                        .any(|(k, v)| k == "start" && !v.is_empty())
                {
                    return None;
                }
                return Some((
                    raw.into(),
                    format!("Scan or open the link in Telegram, then choose Start in @{name}."),
                ));
            }
            _ => return None,
        };
        Some((raw.into(), hint.into()))
    }
}

fn phone(s: &str) -> bool {
    s.strip_prefix('+').is_some_and(|d| {
        (2..=15).contains(&d.len()) && !d.starts_with('0') && d.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Never display raw pairing errors, since they can contain credentials.
pub(super) fn failure(reason: &Value) -> &'static str {
    match reason.as_str() {
        Some("expired") => "The pairing code expired. Start again for a new code.",
        Some("denied") => "Authorization was declined.",
        Some("alreadyConnected") => "The account is already connected. Check existing channels.",
        Some("larkUnsupported") => "Use the Lark app ID and secret for this account.",
        Some(
            "invalidToken" | "invalidKey" | "invalidProject" | "invalidHandle" | "unauthorized",
        ) => "The service rejected the account information. Check the credentials and permissions.",
        Some("webhookConflict") => {
            "Telegram already has a webhook for this bot. Use another bot or review its settings."
        }
        _ => {
            "Could not complete pairing. Check the service and the channel list before trying again."
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_channel_negotiates_and_polls_only_its_matching_id() {
        let id = Uuid::new_v4();
        for kind in OPTIONS {
            let Some(methods) = kind.flow() else { continue };
            assert!(
                methods[0].ends_with(".start")
                    && methods[1].ends_with(".status")
                    && methods[2].ends_with(".cancel")
            );
            let key = if matches!(kind, Kind::IMessage | Kind::Telegram) {
                "pairingId"
            } else {
                "scanId"
            };
            let expected = json!({"workspaceId":"w",(key):id});
            assert_eq!(kind.follow("w", id), expected);
            assert_eq!(kind.id(&expected), Some(id));
            assert!(kind.id(&json!({(key):"bogus"})).is_none());
        }
    }

    #[test]
    fn enrollment_fields_never_follow_the_initial_request() {
        let token = "123:synthetic_test_token";
        let start = Kind::Telegram
            .start_data("workspace", &[token.into()], false)
            .unwrap();
        assert_eq!(
            start,
            json!({"workspaceId":"workspace","token":token,"allowGroups":false})
        );
        assert!(
            Kind::Telegram
                .start_data("workspace", &["invalid".into()], true)
                .is_err()
        );
        assert!(
            !Kind::Telegram
                .follow("workspace", Uuid::new_v4())
                .to_string()
                .contains(token)
        );
        assert_eq!(
            Kind::WeChat.start_data("workspace", &[], true).unwrap()["allowGroups"],
            false
        );
        let app = Kind::QqApp
            .start_data("workspace", &["12345".into(), "dummy".into()], true)
            .unwrap();
        assert_eq!(app["allowGroups"], true);
        assert!(Uuid::parse_str(app["channelId"].as_str().unwrap()).is_ok());
        assert!(app.get("allowedSenders").is_none());
        assert!(
            Kind::IMessage
                .start_data(
                    "workspace",
                    &[
                        "pho_prj_demo".into(),
                        "pho_sk_demo".into(),
                        "a@example.org".into()
                    ],
                    true
                )
                .unwrap()
                .get("allowGroups")
                .is_none()
        );
        assert!(!failure(&json!(token)).contains(token));
    }

    #[test]
    fn qr_launch_is_bound_to_the_chosen_provider_and_identity() {
        let telegram =
            |url: &str| Kind::Telegram.destination(&json!({"url":url,"botUsername":"testbot"}));
        assert!(telegram("https://t.me/testbot?start=welcome").is_some());
        for link in [
            "https://t.me/not_bot?start=x",
            "https://t.me@other.invalid/testbot?start=x",
            "javascript:alert(1)",
            "https://t.me:2222/testbot?start=a",
            "http://t.me/testbot?start=a",
            "https://t.me/testbot",
        ] {
            assert!(telegram(link).is_none(), "{link}");
        }
        for (kind, good, bad) in [
            (
                Kind::Feishu,
                "https://accounts.feishu.cn/authorize",
                "https://notfeishu.cn/",
            ),
            (
                Kind::WeChat,
                "https://ilink.weixin.qq.com/qr",
                "https://weixin.qq.com.example.org/qr",
            ),
            (
                Kind::Qq,
                "https://q.qq.com/qqbot/openclaw/connect.html?task_id=1",
                "https://q.qq.com/another-page",
            ),
        ] {
            assert!(kind.destination(&json!({"url":good})).is_some());
            assert!(kind.destination(&json!({"url":bad})).is_none());
        }
        let code = format!("ait-{}", Uuid::new_v4().simple());
        let mut data = json!({"code":code,"phoneNumber":"+15555550101","url":format!("sms:+15555550101&body={code}")});
        assert!(Kind::IMessage.destination(&data).is_some());
        data["phoneNumber"] = json!("+15555550102");
        assert!(Kind::IMessage.destination(&data).is_none());
    }
}
