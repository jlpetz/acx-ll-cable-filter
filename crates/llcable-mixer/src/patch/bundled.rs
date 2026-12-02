use std::path::{Path, PathBuf};

use super::Plugin;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Bundled {
    Equalizer,
    VoiceColour,
    Scream,
    Gain,
}

impl Bundled {
    pub const ALL: [Self; 4] = [Self::Equalizer, Self::VoiceColour, Self::Scream, Self::Gain];

    pub fn name(self) -> &'static str {
        match self {
            Self::Equalizer => "LLCable EQ",
            Self::VoiceColour => "Voice Colour",
            Self::Scream => "Scream",
            Self::Gain => "Gain",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Equalizer => "org.llcable.eq",
            Self::VoiceColour => "org.llcable.voice-colour",
            Self::Scream => "org.llcable.scream",
            Self::Gain => "org.noise-filter.gain",
        }
    }

    fn stored_path(self) -> PathBuf {
        Path::new("effects").join(format!("{}.clap", self.name()))
    }

    fn locate(self, exe: &Path) -> Result<PathBuf, String> {
        let dir = exe.parent().ok_or("Cannot find the mixer directory.")?;
        let stored = self.stored_path();
        if dir.ends_with("bin")
            && let Some(bundle) = dir.parent()
        {
            let file = bundle.join(&stored);
            if file.is_file() {
                return Ok(file);
            }
        }
        if dir.ends_with("debug") || dir.ends_with("release") {
            let dll = match self {
                Self::Equalizer => "llcable_eq.dll",
                Self::VoiceColour => "voice_colour.dll",
                Self::Scream => "scream.dll",
                Self::Gain => "gain.dll",
            };
            let file = dir.join("examples").join(dll);
            if file.is_file() {
                return Ok(file);
            }
        }
        Err(format!("Couldn't find {}.clap. Install the bundled effects or choose an effect file.", self.name()))
    }

    fn installed(self) -> Result<PathBuf, String> {
        self.locate(&std::env::current_exe().map_err(|e| e.to_string())?)
    }

    pub fn inspect(self) -> Result<Plugin, String> {
        let info = llcable_effects::inspect_clap(&self.installed()?, Some(self.id()))?;
        Ok(Plugin { path: self.stored_path(), info, params: Default::default() })
    }
}

impl Plugin {
    /// Store bundled effects relative to the package so mixer presets survive moves and upgrades.
    /// File-picker selections keep their original, explicit paths even if they have the same plug-in ID.
    pub(super) fn load_path(&self) -> Result<PathBuf, String> {
        for bundled in Bundled::ALL {
            if self.info.id == bundled.id() && self.path == bundled.stored_path() {
                return bundled.installed();
            }
        }
        Ok(self.path.clone())
    }

    /// Only display the specialised pad for the known, continuous pitch and tone layout.
    pub fn voice_colour(&self) -> Option<(f64, f64)> {
        if self.info.id != Bundled::VoiceColour.id() {
            return None;
        }
        let axis = |id| {
            let p = self.info.params.iter().find(|p| p.id == id && !p.stepped && p.min == -1.0 && p.max == 1.0)?;
            let v = self.params.get(&id).copied().unwrap_or(p.default);
            (v.is_finite() && (-1.0..=1.0).contains(&v)).then_some(v)
        };
        Some((axis(0)?, axis(1)?))
    }

    pub fn scream_axis(&self, id: u32) -> bool {
        self.info.id == Bundled::Scream.id()
            && id <= 1
            && self.info.params.iter().any(|p| p.id == id && !p.stepped && p.min == 0.0 && p.max == 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_locations_follow_the_mixer_and_an_explicit_selection_keeps_its_path() {
        let run = std::env::temp_dir().join(format!("llcable-bundle-paths-{}", std::process::id()));
        let home = run.join("installed");
        let effects = home.join("effects");
        let dev = run.join("target/release");
        let examples = dev.join("examples");
        std::fs::create_dir_all(&effects).unwrap();
        std::fs::create_dir_all(&examples).unwrap();
        let external = run.join("chosen/Voice Colour.clap");
        let voice = Bundled::VoiceColour;
        let plugin = Plugin {
            path: external.clone(),
            info: llcable_effects::EffectInfo { id: voice.id().into(), name: voice.name().into(), params: vec![], latency_frames: 576 },
            params: Default::default(),
        };
        assert_eq!(plugin.load_path().unwrap(), external);
        for (kind, dll) in Bundled::ALL.into_iter().zip(["llcable_eq.dll", "voice_colour.dll", "scream.dll", "gain.dll"]) {
            let file = home.join(kind.stored_path());
            let built = examples.join(dll);
            std::fs::write(&file, b"").unwrap();
            std::fs::write(&built, b"").unwrap();
            assert_eq!(kind.locate(&home.join("bin/llcable-mixer.exe")).unwrap(), file);
            assert_eq!(kind.locate(&dev.join("llcable-mixer.exe")).unwrap(), built);
            std::fs::remove_file(file).unwrap();
            std::fs::remove_file(built).unwrap();
            assert!(kind.locate(&dev.join("llcable-mixer.exe")).is_err());
        }
        for dir in [&examples, &dev, &run.join("target"), &effects, &home, &run] {
            std::fs::remove_dir(dir).unwrap();
        }
    }
}
