//! One explicit machine enrollment. The desktop access token stays in
//! the account task. Only a short-lived, single-use code reaches aitd.
use super::{Account, DEFAULT_CENTER, GLOBAL_CENTER, Phase, auth};
use anyhow::{Context, Result, ensure};
use async_channel::Receiver;
use chrono::{TimeDelta, Utc};
use reqwest::Method;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use uuid::Uuid;

pub(super) struct Request {
    server: String,
    platform: String,
    name: String,
    reply: oneshot::Sender<Result<Value>>,
}

impl Account {
    pub fn supports_enrollment(&self) -> bool {
        matches!(self.center.as_str(), DEFAULT_CENTER | GLOBAL_CENTER)
    }
    pub async fn authorize_host(
        &self,
        server: String,
        platform: String,
        name: String,
    ) -> Result<Value> {
        ensure!(
            self.supports_enrollment(),
            "Sign in to an official Ait service to authorize this machine."
        );
        self.device_request(server, platform, name).await
    }
    pub(super) async fn device_request(
        &self,
        server: String,
        platform: String,
        name: String,
    ) -> Result<Value> {
        ensure!(
            self.snapshot().phase == Phase::Online && !*self.cancel.borrow(),
            "Sign in first."
        );
        ensure!(
            Uuid::parse_str(&server).is_ok()
                && [&platform, &name]
                    .iter()
                    .all(|s| !s.trim().is_empty() && s.chars().count() <= 320),
            "Invalid local host identity."
        );
        let (reply, response) = oneshot::channel();
        self.requests
            .try_send(Request {
                server,
                platform,
                name,
                reply,
            })
            .map_err(|_| anyhow::anyhow!("Machine authorization unavailable or in progress."))?;
        response
            .await
            .context("Account changed during authorization.")?
    }
}
pub(super) async fn serve(access: auth::Access, requests: Receiver<Request>) {
    while let Ok(req) = requests.recv().await {
        if req.reply.is_closed() {
            continue;
        }
        let result = authorize(&access, &req).await;
        let _ = req.reply.send(result);
    }
}
fn validate(codes: &Value) -> Result<(i64, u64)> {
    let expiry = codes["expires_in"].as_i64().unwrap_or_default();
    let interval = codes["interval"].as_u64().unwrap_or_default();
    let device = codes["device_code"].as_str().unwrap_or_default();
    let user = codes["user_code"].as_str().unwrap_or_default();
    let hex = |s: &str, len| s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit());
    ensure!(
        (1..=600).contains(&expiry)
            && (5..=300).contains(&interval)
            && hex(device, 64)
            && user.len() == 14
            && user.split('-').all(|part| hex(part, 4)),
        "The service returned an invalid device authorization."
    );
    Ok((expiry, interval))
}
async fn authorize(access: &auth::Access, req: &Request) -> Result<Value> {
    let started = Utc::now();
    let body = json!({"client_id":"ait-daemon","machine":{
        "server_id":req.server,"display_name":req.name,"platform":req.platform,"app_version":env!("CARGO_PKG_VERSION")
    }});
    let codes = auth::request(
        &access.client,
        format!("{}/v1/auth/device/authorize", access.center),
        None,
        Method::POST,
        Some(body),
    )
    .await?;
    let (expiry, interval) = validate(&codes)?;
    let expires_at = started + TimeDelta::seconds(expiry);
    ensure!(
        expires_at > Utc::now() && !req.reply.is_closed(),
        "Device authorization expired or cancelled."
    );
    access
        .api(
            "/v1/auth/device/approve",
            Method::POST,
            Some(json!({"user_code":codes["user_code"]})),
        )
        .await?;
    ensure!(expires_at > Utc::now(), "Machine authorization expired.");
    Ok(
        json!({"kind":"device_code","device_code":codes["device_code"],"user_code":codes["user_code"],
        "request_id":Uuid::new_v4().to_string(),"expires_at":expires_at.to_rfc3339_opts(chrono::SecondsFormat::Millis,true),
        "interval":interval}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_or_excessively_long_device_grants() {
        let codes = json!({"device_code":"a".repeat(64),"user_code":"12ab-34cd-56ef","interval":5,"expires_in":600});
        assert!(validate(&codes).is_ok());
        for (field, invalid) in [
            ("device_code", json!("short")),
            ("user_code", json!("bad")),
            ("interval", json!(2)),
            ("expires_in", json!(601)),
        ] {
            let mut data = codes.clone();
            data[field] = invalid;
            assert!(validate(&data).is_err());
        }
    }
}
