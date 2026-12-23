//! Tout ce que l'app sait de git passe par le programme `git` de l'utilisateur :
//! sa configuration, ses hooks et ses identifiants s'appliquent donc tels quels.

pub mod diff;
pub mod graph;
pub mod log;
pub mod ops;

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

pub type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    root: PathBuf,
    git_dir: PathBuf,
}

impl Repo {
    /// Ouvre le dépôt qui contient `path`.
    pub fn open(path: &Path) -> Result<Self> {
        let run = |flag: &str| -> Result<PathBuf> {
            let output = crate::env::command("git")
                .arg("-C")
                .arg(path)
                .args(["rev-parse", "--path-format=absolute", flag])
                .output()
                .map_err(|error| format!("git: {error}"))?;
            if !output.status.success() {
                return Err(stderr(&output));
            }
            Ok(String::from_utf8_lossy(&output.stdout).trim_end_matches('\n').into())
        };
        Ok(Self { root: run("--show-toplevel")?, git_dir: run("--git-dir")? })
    }

    /// L'arbre vide, contre lequel on compare un dépôt sans commit. Son identifiant
    /// dépend du format du dépôt, SHA-1 ou SHA-256.
    pub fn empty_tree(&self) -> Result<String> {
        Ok(self.read(&["hash-object", "-t", "tree", "/dev/null"])?.trim().to_owned())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    pub fn name(&self) -> String {
        self.root
            .file_name()
            .map_or_else(|| self.root.display().to_string(), |name| name.to_string_lossy().into_owned())
    }

    pub fn command(&self) -> Command {
        let mut command = crate::env::command("git");
        command
            .arg("--no-pager")
            .arg("-C")
            .arg(&self.root)
            // Lire l'état ne doit pas prendre le verrou de l'index à un autre git.
            .env("GIT_OPTIONAL_LOCKS", "0")
            // Sans terminal, une demande de mot de passe bloquerait sans fin.
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "en_US.UTF-8")
            .stdin(Stdio::null());
        command
    }

    pub fn output(&self, args: &[&str]) -> Result<Output> {
        self.command().args(args).output().map_err(|error| format!("git: {error}"))
    }

    pub fn bytes(&self, args: &[&str]) -> Result<Vec<u8>> {
        let output = self.output(args)?;
        if output.status.success() { Ok(output.stdout) } else { Err(stderr(&output)) }
    }

    pub fn read(&self, args: &[&str]) -> Result<String> {
        self.bytes(args).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Une ligne, ou `None` si git échoue : pour les questions dont « non » est une réponse.
    pub fn line(&self, args: &[&str]) -> Option<String> {
        let text = self.read(args).ok()?;
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    pub fn with_input(&self, args: &[&str], input: &[u8]) -> Result<String> {
        let mut child = self
            .command()
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("git: {error}"))?;
        let mut stdin = child.stdin.take().expect("stdin est un tube");
        let input = input.to_vec();
        let writer = std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        let output = child.wait_with_output().map_err(|error| format!("git: {error}"))?;
        let _ = writer.join();
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            Err(stderr(&output))
        }
    }

    pub fn head(&self) -> Option<String> {
        self.line(&["rev-parse", "--verify", "--quiet", "HEAD"])
    }
}

pub fn stderr(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr);
    let text = text.trim();
    if !text.is_empty() {
        return text.to_owned();
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let text = text.trim();
    if text.is_empty() { format!("git: {}", output.status) } else { text.to_owned() }
}

/// Un identifiant complet : jamais une option ni une expression.
pub fn is_object_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
pub mod testing {
    use super::*;

    pub struct Sandbox {
        pub dir: tempfile::TempDir,
        pub repo: Repo,
    }

    impl Sandbox {
        pub fn new() -> Self {
            Self::with_format("sha1")
        }

        pub fn with_format(format: &str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            Self::git_in(dir.path(), &["init", "-q", "-b", "main", &format!("--object-format={format}")]);
            for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com"), ("commit.gpgsign", "false")] {
                Self::git_in(dir.path(), &["config", key, value]);
            }
            let repo = Repo::open(dir.path()).unwrap();
            Self { dir, repo }
        }

        pub fn git_in(dir: &Path, args: &[&str]) {
            let output = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
            assert!(output.status.success(), "git {args:?}: {}", stderr(&output));
        }

        pub fn git(&self, args: &[&str]) {
            Self::git_in(self.dir.path(), args);
        }

        pub fn write(&self, path: &str, text: impl AsRef<[u8]>) {
            let path = self.dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        pub fn commit(&self, message: &str) -> String {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "--allow-empty", "-m", message]);
            self.repo.head().unwrap()
        }
    }
}
