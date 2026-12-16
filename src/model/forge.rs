//! Forge responses are untrusted repository content. Only known metadata
//! and validated HTTP(S) links become controls. Keep the logs in code blocks.
use super::{array, label, text};
use serde_json::{Value, json};
use std::fmt::Write;

fn positive(v: &Value) -> Option<u64> {
    v.as_u64().filter(|n| *n > 0)
}

pub fn timeline_target(pr: &Value) -> Option<Value> {
    let owner = pr["repoOwner"].as_str().filter(|s| !s.is_empty())?;
    let repo = pr["repoName"].as_str().filter(|s| !s.is_empty())?;
    Some(json!({"repoOwner":owner,"repoName":repo,"prNumber":positive(&pr["number"])?}))
}

pub fn check_target(pr: &Value, check: &Value) -> Option<Value> {
    let mut target = json!({});
    for key in ["checkRunId", "workflowRunId"] {
        if let Some(id) = positive(&check[key]) {
            target[key] = json!(id);
        }
    }
    if target == json!({}) {
        return None;
    }
    if let Some(n) = positive(&pr["number"]) {
        target["changeRequestNumber"] = json!(n);
    }
    for key in ["repoName", "repoOwner"] {
        if let Some(s) = pr[key].as_str().filter(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        }) {
            target[key] = json!(s);
        }
    }
    Some(target)
}

pub fn open_request(pr: &Value) -> bool {
    matches!(
        pr["state"].as_str().map(str::to_ascii_lowercase).as_deref(),
        Some("open" | "opened")
    ) && pr["isMerged"] != true
        && positive(&pr["number"]).is_some()
        && !text(pr, "headRefName").is_empty()
        && !text(pr, "baseRefName").is_empty()
}

/// Mutating RPCs resolve a PR by current checkout. Re-read after the
/// confirmation so an outdated dialog can't knowingly merge a different PR.
pub fn same_request(approved: &Value, fresh: &Value) -> bool {
    open_request(approved)
        && open_request(fresh)
        && [
            "forge",
            "projectPath",
            "repoName",
            "repoOwner",
            "url",
            "number",
            "headRefName",
            "baseRefName",
            "headSha",
            "isDraft",
            "mergeable",
            "checksStatus",
            "reviewDecision",
        ]
        .iter()
        .all(|key| approved[*key] == fresh[*key])
}

pub fn request_name(pr: &Value) -> String {
    let mut name = label(&text(pr, "title"), 170);
    if let Some(number) = positive(&pr["number"]) {
        name = format!("#{number}  {name}")
    }
    name
}

fn fenced(out: &mut String, data: &str) {
    if data.is_empty() {
        return;
    }
    let mut run = 0;
    let mut len = 2;
    for b in data.bytes() {
        if b == b'~' {
            run += 1;
            len = len.max(run)
        } else {
            run = 0
        }
    }
    let fence = "~".repeat(len + 1);
    let _ = writeln!(out, "\n{fence}\n{data}\n{fence}");
}

fn note_truncated(out: &mut String, limited: bool) {
    if limited {
        out.push_str("\n\n*The host returned a partial result.*\n");
    }
}

pub fn pull_summary(pr: &Value) -> String {
    let mut out = String::new();
    let state = if pr["isMerged"] == true {
        "Merged".to_string()
    } else if pr["isDraft"] == true {
        "Draft".to_string()
    } else {
        text(pr, "state")
    };
    let _ = writeln!(
        out,
        "**{state}**  ·  {}  →  {}\n",
        text(pr, "headRefName"),
        text(pr, "baseRefName")
    );
    if let Some(sha) = pr["headSha"].as_str().filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "Commit `{}`\n", label(sha, 12));
    }
    let _ = writeln!(
        out,
        "Review  {}  ·  Merge  {}\n",
        pr["reviewDecision"].as_str().unwrap_or("—"),
        pr["mergeable"].as_str().unwrap_or("—")
    );
    let checks = array(pr, "checks");
    let _ = writeln!(
        out,
        "**Checks**  ·  {}  ({})\n",
        pr["checksStatus"].as_str().unwrap_or("—"),
        checks.len()
    );
    for check in checks.iter().take(100) {
        let _ = writeln!(
            out,
            "- {}  ·  {}  {}",
            text(check, "status"),
            label(&text(check, "name"), 144),
            text(check, "duration")
        );
    }
    note_truncated(&mut out, checks.len() > 100);
    out.push('\n');
    out.push_str(&text(pr, "url"));
    out
}

pub fn review_summary(data: &Value) -> String {
    let mut out = String::new();
    let items = array(data, "items");
    if items.is_empty() {
        out.push_str("No review activity yet.");
    }
    for item in items {
        let who = label(&text(item, "author"), 80);
        let what = item["reviewState"]
            .as_str()
            .or_else(|| item["type"].as_str())
            .unwrap_or("Comment");
        let _ = writeln!(
            out,
            "**{who}**  ·  {what}  ·  {}\n",
            text(item, "createdAt")
        );
        let location = &item["location"];
        if let Some(path) = location["path"].as_str() {
            let line = positive(&location["line"])
                .map(|n| format!(":{n}"))
                .unwrap_or_default();
            let state = if location["isOutdated"] == true {
                "  ·  outdated"
            } else if location["isResolved"] == true || item["threadIsResolved"] == true {
                "  ·  resolved"
            } else {
                ""
            };
            let _ = writeln!(out, "{path}{line}{state}\n");
        }
        let _ = writeln!(out, "{}\n\n---\n", text(item, "body"));
        if out.len() > 384 * 1024 {
            break;
        }
    }
    let limited = data["truncated"] == true || out.len() > 384 * 1024;
    note_truncated(&mut out, limited);
    out
}

pub fn check_summary(check: &Value) -> String {
    let mut out = format!(
        "**{}**  ·  {}\n\n",
        text(check, "status"),
        text(check, "conclusion")
    );
    let output = &check["output"];
    for key in ["title", "summary", "text"] {
        if let Some(content) = output[key].as_str().filter(|s| !s.is_empty()) {
            let _ = writeln!(out, "{content}\n");
        }
    }
    for annotation in array(check, "annotations") {
        let _ = writeln!(
            out,
            "**{}**  ·  {}:{}  ·  {}\n",
            text(annotation, "annotationLevel"),
            text(annotation, "path"),
            annotation["startLine"],
            text(annotation, "title")
        );
        fenced(&mut out, &text(annotation, "message"));
        fenced(&mut out, &text(annotation, "rawDetails"));
    }
    for job in array(check, "failedJobs") {
        let _ = writeln!(
            out,
            "\n**{}**  ·  {}\n",
            text(job, "name"),
            text(job, "conclusion")
        );
        fenced(&mut out, &text(job, "logTail"));
        note_truncated(&mut out, job["logTruncated"] == true);
    }
    note_truncated(&mut out, check["truncated"] == true);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> Value {
        json!({"state":"OPEN","number":7,"repoName":"sample","repoOwner":"group","url":"https://example.test/pr/7","headRefName":"topic","baseRefName":"main","headSha":"111","checksStatus":"success"})
    }
    #[test]
    fn changing_checkout_review_or_checks_invalidates_consent() {
        let original = request();
        assert!(same_request(&original, &original));
        for k in [
            "state",
            "number",
            "url",
            "repoOwner",
            "headRefName",
            "baseRefName",
            "headSha",
            "checksStatus",
            "isDraft",
            "reviewDecision",
            "mergeable",
        ] {
            let mut fresh = original.clone();
            fresh[k] = json!("changed");
            assert!(!same_request(&original, &fresh), "{k}");
        }
        assert!(!same_request(&Value::Null, &Value::Null));
    }
    #[test]
    fn target_ids_are_positive_and_forge_specific() {
        let pr = request();
        assert_eq!(timeline_target(&pr).unwrap()["prNumber"], 7);
        assert!(check_target(&pr, &json!({"checkRunId":0})).is_none());
        let partial = json!({"repoName":"team/nested/project","number":13});
        let result = check_target(&partial, &json!({"workflowRunId":78})).unwrap();
        assert_eq!(result, json!({"workflowRunId":78,"changeRequestNumber":13}));
        assert!(timeline_target(&partial).is_none());
    }
    #[test]
    fn review_status_and_literal_job_log_survive_rendering() {
        let review = review_summary(
            &json!({"truncated":true,"items":[{"author":"Kim","body":"Check this","location":{"path":"file.rs","line":9,"isResolved":true}}]}),
        );
        for fragment in [
            "Kim",
            "Check this",
            "file.rs:9",
            "resolved",
            "partial result",
        ] {
            assert!(review.contains(fragment))
        }
        let check =
            check_summary(&json!({"failedJobs":[{"name":"test","logTail":"~~~\n# output"}]}));
        assert!(check.contains("~~~~\n~~~\n# output\n~~~~"));
    }
}
