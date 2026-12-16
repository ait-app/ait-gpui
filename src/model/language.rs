//! Ait language preferences. Follow the user's ordered system languages,
//! including on a graphical launch without LANG in the shell environment.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[serde(rename = "en")]
    English,
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "ja")]
    Japanese,
    #[serde(rename = "ko")]
    Korean,
    #[serde(rename = "es")]
    Spanish,
    #[serde(rename = "fr")]
    French,
    #[serde(rename = "pt-BR")]
    Portuguese,
    #[serde(rename = "ru")]
    Russian,
    #[serde(rename = "ar")]
    Arabic,
    #[default]
    #[serde(rename = "system", other)]
    System,
}

impl Language {
    pub const ALL: [Self; 10] = [
        Self::System,
        Self::Arabic,
        Self::English,
        Self::Spanish,
        Self::French,
        Self::Japanese,
        Self::Korean,
        Self::Portuguese,
        Self::Russian,
        Self::Chinese,
    ];

    pub fn native_name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Arabic => "العربية",
            Self::English => "English",
            Self::Spanish => "Español",
            Self::French => "Français",
            Self::Japanese => "日本語",
            Self::Korean => "한국어",
            Self::Portuguese => "Português brasileiro",
            Self::Russian => "Русский",
            Self::Chinese => "简体中文",
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Arabic => "ar",
            Self::English => "en",
            Self::Spanish => "es",
            Self::French => "fr",
            Self::Japanese => "ja",
            Self::Korean => "ko",
            Self::Portuguese => "pt-BR",
            Self::Russian => "ru",
            Self::Chinese => "zh-CN",
        }
    }

    pub fn resolve(self) -> Self {
        if self == Self::System {
            Self::preferred(sys_locale::get_locales())
        } else {
            self
        }
    }

    fn preferred(locales: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        for locale in locales {
            let code = locale
                .as_ref()
                .split(['.', '@'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .replace('_', "-");
            match code.split('-').next().unwrap_or_default() {
                "ar" => return Self::Arabic,
                "en" => return Self::English,
                "es" => return Self::Spanish,
                "fr" => return Self::French,
                "ja" => return Self::Japanese,
                "ko" => return Self::Korean,
                "ru" => return Self::Russian,
                "pt" if matches!(code.as_str(), "pt" | "pt-br") => return Self::Portuguese,
                "zh" if matches!(code.as_str(), "zh" | "zh-cn" | "zh-hans")
                    || code.starts_with("zh-hans-") =>
                {
                    return Self::Chinese;
                }
                _ => {}
            }
        }
        Self::English
    }
}

#[cfg(test)]
mod tests {
    use super::Language as L;
    #[test]
    fn selects_first_supported_locale_with_script_and_region() {
        assert_eq!(L::preferred(["it", "zh-Hans-SG", "en-GB"]), L::Chinese);
        assert_eq!(L::preferred(["zh_Hant_TW", "ja_JP.UTF-8"]), L::Japanese);
        assert_eq!(L::preferred(["pt-PT", "fr-FR"]), L::French);
        assert_eq!(L::preferred(["pt_BR"]), L::Portuguese);
        assert_eq!(L::preferred(["C.UTF-8", "de"]), L::English);
        assert_eq!(L::preferred(["ar-EG"]), L::Arabic);
        assert_eq!(L::Korean.resolve(), L::Korean);
    }
    #[test]
    fn stable_preference_round_trips() {
        for l in L::ALL {
            let value = serde_json::to_value(l).unwrap();
            assert_eq!(value, l.tag());
            assert_eq!(serde_json::from_value::<L>(value).unwrap(), l);
        }
        assert_eq!(serde_json::from_str::<L>("\"future\"").unwrap(), L::System);
    }
}
