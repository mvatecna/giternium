//! Les réglages et ce que l'app retient d'un lancement à l'autre.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Auto,
    Fr,
    En,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language: Language,
    pub appearance: Appearance,
    pub split: bool,
    pub wrap: bool,
    pub ignore_whitespace: bool,
    pub code_size: f32,
    /// Minutes entre deux `git fetch` ; 0 : jamais.
    pub fetch_minutes: u64,
    /// Vide : le modèle par défaut de Claude Code.
    pub chat_model: String,
    pub message_model: String,
    pub show_remotes: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Language::Auto,
            appearance: Appearance::Auto,
            split: true,
            wrap: true,
            ignore_whitespace: false,
            code_size: 12.,
            fetch_minutes: 10,
            chat_model: String::new(),
            message_model: "haiku".into(),
            show_remotes: true,
        }
    }
}

const MAX_RECENT: usize = 12;
const MAX_VIEWED: usize = 4000;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub settings: Settings,
    pub recent: Vec<PathBuf>,
    /// Le dépôt ouvert à la fermeture.
    pub open: Option<PathBuf>,
    /// Empreintes des diffs marqués comme vus, par dépôt.
    viewed: HashMap<PathBuf, Vec<u64>>,
}

impl Global for Config {}

/// Le dossier des données ; `GITERNIUM_HOME` le déplace, pour les essais.
pub fn home() -> PathBuf {
    std::env::var_os("GITERNIUM_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(dirs::data_dir()?.join("Giternium")))
        .unwrap_or_else(|| std::env::temp_dir().join("Giternium"))
}

/// Écrit d'un coup : une coupure ne laisse jamais un fichier à moitié écrit.
pub fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, path)
}

impl Config {
    pub fn load() -> Self {
        let path = home().join("config.json");
        let Ok(bytes) = std::fs::read(&path) else { return Self::default() };
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            // On garde le fichier illisible plutôt que de l'écraser en silence.
            eprintln!("{} : {error}", path.display());
            let _ = std::fs::rename(&path, path.with_extension("illisible.json"));
            Self::default()
        })
    }

    pub fn save(&self) {
        if let Ok(bytes) = serde_json::to_vec_pretty(self)
            && let Err(error) = write(&home().join("config.json"), &bytes)
        {
            eprintln!("config : {error}");
        }
    }

    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn settings(cx: &App) -> &Settings {
        &cx.global::<Self>().settings
    }

    pub fn edit(cx: &mut App, edit: impl FnOnce(&mut Self)) {
        let config = cx.global_mut::<Self>();
        edit(config);
        config.save();
    }

    pub fn opened(&mut self, root: &Path) {
        self.recent.retain(|path| path != root);
        self.recent.insert(0, root.to_path_buf());
        self.recent.truncate(MAX_RECENT);
        self.open = Some(root.to_path_buf());
    }

    pub fn forget(&mut self, root: &Path) {
        self.recent.retain(|path| path != root);
        if self.open.as_deref() == Some(root) {
            self.open = None;
        }
    }

    pub fn viewed(&self, root: &Path) -> HashSet<u64> {
        self.viewed.get(root).into_iter().flatten().copied().collect()
    }

    pub fn set_viewed(&mut self, root: &Path, fingerprint: u64, viewed: bool) {
        let list = self.viewed.entry(root.to_path_buf()).or_default();
        list.retain(|item| *item != fingerprint);
        if viewed {
            list.push(fingerprint);
            if list.len() > MAX_VIEWED {
                list.drain(..list.len() - MAX_VIEWED);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_their_defaults() {
        let config: Config = serde_json::from_str(r#"{"settings":{"split":false,"language":"en"}}"#).unwrap();
        assert!(!config.settings.split);
        assert_eq!(config.settings.language, Language::En);
        assert_eq!(config.settings.message_model, "haiku");
    }

    #[test]
    fn recent_repositories_are_unique_and_bounded() {
        let mut config = Config::default();
        for ix in 0..20 {
            config.opened(Path::new(&format!("/r{ix}")));
        }
        config.opened(Path::new("/r15"));
        assert_eq!(config.recent.len(), MAX_RECENT);
        assert_eq!(config.recent[0], Path::new("/r15"));
        assert_eq!(config.recent.iter().filter(|path| *path == Path::new("/r15")).count(), 1);
    }

    #[test]
    fn viewed_marks_toggle() {
        let mut config = Config::default();
        let root = Path::new("/r");
        config.set_viewed(root, 1, true);
        config.set_viewed(root, 2, true);
        config.set_viewed(root, 1, false);
        assert_eq!(config.viewed(root), HashSet::from([2]));
    }
}
