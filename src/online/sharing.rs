//! Shared sessions carry a share ID in the Hub routing header. Do not
//! treat the remote daemon as a personal host or reuse its cached drafts.
use super::*;
use reqwest::Method;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::oneshot;
use url::Url;

#[derive(Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Share {
    pub share_id: Uuid,
    pub host_id: String,
    pub host_name: String,
    pub node_id: String,
    pub display_name: String,
    pub resource_kind: String,
    pub resource_key: String,
    pub state: String,
    permission: String,
    owner: Owner,
}
#[derive(Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Owner {
    user_id: String,
    username: Option<String>,
    display_name: Option<String>,
}
impl Share {
    pub fn owner(&self) -> &str {
        self.owner
            .display_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(self.owner.username.as_deref())
            .unwrap_or(&self.owner.user_id)
    }
    pub fn valid(&self) -> bool {
        !self.host_id.is_empty()
            && !self.node_id.is_empty()
            && !self.owner.user_id.is_empty()
            && self.permission == "operate"
            && matches!(self.state.as_str(), "online" | "reconnecting")
            && (self.resource_kind == "node"
                || matches!(self.resource_kind.as_str(), "workspace" | "project")
                    && !self.resource_key.is_empty())
    }
    fn same_scope(&self, other: &Self) -> bool {
        self.share_id == other.share_id
            && self.host_id == other.host_id
            && self.owner.user_id == other.owner.user_id
            && self.resource_kind == other.resource_kind
            && self.resource_key == other.resource_key
    }
}

#[derive(Clone)]
pub(super) enum Resource {
    Host(Arc<Host>),
    Shared(Arc<Share>),
}
impl Resource {
    pub fn resolve(&self, snapshot: &Snapshot, download: bool) -> Result<String> {
        ensure!(
            snapshot.phase == Phase::Online,
            "The online service is offline."
        );
        match self {
            Resource::Host(expected) => {
                let current = snapshot
                    .hosts
                    .iter()
                    .find(|h| h.host_id == expected.host_id && h.online())
                    .context("The online host is unavailable.")?;
                ensure!(
                    current.server_id == expected.server_id,
                    "The host identity changed. Choose the host again."
                );
                ensure!(
                    !download || current.features.iter().any(|f| f == "download"),
                    "The host does not support online downloads."
                );
                current.node_id.clone().context("Missing host node")
            }
            Resource::Shared(expected) => {
                let current = snapshot
                    .shares
                    .iter()
                    .find(|entry| entry.same_scope(expected) && entry.state == "online")
                    .context("This share is offline or no longer available.")?;
                Ok(current.node_id.clone())
            }
        }
    }
    pub fn share(&self) -> Option<&Share> {
        match self {
            Self::Shared(share) => Some(share),
            _ => None,
        }
    }
}

impl Remote {
    pub fn name(&self) -> String {
        match &self.resource {
            Resource::Host(h) => h.name.clone(),
            Resource::Shared(s) => format!("Shared · {}", s.display_name),
        }
    }
    pub fn owns(&self, host_id: &str) -> bool {
        matches!(&self.resource, Resource::Host(h) if h.host_id==host_id)
    }
    pub fn share(&self) -> Option<&Share> {
        self.resource.share()
    }
    pub fn server_key(&self, server_id: &str) -> Result<String> {
        ensure!(!server_id.is_empty(), "Missing online host identity.");
        match &self.resource {
            Resource::Host(host) => {
                ensure!(
                    Some(server_id) == host.server_id.as_deref(),
                    "The online host identity has changed. Choose the host again."
                );
                Ok(server_id.to_owned())
            }
            Resource::Shared(s) => Ok(format!(
                "shared:{}:{}:{}",
                self.account.center, s.share_id, server_id
            )),
        }
    }
}

pub(super) struct Invitation {
    id: Uuid,
    recipient: Value,
    reply: oneshot::Sender<Result<String>>,
}
fn recipient(contact: &str) -> Result<Value> {
    let contact = contact.trim();
    ensure!(
        !contact.is_empty()
            && contact != "@"
            && contact.matches('@').count() <= 1
            && contact.chars().count() <= 320
            && !contact.chars().any(|c| c.is_whitespace() || c.is_control()),
        "Enter an email address or username."
    );
    if contact.contains('@') && !contact.starts_with('@') {
        ensure!(!contact.ends_with('@'), "Enter a valid email address.");
        Ok(json!({"email":contact}))
    } else {
        Ok(json!({"username":contact.trim_start_matches('@')}))
    }
}
impl Account {
    pub fn shared(&self, share: Share) -> Remote {
        Remote {
            account: self.clone(),
            resource: Resource::Shared(Arc::new(share)),
        }
    }
    pub fn registered(&self, server_id: &str) -> bool {
        let snapshot = self.state.borrow();
        !*self.cancel.borrow()
            && snapshot.phase == Phase::Online
            && snapshot
                .hosts
                .iter()
                .any(|h| h.online() && h.server_id.as_deref() == Some(server_id))
    }
    pub async fn invite(&self, server_id: &str, id: Uuid, contact: &str) -> Result<String> {
        ensure!(
            self.registered(server_id),
            "Sign in to the account that owns this host."
        );
        let (reply, response) = oneshot::channel();
        self.invitations
            .try_send(Invitation {
                id,
                recipient: recipient(contact)?,
                reply,
            })
            .map_err(|_| anyhow::anyhow!("Invitation unavailable or already in progress."))?;
        let url = response
            .await
            .context("Account changed while creating an invitation.")??;
        ensure!(self.registered(server_id), "The host or account changed.");
        Ok(url)
    }
}

fn link(center: &str, data: &Value) -> Result<String> {
    let token = data["token"].as_str().unwrap_or_default();
    ensure!(
        token.len() == 64
            && token
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
        "The account service returned an invalid invitation."
    );
    let mut url = Url::parse(center)?.join("/dash/share-invite")?;
    url.set_fragment(Some(token));
    Ok(url.to_string())
}

pub(super) async fn serve(access: auth::Access, requests: Receiver<Invitation>) {
    while let Ok(invitation) = requests.recv().await {
        if invitation.reply.is_closed() {
            continue;
        }
        let path = format!("/v1/shares/{}/invitations", invitation.id);
        let result = access
            .api(&path, Method::POST, Some(invitation.recipient))
            .await
            .and_then(|data| link(&access.center, &data));
        let _ = invitation.reply.send(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invitation_requires_one_contact_and_an_opaque_fragment() {
        assert_eq!(recipient(" @alice ").unwrap(), json!({"username":"alice"}));
        assert_eq!(
            recipient("a@example.test").unwrap(),
            json!({"email":"a@example.test"})
        );
        for invalid in ["", "@", "friend@", "a b", "a@b@c", "@@", "@a@b"] {
            assert!(recipient(invalid).is_err());
        }
        let token = "a".repeat(64);
        assert_eq!(
            link("https://example.org/api", &json!({"token":token})).unwrap(),
            format!("https://example.org/dash/share-invite#{token}")
        );
        assert!(link("https://example.org/api", &json!({"token":"not-a-link"})).is_err());
    }
}
