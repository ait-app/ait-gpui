//! A bookmark in preferences contains no API token. The key used to look
//! up the credential is bound to the original address and server identity.
//! Editing a bookmark cannot redirect its stored token to another address.
use super::Endpoint;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedHost {
    pub name: String,
    pub uri: String,
    pub server_id: String,
    slot: String,
}

impl SavedHost {
    pub fn new(name: &str, endpoint: &Endpoint, server_id: &str) -> Result<Self> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 80 && !name.contains(char::is_control),
            "Use a name between 1 and 80 characters."
        );
        ensure!(
            !server_id.is_empty(),
            "Wait for the host to finish connecting."
        );
        let uri = endpoint.uri();
        ensure!(
            !name.contains(&endpoint.token) && !uri.contains(&endpoint.token),
            "Do not put the API token in the name or address."
        );
        Ok(Self {
            name: name.to_owned(),
            uri: uri.to_owned(),
            server_id: server_id.to_owned(),
            slot: uuid::Uuid::new_v4().to_string(),
        })
    }

    pub fn key(&self) -> String {
        let mut hash = Sha256::new();
        for part in [&self.slot, &self.server_id, &self.uri] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        format!("ait-gpui-{:x}.invalid", hash.finalize())
    }

    pub fn restore(&self, account: &str, secret: &[u8]) -> Result<Endpoint> {
        ensure!(
            account == self.server_id,
            "Saved host identity does not match this connection."
        );
        let mut endpoint = Endpoint::direct(&self.uri, std::str::from_utf8(secret)?)?;
        endpoint.expected_server = Some(self.server_id.clone());
        Ok(endpoint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_separate_and_bound_to_the_server_and_route() {
        let secret = "a".repeat(48);
        for uri in [
            "wss://host.example:7343/proxy/v1/ws",
            "ssh://user@[::1]:22?daemonPort=8111",
            "ssh://office",
            "lab:7316",
        ] {
            let endpoint = Endpoint::direct(uri, &secret).unwrap();
            let host = SavedHost::new("Office", &endpoint, "host-id").unwrap();
            let data = serde_json::to_string(&host).unwrap();
            assert!(!data.contains(&secret));
            let mut read: SavedHost = serde_json::from_str(&data).unwrap();
            assert_eq!(read.key(), host.key());
            read.name = "Work".into();
            assert_eq!(read.key(), host.key());
            let restored = read.restore("host-id", secret.as_bytes()).unwrap();
            assert_eq!(restored.uri(), endpoint.uri());
            assert_eq!(restored.token, endpoint.token);
            assert_eq!(restored.cleartext_remote(), uri == "lab:7316");
            assert!(restored.verify_server("host-id").is_ok());
            assert!(restored.verify_server("other-host").is_err());
            assert!(read.restore("wrong host", secret.as_bytes()).is_err());
            read.uri = "ws://example.test".into();
            assert_ne!(read.key(), host.key());
            read.uri = host.uri.clone();
            read.server_id = "replacement".into();
            assert_ne!(read.key(), host.key());
            assert!(SavedHost::new(&secret, &endpoint, "host-id").is_err());
        }
    }
}
