use std::io::ErrorKind;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde::Deserialize;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub projects_dir: Option<PathBuf>,
    pub git_host: Option<String>,
    pub git_user: Option<String>,
    pub template_repo: Option<String>,
}

impl Config {
    pub fn load() -> Result<Self> {
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
        let Some(path) = config_home.map(|path| path.join("project/config.toml")) else {
            return Ok(Self::default());
        };
        let contents = match std::fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => {
                return Err(error).with_context(|| format!("reading config {}", path.display()));
            }
        };
        toml::from_str(&contents).map_err(|error: toml::de::Error| {
            anyhow::anyhow!("invalid config {}: {}", path.display(), error.message())
        })
    }
}
