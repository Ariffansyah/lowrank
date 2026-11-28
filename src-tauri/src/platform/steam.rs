use std::path::{Path, PathBuf};

pub const CFG_NAME: &str = "gamestate_integration_lowrank.cfg";

pub fn steam_roots() -> Vec<PathBuf> {
    let mut roots = vec![];
    #[cfg(target_os = "linux")]
    if let Some(home) = dirs::home_dir() {
        for rel in [
            ".local/share/Steam",
            ".steam/steam",
            ".steam/root",
            ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            "snap/steam/common/.local/share/Steam",
        ] {
            roots.push(home.join(rel));
        }
    }
    #[cfg(windows)]
    {
        use winreg::{enums::*, RegKey};
        for (hive, key, value) in [
            (HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
            (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
            (HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
        ] {
            if let Ok(p) = RegKey::predef(hive).open_subkey(key).and_then(|k| k.get_value::<String, _>(value)) {
                roots.push(PathBuf::from(p));
            }
        }
        roots.push(PathBuf::from(r"C:\Program Files (x86)\Steam"));
    }
    roots
}

fn quoted_tokens(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut tok = String::new();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => tok.extend(chars.next()),
                _ => tok.push(c),
            }
        }
        out.push(tok);
    }
    out
}

/// Library roots from `steamapps/libraryfolders.vdf`.
pub fn library_paths(vdf: &str) -> Vec<PathBuf> {
    quoted_tokens(vdf).windows(2).filter(|w| w[0].eq_ignore_ascii_case("path")).map(|w| PathBuf::from(&w[1])).collect()
}

pub fn find_dota_gsi_dir() -> Option<PathBuf> {
    let mut libraries = vec![];
    for root in steam_roots() {
        if let Ok(vdf) = std::fs::read_to_string(root.join("steamapps/libraryfolders.vdf")) {
            libraries.extend(library_paths(&vdf));
        }
        libraries.push(root);
    }
    libraries
        .into_iter()
        .map(|l| l.join("steamapps/common/dota 2 beta/game/dota"))
        .find(|d| d.is_dir())
        .map(|d| d.join("cfg/gamestate_integration"))
}

pub fn gsi_cfg(port: u16, token: &str) -> String {
    format!(
        r#""LowRank"
{{
    "uri"           "http://127.0.0.1:{port}/"
    "timeout"       "5.0"
    "buffer"        "0.1"
    "throttle"      "0.1"
    "heartbeat"     "30.0"
    "data"
    {{
        "provider"      "1"
        "map"           "1"
        "player"        "1"
        "hero"          "1"
        "abilities"     "1"
        "items"         "1"
    }}
    "auth"
    {{
        "token"         "{token}"
    }}
}}
"#
    )
}

pub fn install_cfg(dir: &Path, cfg: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(CFG_NAME);
    crate::settings::write_private(&path, cfg)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_libraryfolders() {
        let vdf = r#""libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"label"		""
		"apps" { "570"		"40000000000" }
	}
	"1"
	{
		"path"		"/mnt/games/SteamLibrary"
	}
}"#;
        assert_eq!(
            library_paths(vdf),
            [PathBuf::from(r"C:\Program Files (x86)\Steam"), PathBuf::from("/mnt/games/SteamLibrary")]
        );
    }

    #[test]
    fn cfg_carries_port_and_token() {
        let cfg = gsi_cfg(44444, "abc123");
        assert!(cfg.contains(r#""uri"           "http://127.0.0.1:44444/""#));
        assert!(cfg.contains(r#""token"         "abc123""#));
    }
}
