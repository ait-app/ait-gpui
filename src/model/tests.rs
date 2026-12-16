use super::*;

#[test]
fn snapshot_changes_and_late_events() {
    let mut table = Table::<Workspace>::default();
    table.sync(&json!({"sync":{"generation":"a","mode":"snapshot","headSeq":2},"entries":[{"id":"w","name":"first"},{"id":"old"}]})).unwrap();
    table.sync(&json!({"sync":{"generation":"a","mode":"changes","headSeq":4,"removals":[{"id":"old","seq":3}]},"entries":[{"id":"x"}]})).unwrap();
    assert!(table.rows.contains_key("w"));
    assert!(!table.rows.contains_key("old"));
    table.apply(
        &json!({"generation":"a","seq":5,"kind":"upsert","workspace":{"id":"w","name":"new"}}),
    );
    table.apply(&json!({"generation":"a","seq":4,"kind":"remove","id":"w"}));
    assert_eq!(table.rows["w"].title(), "new");
    assert_eq!(table.cursor(), json!({"generation":"a","afterSeq":5}));
    table.sync(&json!({"sync":{"generation":"b","mode":"snapshot","headSeq":1},"entries":[{"id":"replacement"}]})).unwrap();
    table.apply(&json!({"generation":"a","seq":55,"kind":"remove","id":"replacement"}));
    assert_eq!(table.rows.len(), 1);
    assert!(table.rows.contains_key("replacement"));
}

#[test]
fn a_stream_racing_history_is_neither_lost_nor_duplicated() {
    let mut timeline = Timeline::default();
    let frame = json!({"seq":3,"epoch":"a","event":{"type":"timeline","item":{"type":"assistant_message","text":"new"}}});
    assert!(!timeline.stream(&frame));
    let tail = json!({"epoch":"a","entries":[{"seqStart":2,"seqEnd":2,"item":{"type":"user_message","text":"question"}}],"hasOlder":true});
    timeline.merge(&tail, false);
    assert!(!timeline.stream(&frame));
    assert_eq!(timeline.entries.len(), 2);
    assert_eq!(timeline.entries[1].body(), "new");
    assert_eq!(timeline.cursor(), Some(json!({"epoch":"a","seq":2})));
    let older =
        json!({"epoch":"a","entries":[{"seqStart":1,"seqEnd":1,"item":{"type":"notification"}}]});
    timeline.merge(&older, true);
    assert_eq!(timeline.entries.len(), 3);
    assert!(!timeline.older);
    assert!(timeline.stream(&json!({"seq":1,"epoch":"b","event":{"type":"timeline"}})));
    timeline.merge(&json!({"epoch":"b","entries":[]}), false);
    assert!(timeline.entries.is_empty());
}

#[test]
fn repeated_tool_updates_replace_in_place() {
    let mut timeline = Timeline::default();
    for (seq, status) in [(4, "running"), (5, "completed")] {
        timeline.stream(&json!({"seq":seq,"epoch":"a","event":{"type":"timeline","item":{"type":"tool_call","callId":"a","status":status}}}));
    }
    assert_eq!(timeline.entries.len(), 1);
    assert_eq!(timeline.entries[0].item["status"], "completed");
}

#[test]
fn retries_reuse_receipts_until_the_draft_changes() {
    let workspace = Workspace {
        id: "w".into(),
        cwd: "/repo".into(),
        ..Default::default()
    };
    let selection = Selection::for_provider(
        &json!({"provider":"claude","defaultModeId":"default","models":[{"id":"fable","defaultThinkingOptionId":"high","isDefault":true}]}),
    );
    let mut draft = Draft {
        text: "hello".into(),
        system_prompt: "Check all tests.".into(),
        ..Default::default()
    };
    let create = draft.message(&workspace, &selection, None, None);
    assert_eq!(create.0, "agent.create");
    assert_eq!(create.1["config"]["systemPrompt"], "Check all tests.");
    assert_eq!(create.1["config"]["thinkingOptionId"], "high");
    assert_eq!(create, draft.message(&workspace, &selection, None, None));
    draft.changed();
    let follow = draft.message(&workspace, &selection, Some("agent"), Some("queue"));
    assert_ne!(create.1["clientMessageId"], follow.1["messageId"]);
    assert_eq!(
        follow,
        draft.message(&workspace, &selection, Some("agent"), Some("queue"))
    );
    assert_eq!(follow.1["activeTurnBehavior"], "queue");
    assert!(follow.1.get("config").is_none());
}

#[test]
fn suggestions_follow_the_active_turn_and_host_preferences() {
    let mut agent = Agent {
        provider: "codex".into(),
        ..Default::default()
    };
    agent.runtime_info = json!({"extra":{"promptSuggestion":"  Next step\nline 2  "}});
    assert_eq!(agent.suggestion(&Value::Null), Some("Next step\nline 2"));
    assert_eq!(
        agent.suggestion(&json!({"providers":{"codex":{"promptSuggestions":false}}})),
        None
    );
    assert_eq!(agent.suggestion(&json!({"promptSuggestions":false})), None);
    agent.status = "running".into();
    assert_eq!(agent.suggestion(&Value::Null), None);
    agent.status = "idle".into();
    agent.runtime_info["extra"]["promptSuggestion"] = json!("x".repeat(2001));
    assert_eq!(agent.suggestion(&Value::Null), None);
}

#[test]
fn workspace_references_include_only_host_relative_paths_and_valid_ranges() {
    let reference = Attachment::workspace("./src/changed file.rs", Some((2, 5))).unwrap();
    assert_eq!(
        reference.payload,
        json!({"title":"changed file.rs","type":"text","mimeType":"text/plain",
        "text":"Workspace file: src/changed file.rs\nLines: 2-5"})
    );
    assert!(reference.file.is_none());
    for path in [
        "",
        "/tmp/file",
        "../secret",
        "a/../../b",
        "C:\\Documents\\outside",
        "a\nLines: 2",
    ] {
        assert!(Attachment::workspace(path, None).is_none());
    }
    assert!(Attachment::workspace("ok.txt", Some((5, 2))).is_none());
}
