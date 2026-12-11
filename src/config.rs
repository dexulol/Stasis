use serde::Deserialize;

/// config.toml from the project root, baked into the binary at compile time.
const EMBEDDED_CONFIG: &str = include_str!("../config.toml");

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub target_prefix: String,
    pub extra_names: Vec<String>,
    pub delay: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            target_prefix: "discord".to_string(),
            extra_names: Vec::new(),
            delay: 5,
        }
    }
}

impl Config {
    fn normalize(mut c: Config) -> Config {
        c.target_prefix = c.target_prefix.trim().to_lowercase();
        if c.target_prefix.is_empty() {
            c.target_prefix = "discord".to_string();
        }
        c.delay = c.delay.min(600);
        c
    }

    /// The config.toml compiled into the binary.
    fn embedded() -> Config {
        toml::from_str::<Config>(EMBEDDED_CONFIG)
            .map(Config::normalize)
            .unwrap_or_default()
    }

    /// Uses the embedded config.toml; a config.toml next to the exe, if present,
    /// overrides it. Invalid override -> embedded config.
    pub fn load() -> (Config, Option<String>) {
        let text = crate::util::exe_dir()
            .map(|d| d.join("config.toml"))
            .and_then(|p| std::fs::read_to_string(p).ok());
        let Some(text) = text else {
            return (Config::embedded(), None);
        };
        match toml::from_str::<Config>(&text) {
            Ok(c) => (Config::normalize(c), None),
            Err(e) => (
                Config::embedded(),
                Some(format!("config.toml invalid, using built-in config: {e}")),
            ),
        }
    }

    /// Prefix rule (prefix + ".exe") or exact extra_names match.
    pub fn matches(&self, exe: &str) -> bool {
        let lower = exe.to_lowercase();
        if lower.starts_with(&self.target_prefix) && lower.ends_with(".exe") {
            return true;
        }
        self.extra_names
            .iter()
            .any(|n| n.trim().eq_ignore_ascii_case(&lower))
    }
}
