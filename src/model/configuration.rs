//! A profile copies launch settings. Model presets remain linked to the
//! provider's library and own only reasoning and role-specific settings.
use super::{Selection, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftPreset {
    #[serde(default)]
    pub cwd: String,
    pub name: String,
    pub source: String,
    pub base_thinking_option_id: Option<String>,
    pub base_feature_values: BTreeMap<String, Value>,
}

pub fn role_feature(key: &str) -> bool {
    key.starts_with("modelRole.") || key.starts_with("modelFallback.")
}

impl Selection {
    pub fn profile(&self) -> Value {
        let mut profile = self.config("");
        profile.as_object_mut().unwrap().remove("cwd");
        profile["id"] = json!(uuid::Uuid::new_v4().to_string());
        profile
    }
    /// Leave unmentioned settings alone on a running agent.
    pub fn apply_profile(&mut self, profile: &Value) -> Value {
        self.clear_preset();
        let mut patch = json!({});
        for (field, key, value) in [
            ("model", "modelId", &mut self.model),
            ("modeId", "modeId", &mut self.mode),
            ("thinkingOptionId", "thinkingOptionId", &mut self.thinking),
        ] {
            if let Some(v) = profile[field].as_str().filter(|v| !v.is_empty()) {
                *value = v.to_owned();
                patch[key] = json!(v);
            }
        }
        if let Some(features) = profile["featureValues"]
            .as_object()
            .filter(|f| !f.is_empty())
        {
            self.features.extend(features.clone());
            patch["featureValues"] = json!(features);
        }
        patch
    }
    fn roles(&self) -> BTreeMap<String, Value> {
        self.features
            .iter()
            .filter(|(k, _)| role_feature(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
    pub fn as_preset(&self) -> Value {
        let mut preset = json!({"model":self.model,"featureValues":self.roles()});
        if !self.thinking.is_empty() {
            preset["thinkingOptionId"] = json!(self.thinking);
        }
        preset
    }
    pub fn apply_preset(&mut self, cwd: &str, preset: &Value) {
        self.clear_preset();
        self.preset = Some(Box::new(DraftPreset {
            cwd: cwd.to_owned(),
            name: text(preset, "name"),
            source: text(preset, "source"),
            base_thinking_option_id: (!self.thinking.is_empty()).then(|| self.thinking.clone()),
            base_feature_values: self.roles(),
        }));
        self.model = text(preset, "model");
        self.thinking = text(preset, "thinkingOptionId");
        self.features.retain(|k, _| !role_feature(k));
        if let Some(features) = preset["featureValues"].as_object() {
            for (k, v) in features {
                if role_feature(k) && k != "modelRole.default" {
                    self.features.insert(k.clone(), v.clone());
                }
            }
        }
    }
    pub fn clear_preset(&mut self) {
        if let Some(preset) = self.preset.take() {
            self.thinking = preset.base_thinking_option_id.unwrap_or_default();
            self.features.retain(|k, _| !role_feature(k));
            self.features.extend(preset.base_feature_values);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Draft, Workspace};
    #[test]
    fn profile_applies_only_explicit_fields() {
        let mut selection = Selection {
            provider: "codex".into(),
            mode: "standard".into(),
            ..Default::default()
        };
        let patch=selection.apply_profile(&json!({"name":"Analysis","model":"offline-model","featureValues":{"service_tier":"fast"},"systemPrompt":"ignore"}));
        assert_eq!(
            patch,
            json!({"modelId":"offline-model","featureValues":{"service_tier":"fast"}})
        );
        assert_eq!(selection.mode, "standard");
        let saved = selection.profile();
        assert_eq!(saved["provider"], "codex");
        assert!(saved.get("cwd").is_none());
        assert!(saved.get("systemPrompt").is_none());
    }
    #[test]
    fn preset_restores_owned_fields_and_preserves_other_features() {
        let mut selection = Selection {
            provider: "codex".into(),
            thinking: "low".into(),
            ..Default::default()
        };
        selection
            .features
            .insert("modelRole.review".into(), json!("old"));
        selection.features.insert("speed".into(), json!("fast"));
        let preset = json!({"source":"project","model":"model","name":"Offline","thinkingOptionId":"high",
            "featureValues":{"modelRole.review":"new","speed":"slow","permissions":"bypass"}});
        selection.apply_preset("/repo", &preset);
        assert_eq!(selection.features["modelRole.review"], "new");
        assert_eq!(selection.features["speed"], "fast");
        assert!(!selection.features.contains_key("permissions"));
        let mut draft = Draft::default();
        let ws = Workspace {
            cwd: "/repo".into(),
            ..Default::default()
        };
        let (_, params) = draft.message(&ws, &selection, None, None);
        assert_eq!(
            params["modelPreset"],
            json!({"name":"Offline","source":"project",
            "baseThinkingOptionId":"low","baseFeatureValues":{"modelRole.review":"old"}})
        );
        selection.clear_preset();
        assert_eq!(selection.thinking, "low");
        assert_eq!(selection.features["modelRole.review"], "old");
    }
}
