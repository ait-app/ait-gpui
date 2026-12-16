use super::*;
use draft::{Binding as Repository, GithubDraft, PrivateKey, mention};

fn scope(method: &'static str) -> Setup {
    Setup {
        method,
        host: "host".into(),
        workspace: "w".into(),
        tab: Uuid::new_v4(),
        builtin: "builtin".into(),
    }
}

const KEY: &str = "-----BEGIN PRIVATE KEY-----\nZml4dHVyZQ==\n-----END PRIVATE KEY-----\n";

#[test]
fn repository_bindings_keep_paths_and_sender_scope_explicit() {
    let mut d = GithubDraft::new(scope(CONFIGURE), None).unwrap();
    d.app = "Iv1.offline".into();
    for bad in ["", "owner", "../test", "a/..", "a/b/c", "a/b ?", "a/"] {
        assert!(Repository::new("p", bad, "dev").is_err(), "{bad}")
    }
    for bad in ["", ",  ,", "dev *", "someone/else", "dev\n@other", "?"] {
        assert!(Repository::new("p", "org/repo", bad).is_err(), "{bad}")
    }
    assert!(Repository::new("p", "org/repo", &"a ".repeat(257)).is_err());
    let row = Repository::new("p", "org/repo", "dev-1, dev2\nuser").unwrap();
    assert_eq!(row.allowed_senders, ["dev-1", "dev2", "user"]);
    d.add(row.clone(), None).unwrap();
    assert!(
        d.add(Repository::new("q", "ORG/Repo", "other").unwrap(), None)
            .is_err()
    );
    d.add(row, Some(0)).unwrap();
    assert!(d.check(|p| p == "q").is_err());
    assert!(d.check(|p| p == "p").is_ok());
    assert_eq!(mention(" @my-robot[Bot] "), "my-robot");
}

#[test]
fn key_import_bounds_input_and_rejects_unrelated_files() {
    let dir = tempfile::tempdir().unwrap();
    assert!(PrivateKey::read(dir.path()).is_err());
    let path = dir.path().join("example.pem");
    for value in [
        "",
        "a token",
        "-----BEGIN PRIVATE KEY-----\na\n-----END RSA PRIVATE KEY-----",
        &"X".repeat(16385),
        &KEY.repeat(2),
    ] {
        std::fs::write(&path, value).unwrap();
        assert!(PrivateKey::read(&path).is_err())
    }
    for value in [
        KEY.to_owned(),
        KEY.replace('\n', "\r\n"),
        KEY.replace("PRIVATE KEY", "RSA PRIVATE KEY"),
    ] {
        std::fs::write(&path, value).unwrap();
        assert!(PrivateKey::read(&path).is_ok())
    }
}

#[test]
fn github_create_separates_key_upload_and_host_references() {
    let mut d = GithubDraft::new(scope(CONFIGURE), None).unwrap();
    d.app = "108".into();
    assert!(d.check_app().is_err());
    d.app = "Iv1.local".into();
    d.chinese = true;
    d.add(Repository::new("p", "a/b", "dev").unwrap(), None)
        .unwrap();
    d.check(|_| true).unwrap();
    assert!(d.params(None).is_err());
    let result = d.params(PrivateKey::parse(KEY.into()).ok()).unwrap();
    assert_eq!(
        result,
        json!({"workspaceId":"w","channelId":d.id,"enabled":true,"clientId":"Iv1.local","privateKey":KEY,
        "repositories":[{"fullName":"a/b","projectId":"p","allowedSenders":["dev"]}],"editing":false,"statusLanguage":"zh-cn"})
    );

    d.scope = scope(GITHUB);
    d.app = "100".into();
    d.install = "200".into();
    d.mention = mention("@test");
    d.reference = "env:AIT_SERVER_CREDENTIAL_STORED_DEMO".into();
    assert!(d.check_app().is_err());
    d.reference = "env:AIT_SERVER_CREDENTIAL_APP".into();
    d.check(|_| true).unwrap();
    assert!(d.params(PrivateKey::parse(KEY.into()).ok()).is_err());
    let result = d.params(None).unwrap();
    assert!(result.get("privateKey").is_none());
    assert_eq!(result["config"]["kind"], "github");
    assert_eq!(result["config"]["privateKeyRef"], d.reference);
    assert_eq!(
        result["config"]["webhookSecretRef"],
        format!(
            "env:AIT_SERVER_CREDENTIAL_STORED_{}",
            d.id.simple().to_string().to_ascii_uppercase()
        )
    );
}

#[test]
fn editing_github_reuses_keys_and_detects_stale_channels() {
    let id = Uuid::new_v4();
    let original = json!({"kind":"github","appId":"100","installationId":"222","privateKeyRef":"env:AIT_SERVER_CREDENTIAL_APP",
        "mention":"demo","webhookSecretRef":"env:AIT_SERVER_CREDENTIAL_STORED_DEMO",
        "repositories":[{"fullName":"a/b","projectId":"p","allowedSenders":["dev"]}]});
    for method in [CONFIGURE, UPDATE] {
        let d = GithubDraft::new(scope(method), Some((id, &original, false))).unwrap();
        d.check(|p| p == "p").unwrap();
        let data = d.params(None).unwrap();
        assert!(data.get("privateKey").is_none());
        assert_eq!(data["enabled"], false);
        if method == UPDATE {
            assert_eq!(data["config"], original)
        } else {
            assert_eq!(data["editing"], true);
            assert_eq!(data["clientId"], "100")
        }
        let mut row = json!({"id":id,"enabled":false,"config":original});
        let matches = |channel: &Value| d.matches_current(&json!({"channels":[channel]}));
        assert!(matches(&row));
        row["enabled"] = json!(true);
        assert!(!matches(&row));
        row["enabled"] = json!(false);
        row["deleted"] = json!(true);
        assert!(!matches(&row));
        row["deleted"] = json!(false);
        row["config"]["repositories"][0]["allowedSenders"] = json!(["other"]);
        assert!(!matches(&row))
    }
}

#[test]
fn receipt_requires_matching_operation_identity_and_safe_url() {
    let id = Uuid::new_v4();
    let endpoint = "https://service.example/events/id";
    let mut webhook = json!({"state":"created","channel":{"id":id,"config":{"kind":"webhook","url":endpoint}},"secret":"offline"});
    assert!(
        ResultKind::Webhook
            .parse(scope(WEBHOOK), webhook.clone())
            .unwrap()
            .is_some()
    );
    assert!(
        ResultKind::Rotated
            .parse(scope(ROTATE), webhook.clone())
            .is_err()
    );
    for bad in [
        "http://service.example/events",
        "file:///tmp/file",
        "https://user:token@example.com/event",
        "https://e.test/?token=secret",
        "https://e.test/#private",
        "https://e.test/\n",
        "https://e.test/'",
    ] {
        webhook["channel"]["config"]["url"] = json!(bad);
        assert!(
            ResultKind::Webhook
                .parse(scope(WEBHOOK), webhook.clone())
                .is_err(),
            "{bad}"
        );
    }
    let mut rotate = json!({"state":"rotated","url":"http://[::1]/event","secret":"offline"});
    assert!(
        ResultKind::Rotated
            .parse(scope(ROTATE), rotate.clone())
            .unwrap()
            .is_some()
    );
    for bad in ["", "has space", "two\nlines"] {
        rotate["secret"] = json!(bad);
        assert!(
            ResultKind::Rotated
                .parse(scope(ROTATE), rotate.clone())
                .is_err()
        );
    }
    let mut github = json!({"state":"created","url":endpoint,"channel":{"id":id,"config":{"kind":"github"}},"secret":"offline"});
    assert!(
        ResultKind::Github(Uuid::new_v4())
            .parse(scope(CONFIGURE), github.clone())
            .is_err()
    );
    assert!(
        ResultKind::Github(id)
            .parse(scope(CONFIGURE), github.clone())
            .unwrap()
            .is_some()
    );
    github["state"] = json!("updated");
    assert!(
        ResultKind::Edited(id)
            .parse(scope(CONFIGURE), github)
            .unwrap()
            .is_none()
    );
    let failure = json!({"state":"failed","reason":"leaked response"});
    assert!(
        !ResultKind::Webhook
            .parse(scope(WEBHOOK), failure)
            .err()
            .unwrap()
            .contains("leaked")
    );
}
