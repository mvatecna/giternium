//! Les actions qui modifient le dépôt. Aucune ne force quoi que ce soit : si git
//! refuse (conflit, historique divergent, fichiers en cours), on montre son refus.

use std::process::{Command, Stdio};

use serde::Deserialize;

use super::{Repo, Result, diff, stderr};
use crate::strings;

fn write(repo: &Repo, args: &[&str]) -> Result<String> {
    let output = repo
        .command()
        .env_remove("GIT_OPTIONAL_LOCKS")
        // Une action de l'app ne doit jamais attendre un éditeur invisible.
        .env("GIT_EDITOR", "true")
        .args(args)
        .output()
        .map_err(|error| format!("git: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(stderr(&output))
    }
}

/// Vérifie un nom de branche ou de tag avant de le donner à git.
pub fn valid_name(repo: &Repo, name: &str) -> bool {
    !name.starts_with('-') && repo.output(&["check-ref-format", &format!("refs/heads/{name}")]).is_ok_and(|output| output.status.success())
}

fn check_name(repo: &Repo, name: &str) -> Result<()> {
    if valid_name(repo, name) { Ok(()) } else { Err(strings::invalid_name(name)) }
}

pub fn checkout_branch(repo: &Repo, name: &str) -> Result<()> {
    check_name(repo, name)?;
    write(repo, &["switch", "--no-guess", name]).map(drop)
}

/// Passe sur une branche distante, en créant la branche locale qui la suit.
pub fn checkout_remote(repo: &Repo, name: &str) -> Result<String> {
    check_name(repo, name)?;
    let remotes = repo.read(&["remote"])?;
    let local = remotes
        .lines()
        .filter_map(|remote| name.strip_prefix(remote)?.strip_prefix('/'))
        .min_by_key(|local| local.len())
        .ok_or_else(|| strings::unknown_remote(name))?;
    let exists = repo.line(&["rev-parse", "--verify", "--quiet", &format!("refs/heads/{local}")]).is_some();
    if exists {
        write(repo, &["switch", "--no-guess", local])?;
    } else {
        write(repo, &["switch", "--create", local, "--track", name])?;
    }
    Ok(local.to_owned())
}

pub fn checkout_commit(repo: &Repo, hash: &str) -> Result<()> {
    if !super::is_object_id(hash) {
        return Err(strings::invalid_id(hash));
    }
    write(repo, &["switch", "--detach", hash]).map(drop)
}

pub fn create_branch(repo: &Repo, name: &str, start: &str, checkout: bool) -> Result<()> {
    check_name(repo, name)?;
    if checkout {
        write(repo, &["switch", "--no-track", "--create", name, start]).map(drop)
    } else {
        write(repo, &["branch", "--no-track", name, start]).map(drop)
    }
}

pub fn create_tag(repo: &Repo, name: &str, hash: &str, message: &str) -> Result<()> {
    check_name(repo, name)?;
    if message.trim().is_empty() {
        write(repo, &["tag", name, hash]).map(drop)
    } else {
        write(repo, &["tag", "--annotate", "--message", message, name, hash]).map(drop)
    }
}

pub fn fetch(repo: &Repo) -> Result<()> {
    if repo.read(&["remote"])?.trim().is_empty() {
        return Ok(());
    }
    write(repo, &["fetch", "--all", "--quiet"]).map(drop)
}

/// Avance rapide seulement : jamais de fusion ni de rebase à l'insu de l'utilisateur.
pub fn pull(repo: &Repo) -> Result<()> {
    write(repo, &["pull", "--ff-only", "--quiet"]).map(drop)
}

/// Pousse la branche courante, en créant son amont la première fois.
pub fn push(repo: &Repo) -> Result<String> {
    let branch = repo
        .line(&["symbolic-ref", "--short", "--quiet", "HEAD"])
        .ok_or_else(strings::detached_push)?;
    if repo.line(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"]).is_some() {
        write(repo, &["push", "--quiet"])?;
        return Ok(branch);
    }
    let remotes = repo.read(&["remote"])?;
    let remotes: Vec<&str> = remotes.lines().collect();
    let remote = repo
        .line(&["config", "--get", &format!("branch.{branch}.pushRemote")])
        .or_else(|| repo.line(&["config", "--get", "remote.pushDefault"]))
        .or_else(|| remotes.contains(&"origin").then(|| "origin".to_owned()))
        .or_else(|| (remotes.len() == 1).then(|| remotes[0].to_owned()))
        .ok_or_else(strings::no_remote)?;
    write(repo, &["push", "--quiet", "--set-upstream", &remote, &format!("refs/heads/{branch}:refs/heads/{branch}")])?;
    Ok(branch)
}

/// Valide des fichiers tels qu'ils sont sur le disque. `None` : tous.
pub fn commit(repo: &Repo, message: &str, paths: Option<&[String]>) -> Result<()> {
    if message.trim().is_empty() {
        return Err(strings::empty_message().into());
    }
    if !repo.read(&["ls-files", "--unmerged"])?.is_empty() {
        return Err(strings::unresolved().into());
    }
    let Some(paths) = paths else {
        write(repo, &["add", "--all"])?;
        return write(repo, &["commit", "--quiet", "--message", message]).map(drop);
    };
    if paths.is_empty() {
        return Err(strings::no_file_chosen().into());
    }
    let from_stdin = ["--pathspec-from-file=-", "--pathspec-file-nul"];
    // `commit --only` ne connaît que les fichiers suivis : on ajoute d'abord les
    // nouveaux. Le reste de l'index garde l'état que l'utilisateur lui a donné.
    let run = |args: &[&str], list: String| -> Result<()> {
        let mut command: Command = repo.command();
        command
            .env_remove("GIT_OPTIONAL_LOCKS")
            .env("GIT_EDITOR", "true")
            .arg("--literal-pathspecs")
            .args(args)
            .args(from_stdin)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| format!("git: {error}"))?;
        let _ = std::io::Write::write_all(&mut child.stdin.take().expect("stdin est un tube"), list.as_bytes());
        let output = child.wait_with_output().map_err(|error| format!("git: {error}"))?;
        if output.status.success() { Ok(()) } else { Err(stderr(&output)) }
    };
    // `add` refuse un chemin disparu du disque et de l'index, comme l'ancien nom d'un
    // fichier renommé ; `commit --only` le retrouve dans HEAD.
    let present: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|path| repo.root().join(path).symlink_metadata().is_ok_and(|file| !file.is_dir()))
        .collect();
    // Une liste vide voudrait dire « tout » pour `add --all`.
    if !present.is_empty() {
        run(&["add", "--all"], present.join("\0"))?;
    }
    run(&["commit", "--quiet", "--only", "--message", message], paths.join("\0"))
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Pull {
    pub number: u64,
    pub title: String,
    pub head_ref_name: String,
    #[serde(default)]
    pub is_draft: bool,
}

fn gh(repo: &Repo, args: &[&str]) -> Result<String> {
    let output = crate::env::command("gh")
        .current_dir(repo.root())
        .env("GH_PROMPT_DISABLED", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("gh: {error}"))?;
    if output.status.success() { Ok(String::from_utf8_lossy(&output.stdout).into_owned()) } else { Err(stderr(&output)) }
}

pub fn pulls(repo: &Repo) -> Result<Vec<Pull>> {
    let text = gh(repo, &["pr", "list", "--limit", "50", "--json", "number,title,headRefName,isDraft"])?;
    serde_json::from_str(&text).map_err(|error| format!("gh: {error}"))
}

pub fn checkout_pull(repo: &Repo, number: u64) -> Result<()> {
    gh(repo, &["pr", "checkout", &number.to_string()]).map(drop)
}

/// Le diff et les derniers titres, pour écrire un message dans le style du dépôt.
pub fn message_material(repo: &Repo) -> Result<(String, String)> {
    let patch = diff::patch(repo, &diff::Scope::Worktree, false)?;
    let subjects = repo.read(&["log", "--max-count=15", "--no-merges", "--format=%s"]).unwrap_or_default();
    Ok((String::from_utf8_lossy(&patch).into_owned(), subjects))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{log, testing::Sandbox};

    fn status(sandbox: &Sandbox) -> String {
        sandbox.repo.read(&["status", "--porcelain"]).unwrap()
    }

    #[test]
    fn a_commit_takes_only_the_chosen_files() {
        let sandbox = Sandbox::new();
        sandbox.write("a.txt", "un\n");
        sandbox.write("vieux.txt", "x\n");
        sandbox.commit("un");
        sandbox.write("a.txt", "deux\n");
        sandbox.write("[b]*.txt", "x\n");
        sandbox.write("c.txt", "x\n");
        std::fs::remove_file(sandbox.dir.path().join("vieux.txt")).unwrap();
        commit(&sandbox.repo, "deux", Some(&["[b]*.txt".into(), "vieux.txt".into()])).unwrap();
        assert_eq!(status(&sandbox), " M a.txt\n?? c.txt\n");
        commit(&sandbox.repo, "trois", None).unwrap();
        assert_eq!(status(&sandbox), "");
        assert!(commit(&sandbox.repo, "  ", None).is_err());
    }

    #[test]
    fn staged_renames_and_deletions_can_be_committed_alone() {
        let sandbox = Sandbox::new();
        for name in ["a.txt", "b.txt", "c.txt"] {
            sandbox.write(name, &format!("{name}\n"));
        }
        sandbox.commit("un");
        sandbox.git(&["mv", "a.txt", "z.txt"]);
        sandbox.git(&["rm", "-q", "b.txt"]);
        sandbox.write("c.txt", "autre\n");
        commit(&sandbox.repo, "renomme", Some(&["a.txt".into(), "z.txt".into()])).unwrap();
        assert_eq!(status(&sandbox), "D  b.txt\n M c.txt\n");
        commit(&sandbox.repo, "supprime", Some(&["b.txt".into()])).unwrap();
        assert_eq!(status(&sandbox), " M c.txt\n");
    }

    #[test]
    fn staged_files_left_out_of_a_commit_stay_staged() {
        let sandbox = Sandbox::new();
        sandbox.commit("un");
        sandbox.write("a.txt", "x\n");
        sandbox.write("b.txt", "x\n");
        sandbox.git(&["add", "a.txt"]);
        commit(&sandbox.repo, "b", Some(&["b.txt".into()])).unwrap();
        assert_eq!(status(&sandbox), "A  a.txt\n");
    }

    #[test]
    fn push_creates_the_upstream_and_never_forces() {
        let sandbox = Sandbox::new();
        sandbox.commit("un");
        assert!(push(&sandbox.repo).is_err(), "aucun remote");
        let remote = tempfile::tempdir().unwrap();
        Sandbox::git_in(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
        sandbox.git(&["remote", "add", "origin", remote.path().to_str().unwrap()]);
        push(&sandbox.repo).unwrap();
        assert_eq!(log::head(&sandbox.repo).unwrap().upstream.as_deref(), Some("origin/main"));

        // Quelqu'un d'autre pousse, puis on réécrit notre commit.
        let other = tempfile::tempdir().unwrap();
        Sandbox::git_in(other.path(), &["clone", "-q", remote.path().to_str().unwrap(), "."]);
        Sandbox::git_in(other.path(), &["-c", "user.name=B", "-c", "user.email=b@example.com", "commit", "-q", "--allow-empty", "-m", "ailleurs"]);
        Sandbox::git_in(other.path(), &["push", "-q"]);
        sandbox.commit("ici");
        assert!(push(&sandbox.repo).is_err());
        fetch(&sandbox.repo).unwrap();
        let head = log::head(&sandbox.repo).unwrap();
        assert_eq!((head.ahead, head.behind), (1, 1));
        assert!(pull(&sandbox.repo).is_err(), "divergent : pas de fusion implicite");
        sandbox.git(&["reset", "-q", "--hard", "HEAD~1"]);
        pull(&sandbox.repo).unwrap();
        assert_eq!(log::head(&sandbox.repo).unwrap().behind, 0);
    }

    #[test]
    fn branches_and_tags_are_created_and_checked_out() {
        let sandbox = Sandbox::new();
        let first = sandbox.commit("un");
        create_branch(&sandbox.repo, "feat/a", &first, false).unwrap();
        assert_eq!(log::head(&sandbox.repo).unwrap().branch.as_deref(), Some("main"));
        checkout_branch(&sandbox.repo, "feat/a").unwrap();
        create_branch(&sandbox.repo, "feat/b", &first, true).unwrap();
        assert_eq!(log::head(&sandbox.repo).unwrap().branch.as_deref(), Some("feat/b"));
        create_tag(&sandbox.repo, "v1", &first, "").unwrap();
        create_tag(&sandbox.repo, "v2", &first, "annoté").unwrap();
        checkout_commit(&sandbox.repo, &first).unwrap();
        assert_eq!(log::head(&sandbox.repo).unwrap().branch, None);
        for name in ["", "-f", "a b", "a..b"] {
            assert!(create_branch(&sandbox.repo, name, &first, false).is_err(), "{name}");
        }
    }

    #[test]
    fn a_checkout_never_overwrites_work_in_progress() {
        let sandbox = Sandbox::new();
        sandbox.write("a.txt", "un\n");
        sandbox.commit("un");
        sandbox.git(&["checkout", "-q", "-b", "autre"]);
        sandbox.write("a.txt", "autre\n");
        sandbox.commit("autre");
        sandbox.git(&["checkout", "-q", "main"]);
        sandbox.write("a.txt", "en cours\n");
        assert!(checkout_branch(&sandbox.repo, "autre").is_err());
        assert_eq!(std::fs::read_to_string(sandbox.dir.path().join("a.txt")).unwrap(), "en cours\n");
    }

    #[test]
    fn a_remote_branch_gets_its_local_branch() {
        let source = Sandbox::new();
        source.commit("un");
        source.git(&["branch", "sujet/x"]);
        let clone = tempfile::tempdir().unwrap();
        Sandbox::git_in(clone.path(), &["clone", "-q", source.dir.path().to_str().unwrap(), "."]);
        let repo = Repo::open(clone.path()).unwrap();
        assert_eq!(checkout_remote(&repo, "origin/sujet/x").unwrap(), "sujet/x");
        let head = log::head(&repo).unwrap();
        assert_eq!(head.upstream.as_deref(), Some("origin/sujet/x"));
        checkout_branch(&repo, "main").unwrap();
        assert_eq!(checkout_remote(&repo, "origin/sujet/x").unwrap(), "sujet/x");
    }
}
