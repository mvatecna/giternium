//! L'environnement des programmes lancés par l'app.
//!
//! Une app ouverte depuis le Finder reçoit un PATH minimal : `gh`, `claude` ou
//! `node` y sont introuvables. On lit donc une fois celui du shell de connexion.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

static PATH: OnceLock<OsString> = OnceLock::new();

/// Variables d'un agent parent, qui changent le comportement des outils lancés.
const AGENT_VARS: &[&str] = &["CLAUDECODE", "CLAUDE_CODE_ENTRYPOINT", "CLAUDE_CODE_SSE_PORT", "AI_AGENT"];

pub fn path() -> &'static OsString {
    PATH.get_or_init(|| {
        let mut dirs: Vec<PathBuf> = login_shell_path()
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default();
        let current = std::env::var_os("PATH").unwrap_or_default();
        dirs.extend(std::env::split_paths(&current));
        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join(".local/bin"));
            dirs.push(home.join(".cargo/bin"));
        }
        for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
            dirs.push(dir.into());
        }
        let mut seen = std::collections::HashSet::new();
        dirs.retain(|dir| dir.is_absolute() && seen.insert(dir.clone()));
        std::env::join_paths(dirs).unwrap_or(current)
    })
}

fn login_shell_path() -> Option<OsString> {
    const MARK: &str = "__GITERNIUM_PATH__";
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
    let mut child = Command::new(shell)
        .args(["-lic", &format!("printf '{MARK}%s{MARK}' \"$PATH\"")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // Un profil de shell qui attend une saisie ne doit pas bloquer l'app.
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().ok()?.is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let output = child.wait_with_output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let path = text.split(MARK).nth(1)?;
    (!path.is_empty()).then(|| path.into())
}

pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    command.env("PATH", path());
    for name in AGENT_VARS {
        command.env_remove(name);
    }
    command
}

/// Cherche un exécutable, d'abord dans `first`, puis dans le PATH.
pub fn find(name: &str, first: Option<&Path>) -> Option<PathBuf> {
    first
        .map(Path::to_path_buf)
        .into_iter()
        .chain(std::env::split_paths(path()))
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}
