pub mod pi;
pub mod speech;

use serde::{Deserialize, Serialize};
use speech::{Kind, Model, Worker};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoicePreferences {
    pub asr_model: String,
    pub tts_model: String,
    pub asr_enabled: bool,
    pub tts_enabled: bool,
    pub voice: Option<String>,
}

impl Default for VoicePreferences {
    fn default() -> Self {
        Self {
            asr_model: "qwen3-asr-0.6b".into(),
            tts_model: "qwen3-tts-0.6b".into(),
            asr_enabled: false,
            tts_enabled: false,
            voice: None,
        }
    }
}

fn preferences_path() -> Result<PathBuf, String> {
    let root = std::env::var_os("APPDATA").ok_or("APPDATA is not set")?;
    Ok(PathBuf::from(root).join("PiFreefall").join("voice.toml"))
}

impl VoicePreferences {
    pub fn load(models: &[Model]) -> Result<Self, String> {
        Self::read(&preferences_path()?, models)
    }

    fn read(path: &Path, models: &[Model]) -> Result<Self, String> {
        let prefs: Self = match fs::read_to_string(path) {
            Ok(data) => toml::from_str(&data).map_err(|e| e.to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => return Err(e.to_string()),
        };
        prefs.validate(models)?;
        Ok(prefs)
    }

    fn validate(&self, models: &[Model]) -> Result<(), String> {
        for (id, kind) in [
            (&self.asr_model, Kind::Recognition),
            (&self.tts_model, Kind::Synthesis),
        ] {
            if !models.iter().any(|m| m.kind == kind && m.id == *id) {
                return Err(format!("Unknown {kind:?} model: {id}"));
            }
        }
        Ok(())
    }

    pub fn save(&self) -> Result<(), String> {
        self.validate(&speech::catalog()?)?;
        if self.asr_enabled {
            Worker::start(&self.asr_model, Kind::Recognition)?;
        }
        if self.tts_enabled {
            let worker = Worker::start(&self.tts_model, Kind::Synthesis)?;
            if let Some(voice) = &self.voice
                && !worker.voices().contains(voice)
            {
                return Err(format!("Unknown voice: {voice}"));
            }
        }
        self.write(&preferences_path()?).map_err(|e| e.to_string())
    }

    fn write(&self, path: &Path) -> std::io::Result<()> {
        let data = toml::to_string(self).map_err(std::io::Error::other)?;
        fs::create_dir_all(path.parent().unwrap())?;
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&temp, data)?;
        fs::rename(temp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_round_trip_and_reject_swapped_models() {
        let models = [
            ("qwen3-asr-0.6b", Kind::Recognition),
            ("qwen3-tts-0.6b", Kind::Synthesis),
            ("other:q4", Kind::Recognition),
        ]
        .map(|(id, kind)| Model {
            id: id.into(),
            kind,
            installed: false,
        });
        let path = std::env::temp_dir().join(format!("freefall-{}.toml", std::process::id()));
        let mut prefs = VoicePreferences::default();
        prefs.write(&path).unwrap();
        assert_eq!(VoicePreferences::read(&path, &models).unwrap(), prefs);
        prefs.asr_model = "other:q4".into();
        prefs.tts_enabled = true;
        prefs.voice = Some("ono_anna".into());
        prefs.write(&path).unwrap();
        assert_eq!(VoicePreferences::read(&path, &models).unwrap(), prefs);
        std::mem::swap(&mut prefs.asr_model, &mut prefs.tts_model);
        prefs.write(&path).unwrap();
        assert!(VoicePreferences::read(&path, &models).is_err());
        fs::remove_file(path).unwrap();
    }
}
