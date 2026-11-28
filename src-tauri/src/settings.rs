use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const IDENTIFIER: &str = "gg.lowrank.app";

#[derive(Serialize, Deserialize, Clone)]
pub struct Settings {
    pub token: String,
    pub bind: String,
    pub port: u16,
    #[serde(default)]
    pub account_id: Option<u32>,
    #[serde(default)]
    pub hud: HudPlacement,
}

/// Where the HUD sits, in logical pixels from the chosen side and the top, plus panel opacity.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct HudPlacement {
    pub right: bool,
    pub x: i32,
    pub y: i32,
    pub opacity: f64,
}

impl Default for HudPlacement {
    fn default() -> Self {
        HudPlacement { right: false, x: 12, y: 80, opacity: 0.88 }
    }
}

impl HudPlacement {
    pub fn clamped(self) -> Self {
        HudPlacement { x: self.x.clamp(0, 8000), y: self.y.clamp(0, 8000), opacity: self.opacity.clamp(0.2, 1.0), ..self }
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join(IDENTIFIER)
}

pub fn data_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join(IDENTIFIER)
}

impl Settings {
    pub fn load() -> anyhow::Result<Self> {
        if let Ok(text) = std::fs::read_to_string(config_dir().join("settings.json")) {
            return Ok(serde_json::from_str(&text)?);
        }
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("random token: {e}"))?;
        let s = Settings {
            token: bytes.iter().map(|b| format!("{b:02x}")).collect(),
            bind: "0.0.0.0".into(),
            port: 44444,
            account_id: None,
            hud: HudPlacement::default(),
        };
        s.save()?;
        Ok(s)
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let mut dir = std::fs::DirBuilder::new();
        dir.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
        dir.create(config_dir())?;
        write_private(&config_dir().join("settings.json"), &serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

/// Writes a file only the current user can read; used for anything holding the GSI token.
pub fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(path)?.write_all(contents.as_bytes())?;
    // The mode above only applies when the file is created; tighten older files too.
    #[cfg(unix)]
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    Ok(())
}

/// Bundled JSON tables, overridable by a file of the same name in the config dir.
pub fn data_file<T: DeserializeOwned>(name: &str, bundled: &str) -> anyhow::Result<T> {
    let text = std::fs::read_to_string(config_dir().join(name)).unwrap_or_else(|_| bundled.into());
    serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("{name}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn private_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("lowrank-perm-test-{}", std::process::id()));
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&path, "token").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode, std::fs::read_to_string(&path).unwrap().as_str()), (0o600, "token"));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn older_settings_get_default_placement_and_input_is_clamped() {
        let s: Settings = serde_json::from_str(r#"{"token":"t","bind":"127.0.0.1","port":44444}"#).unwrap();
        assert_eq!(s.hud, HudPlacement::default());
        let wild = HudPlacement { right: true, x: -50, y: 99999, opacity: 0.0 }.clamped();
        assert_eq!(wild, HudPlacement { right: true, x: 0, y: 8000, opacity: 0.2 });
    }
}
