pub mod capture;
pub mod pi;
pub mod playback;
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
    let dir = match std::env::var_os("FREEFALL_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        Some(dir) => dir,
        None => {
            let root = std::env::var_os("APPDATA").ok_or("APPDATA is not set")?;
            PathBuf::from(root).join("PiFreefall")
        }
    };
    Ok(dir.join("voice.toml"))
}

impl VoicePreferences {
    pub fn current() -> Result<Self, String> {
        Self::read_unvalidated(&preferences_path()?)
    }

    pub fn load(models: &[Model]) -> Result<Self, String> {
        Self::read(&preferences_path()?, models)
    }

    fn read_unvalidated(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(data) => toml::from_str(&data).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn read(path: &Path, models: &[Model]) -> Result<Self, String> {
        let prefs = Self::read_unvalidated(path)?;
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

    #[test]
    fn read_unvalidated_and_current_handle_missing_saved_and_malformed_files() {
        struct EnvGuard {
            key: &'static str,
            prev: Option<std::ffi::OsString>,
        }
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                unsafe {
                    match &self.prev {
                        Some(val) => std::env::set_var(self.key, val),
                        None => std::env::remove_var(self.key),
                    }
                }
            }
        }

        let dir = std::env::temp_dir().join(format!("freefall-config-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let voice_path = dir.join("voice.toml");

        assert_eq!(
            VoicePreferences::read_unvalidated(&voice_path).unwrap(),
            VoicePreferences::default()
        );

        let _guard = EnvGuard {
            key: "FREEFALL_CONFIG_DIR",
            prev: std::env::var_os("FREEFALL_CONFIG_DIR"),
        };
        unsafe { std::env::set_var("FREEFALL_CONFIG_DIR", &dir) };
        assert_eq!(preferences_path().unwrap(), voice_path);
        assert_eq!(
            VoicePreferences::current().unwrap(),
            VoicePreferences::default()
        );

        let saved = VoicePreferences {
            asr_model: "custom-asr".into(),
            tts_model: "custom-tts".into(),
            asr_enabled: true,
            tts_enabled: true,
            voice: Some("ono_anna".into()),
        };
        saved.write(&voice_path).unwrap();
        assert_eq!(
            VoicePreferences::read_unvalidated(&voice_path).unwrap(),
            saved
        );
        assert_eq!(VoicePreferences::current().unwrap(), saved);

        fs::write(&voice_path, "asr_enabled = [not valid toml").unwrap();
        assert!(VoicePreferences::read_unvalidated(&voice_path).is_err());
        assert!(VoicePreferences::current().is_err());

        unsafe { std::env::set_var("FREEFALL_CONFIG_DIR", "") };
        assert_ne!(preferences_path().unwrap(), voice_path);

        let _ = fs::remove_dir_all(&dir);
    }
}
