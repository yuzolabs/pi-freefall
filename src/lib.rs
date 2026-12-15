pub mod pi;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoicePreferences {
    pub asr_model: AsrModel,
    pub tts_model: TtsModel,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AsrModel {
    #[default]
    #[serde(rename = "qwen3-asr-0.6b")]
    Qwen3Asr06B,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TtsModel {
    #[default]
    #[serde(rename = "qwen3-tts-0.6b")]
    Qwen3Tts06B,
}

#[cfg(test)]
mod tests {
    use super::VoicePreferences;

    #[test]
    fn default_voice_models_round_trip_through_toml() {
        let preferences = VoicePreferences::default();
        let encoded = toml::to_string(&preferences).unwrap();
        let values: toml::Table = toml::from_str(&encoded).unwrap();
        assert_eq!(values["asr_model"].as_str(), Some("qwen3-asr-0.6b"));
        assert_eq!(values["tts_model"].as_str(), Some("qwen3-tts-0.6b"));
        assert_eq!(
            toml::from_str::<VoicePreferences>(&encoded).unwrap(),
            preferences
        );
    }

    #[test]
    fn defaults_missing_voice_models_from_toml() {
        let defaults = VoicePreferences::default();
        for partial in [
            "",
            r#"asr_model = "qwen3-asr-0.6b""#,
            r#"tts_model = "qwen3-tts-0.6b""#,
        ] {
            assert_eq!(
                toml::from_str::<VoicePreferences>(partial).unwrap(),
                defaults
            );
        }
    }

    #[test]
    fn rejects_swapped_voice_models() {
        let swapped = r#"
            asr_model = "qwen3-tts-0.6b"
            tts_model = "qwen3-asr-0.6b"
        "#;
        assert!(toml::from_str::<VoicePreferences>(swapped).is_err());
    }
}
