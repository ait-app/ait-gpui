//! A workspace has at most one current bot. Its built-in channel id changes
//! when it is removed and set up again, even in the same workspace.
use super::{Selection, Value, array, json, text};
use std::collections::BTreeMap;

pub const BOT_PAGE: u64 = 25;

#[derive(Default)]
pub struct Bot {
    pub info: Value,
    pub chats: Vec<Value>,
    pub selected: String,
    pub turns: BTreeMap<u64, Value>,
}

impl Bot {
    pub fn channel(&self) -> &str {
        self.info["builtinChannelId"].as_str().unwrap_or("")
    }
    pub fn active(&self) -> bool {
        !self.channel().is_empty() && self.info["state"]["kind"] == "active"
    }
    pub fn install(&mut self, bot: Value) {
        if bot["builtinChannelId"] != self.info["builtinChannelId"] || bot.is_null() {
            *self = Self::default();
        }
        self.info = bot;
    }
    pub fn select(&mut self, id: &str) {
        if self.selected != id {
            self.selected = id.to_owned();
            self.turns.clear();
        }
    }
    pub fn conversation(&self) -> Option<&Value> {
        self.chats.iter().find(|c| c["id"] == self.selected)
    }
    pub fn builtin(&self) -> bool {
        self.conversation()
            .is_some_and(|c| c["channelId"] == self.channel())
    }
    pub fn conversations(&mut self, chats: Vec<Value>) {
        self.chats = chats;
        if self.conversation().is_none() {
            let builtin = self
                .chats
                .iter()
                .find(|c| c["channelId"] == self.channel())
                .map(|c| text(c, "id"))
                .unwrap_or_default();
            self.select(&builtin);
        }
    }
    pub fn next(&self) -> u64 {
        self.conversation()
            .and_then(|c| c["nextSequence"].as_u64())
            .unwrap_or(1)
    }
    pub fn working(&self) -> bool {
        self.turns.values().any(pending_turn)
    }
    /// History is oldest-first and the cursor is exclusive. Re-read a pending
    /// turn while it streams and avoid walking a large history on first open.
    pub fn after(&self, earlier: bool) -> u64 {
        if earlier {
            return self.first().saturating_sub(BOT_PAGE + 1);
        }
        if let Some((seq, _)) = self.turns.iter().find(|(_, t)| pending_turn(t)) {
            return seq.saturating_sub(1);
        }
        self.turns.last_key_value().map_or_else(
            || self.next().saturating_sub(BOT_PAGE + 1),
            |(seq, _)| seq.saturating_sub(1),
        )
    }
    pub fn first(&self) -> u64 {
        self.turns.first_key_value().map_or(1, |(&seq, _)| seq)
    }
    pub fn merge(&mut self, payload: &Value) {
        for turn in array(payload, "turns") {
            if let Some(sequence) = turn["sequence"].as_u64()
                && sequence > 0
                && turn["conversationId"] == self.selected
                && !self.selected.is_empty()
                && turn["id"].is_string()
            {
                self.turns.insert(sequence, turn.clone());
            }
        }
    }
}

pub fn pending_turn(turn: &Value) -> bool {
    matches!(
        turn["status"].as_str(),
        Some("queued" | "sending" | "running" | "needs_approval")
    )
}

pub fn bot_reply(turn: &Value) -> String {
    let messages = array(turn, "messages")
        .iter()
        .filter_map(|m| m["text"].as_str().filter(|s| !s.is_empty()))
        .collect::<Vec<_>>();
    if messages.is_empty() {
        text(turn, "reply")
    } else {
        messages.join("\n\n")
    }
}

impl Selection {
    pub fn bot_execution(&self) -> Value {
        let present = |s: &String| (!s.trim().is_empty()).then(|| s.clone());
        json!({"provider":self.provider, "model":present(&self.model), "modeId":present(&self.mode),
            "thinking":present(&self.thinking)})
    }
    pub fn from_execution(value: &Value) -> Self {
        Self {
            provider: text(value, "provider"),
            model: text(value, "model"),
            mode: text(value, "modeId"),
            thinking: text(value, "thinking"),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_follows_pending_turns_and_resets_with_the_channel() {
        let mut bot = Bot::default();
        bot.install(json!({"builtinChannelId":"first","state":{"kind":"active"}}));
        bot.conversations(vec![
            json!({"channelId":"first","id":"builtin","nextSequence":101}),
            json!({"channelId":"telegram","id":"external"}),
        ]);
        assert_eq!(bot.after(false), 75);
        bot.merge(&json!({"turns":[
            {"id":"a","sequence":76,"status":"running","conversationId":"builtin"},
            {"id":"b","sequence":77,"status":"queued","conversationId":"builtin"},
            {"id":"x","sequence":78,"status":"completed","conversationId":"external"}
        ]}));
        assert!(bot.active() && bot.builtin() && bot.working());
        assert_eq!(bot.after(false), 75);
        assert_eq!(bot.after(true), 50);
        bot.install(json!({"builtinChannelId":"first","state":{"kind":"paused"}}));
        assert!(!bot.active());
        assert_eq!(bot.turns.len(), 2);
        bot.merge(&json!({"turns":[{"id":"a","sequence":76,"status":"completed","conversationId":"builtin","messages":[{"text":"A"},{"text":"B"}]}]}));
        assert_eq!(bot_reply(&bot.turns[&76]), "A\n\nB");
        assert_eq!(bot.after(false), 76);
        bot.select("external");
        assert!(bot.turns.is_empty() && !bot.builtin());
        bot.install(json!({"builtinChannelId":"replacement","state":{"kind":"active"}}));
        assert!(bot.selected.is_empty() && bot.chats.is_empty());
    }

    #[test]
    fn execution_uses_only_bot_schema_fields_and_defaults() {
        let selection = Selection {
            provider: "codex".into(),
            thinking: "high".into(),
            ..Default::default()
        };
        let wire = selection.bot_execution();
        assert_eq!(
            wire,
            json!({"provider":"codex","model":null,"thinking":"high","modeId":null})
        );
        assert_eq!(Selection::from_execution(&wire).thinking, "high");
    }
}
