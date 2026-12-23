//! Les différences montrées par le mode Changes, et le contenu des fichiers.

use std::{
    hash::{DefaultHasher, Hash as _, Hasher as _},
    path::Path,
    process::Stdio,
};

use gpui_kit::component::diff::{DiffFile, DiffParseOptions};

use super::{Repo, Result, is_object_id, stderr};

/// Au-delà, on coupe : un patch de cette taille ne se lit plus à l'écran.
const MAX_PATCH: usize = 40 * 1024 * 1024;
/// Lignes de contexte demandées à git ; l'app en montre 3 et déplie le reste.
const CONTEXT: &str = "--unified=40";

/// Ce que l'on regarde.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    Worktree,
    /// La branche courante depuis sa séparation d'avec la base.
    Branch,
    Commit(String),
    /// De `from` à `to` ; `None` : le dossier de travail.
    Range { from: String, to: Option<String> },
}

#[derive(Clone, Default)]
pub struct Patch {
    pub files: Vec<DiffFile>,
    /// L'empreinte de chaque fichier, dans le même ordre.
    pub marks: Vec<u64>,
    /// Change dès que le texte du patch change.
    pub fingerprint: u64,
    pub truncated: bool,
}

pub fn load(repo: &Repo, scope: &Scope, ignore_whitespace: bool) -> Result<Patch> {
    let bytes = patch(repo, scope, ignore_whitespace)?;
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    let fingerprint = hasher.finish();
    let truncated = bytes.len() > MAX_PATCH;
    let bytes = if truncated {
        let end = bytes[..MAX_PATCH].iter().rposition(|byte| *byte == b'\n').map_or(0, |ix| ix + 1);
        &bytes[..end]
    } else {
        &bytes[..]
    };
    let text = String::from_utf8_lossy(bytes);
    let mut files = DiffFile::parse_with(&text, DiffParseOptions::new().truncated_hunks(truncated))
        .map_err(|error| error.to_string())?;
    // Le même ordre que la liste : le code d'abord, le reste ensuite.
    files.sort_by_key(|file| kind(file.path()));
    let marks = files.iter().map(file_fingerprint).collect();
    Ok(Patch { files, marks, fingerprint, truncated })
}

fn options(ignore_whitespace: bool) -> Vec<&'static str> {
    let mut options = vec![
        "--patch",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--find-renames",
        "--submodule=short",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        CONTEXT,
    ];
    if ignore_whitespace {
        options.push("--ignore-all-space");
    }
    options
}

/// Le texte du patch, tel que git l'écrit.
pub fn patch(repo: &Repo, scope: &Scope, ignore_whitespace: bool) -> Result<Vec<u8>> {
    let options = options(ignore_whitespace);
    let run = |head: &[&str], tail: &[&str]| {
        let args: Vec<&str> =
            ["-c", "core.quotePath=false"].iter().chain(head).chain(&options).chain(tail).copied().collect();
        repo.bytes(&args)
    };
    match scope {
        Scope::Worktree => {
            let base = match repo.head() {
                Some(head) => head,
                None => repo.empty_tree()?,
            };
            worktree(repo, &base, &options)
        }
        Scope::Branch => {
            let base = branch_base(repo).ok_or_else(crate::strings::no_base)?;
            run(&["diff"], &[&base, "HEAD", "--"])
        }
        Scope::Commit(hash) => {
            valid(hash)?;
            // Une fusion se lit par rapport à son premier parent.
            run(&["show", "--format=", "--first-parent", "--no-show-signature"], &[hash, "--"])
        }
        Scope::Range { from, to: Some(to) } => {
            valid(from)?;
            valid(to)?;
            run(&["diff"], &[from, to, "--"])
        }
        Scope::Range { from, to: None } => {
            valid(from)?;
            worktree(repo, from, &options)
        }
    }
}

fn valid(hash: &str) -> Result<()> {
    if is_object_id(hash) { Ok(()) } else { Err(crate::strings::invalid_id(hash)) }
}

/// Le dossier de travail, fichiers non suivis compris.
///
/// `git diff` ignore les fichiers non suivis. On les annonce (`add -N`) dans une
/// copie de l'index, pour que le vrai index ne bouge pas.
fn worktree(repo: &Repo, base: &str, options: &[&str]) -> Result<Vec<u8>> {
    let index = std::env::temp_dir().join(format!("giternium-index-{}-{}", std::process::id(), unique()));
    let _guard = Remove(&index);
    let source = repo.git_dir().join("index");
    if source.exists() {
        std::fs::copy(&source, &index).map_err(|error| format!("index : {error}"))?;
    }
    let untracked = repo.bytes(&["ls-files", "--others", "--exclude-standard", "-z"])?;
    if !untracked.is_empty() {
        let mut child = repo
            .command()
            .env("GIT_INDEX_FILE", &index)
            .args(["--literal-pathspecs", "add", "--intent-to-add", "--ignore-errors", "--pathspec-from-file=-", "--pathspec-file-nul"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("git: {error}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = std::io::Write::write_all(&mut stdin, &untracked);
        }
        // Un fichier illisible manque au diff ; les autres restent visibles.
        let _ = child.wait();
    }
    let output = repo
        .command()
        .env("GIT_INDEX_FILE", &index)
        .args(["-c", "core.quotePath=false", "diff"])
        .args(options)
        .args([base, "--"])
        .output()
        .map_err(|error| format!("git: {error}"))?;
    if output.status.success() { Ok(output.stdout) } else { Err(stderr(&output)) }
}

fn unique() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

struct Remove<'a>(&'a Path);

impl Drop for Remove<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
        let _ = std::fs::remove_file(self.0.with_extension("lock"));
    }
}

/// La branche à laquelle se comparer : celle par défaut du remote, sinon main ou master.
pub fn base_branch(repo: &Repo) -> Option<String> {
    let current = repo.line(&["symbolic-ref", "--short", "--quiet", "HEAD"]);
    let default = repo.line(&["symbolic-ref", "--short", "--quiet", "refs/remotes/origin/HEAD"]);
    default
        .into_iter()
        .chain(["origin/main", "origin/master", "main", "master"].map(str::to_owned))
        .find(|name| {
            Some(name) != current.as_ref()
                && repo.line(&["rev-parse", "--verify", "--quiet", &format!("{name}^{{commit}}")]).is_some()
        })
}

fn branch_base(repo: &Repo) -> Option<String> {
    let base = base_branch(repo)?;
    repo.line(&["merge-base", &base, "HEAD"])
}

/// Les fichiers du dossier de travail (`None`) ou d'un commit.
pub fn files(repo: &Repo, revision: Option<&str>) -> Result<Vec<String>> {
    let bytes = match revision {
        None => repo.bytes(&["ls-files", "--cached", "--others", "--exclude-standard", "-z"])?,
        Some(hash) => {
            valid(hash)?;
            repo.bytes(&["ls-tree", "-r", "-z", "--name-only", "--full-tree", hash])?
        }
    };
    let mut files: Vec<String> = bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect();
    files.sort_unstable();
    files.dedup();
    if revision.is_none() {
        // Un fichier supprimé reste dans l'index jusqu'au commit.
        files.retain(|path| repo.root().join(path).symlink_metadata().is_ok());
    }
    Ok(files)
}

pub fn content(repo: &Repo, revision: Option<&str>, path: &str) -> Result<Vec<u8>> {
    match revision {
        None => std::fs::read(repo.root().join(path)).map_err(|error| format!("{path} : {error}")),
        Some(hash) => {
            valid(hash)?;
            repo.bytes(&["cat-file", "blob", &format!("{hash}:{path}")])
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Code,
    Tests,
    Docs,
    Generated,
}

/// Range un fichier d'après son chemin.
pub fn kind(path: &str) -> Kind {
    let lower = path.to_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let within = |dirs: &[&str]| lower.split('/').rev().skip(1).any(|dir| dirs.contains(&dir));
    const LOCKS: &[&str] = &[
        "cargo.lock", "package-lock.json", "pnpm-lock.yaml", "yarn.lock", "bun.lock", "bun.lockb", "composer.lock",
        "gemfile.lock", "poetry.lock", "uv.lock", "go.sum", "flake.lock", "podfile.lock", "npm-shrinkwrap.json",
    ];
    if LOCKS.contains(&name)
        || within(&["dist", "generated", "__generated__", "vendor", "node_modules"])
        || [".min.js", ".min.css", ".map", ".pb.go", ".g.dart", ".snap"].iter().any(|end| name.ends_with(end))
        || name.contains(".generated.")
    {
        Kind::Generated
    } else if within(&["test", "tests", "__tests__", "spec", "specs", "e2e", "testdata", "fixtures"])
        || [".test.", ".spec.", "_test.", "_spec."].iter().any(|mark| name.contains(mark))
        || name.starts_with("test_")
        || matches!(name, "tests.rs" | "test.rs")
    {
        Kind::Tests
    } else if within(&["docs", "doc"])
        || [".md", ".mdx", ".txt", ".rst", ".adoc"].iter().any(|end| name.ends_with(end))
        || name.starts_with("license")
        || name.starts_with("changelog")
    {
        Kind::Docs
    } else {
        Kind::Code
    }
}

/// Identifie l'état d'un fichier dans un patch, pour se souvenir qu'il a été vu.
pub fn file_fingerprint(file: &DiffFile) -> u64 {
    let mut hasher = DefaultHasher::new();
    file.path().hash(&mut hasher);
    (file.additions(), file.deletions()).hash(&mut hasher);
    for header in file.extended_headers() {
        header.hash(&mut hasher);
    }
    for (position, text) in file.source_lines() {
        position.line().hash(&mut hasher);
        text.hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testing::Sandbox;
    use gpui_kit::component::diff::DiffFileStatus;

    fn summary(patch: &Patch) -> Vec<(String, DiffFileStatus)> {
        let mut files: Vec<_> =
            patch.files.iter().map(|file| (file.path().to_string(), file.status())).collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        files
    }

    #[test]
    fn the_worktree_shows_untracked_files_and_leaves_the_index_alone() {
        let sandbox = Sandbox::new();
        sandbox.write("a.txt", "un\n");
        sandbox.write("supprimé.txt", "x\n");
        sandbox.commit("un");
        sandbox.write("a.txt", "deux\n");
        sandbox.write("dossier/nouveau é.txt", "tout autre chose\n");
        sandbox.write(".gitignore", "ignoré\n");
        sandbox.write("ignoré", "x");
        sandbox.write("image.bin", [0u8, 1, 2, 0]);
        std::fs::remove_file(sandbox.dir.path().join("supprimé.txt")).unwrap();

        let before = std::fs::read(sandbox.repo.git_dir().join("index")).unwrap();
        let patch = load(&sandbox.repo, &Scope::Worktree, false).unwrap();
        assert_eq!(std::fs::read(sandbox.repo.git_dir().join("index")).unwrap(), before);
        assert_eq!(
            summary(&patch),
            [
                (".gitignore".to_owned(), DiffFileStatus::Added),
                ("a.txt".to_owned(), DiffFileStatus::Modified),
                ("dossier/nouveau é.txt".to_owned(), DiffFileStatus::Added),
                ("image.bin".to_owned(), DiffFileStatus::Added),
                ("supprimé.txt".to_owned(), DiffFileStatus::Deleted),
            ]
        );
        assert!(patch.files.iter().find(|file| file.path() == "image.bin").unwrap().is_binary());
    }

    #[test]
    fn a_repository_without_commit_has_a_worktree() {
        let sandbox = Sandbox::new();
        sandbox.write("a.txt", "un\n");
        let patch = load(&sandbox.repo, &Scope::Worktree, false).unwrap();
        assert_eq!(patch.files.len(), 1);
    }

    #[test]
    fn commits_ranges_and_branches_are_compared() {
        let sandbox = Sandbox::new();
        sandbox.write("a.txt", "un\n");
        let first = sandbox.commit("un");
        assert_eq!(load(&sandbox.repo, &Scope::Commit(first.clone()), false).unwrap().files.len(), 1);
        sandbox.git(&["checkout", "-q", "-b", "sujet"]);
        sandbox.write("b.txt", "deux\n");
        let second = sandbox.commit("deux");
        let branch = load(&sandbox.repo, &Scope::Branch, false).unwrap();
        assert_eq!(summary(&branch), [("b.txt".to_owned(), DiffFileStatus::Added)]);
        let range = Scope::Range { from: second, to: Some(first.clone()) };
        assert_eq!(summary(&load(&sandbox.repo, &range, false).unwrap())[0].1, DiffFileStatus::Deleted);
        sandbox.write("c.txt", "x\n");
        let range = Scope::Range { from: first, to: None };
        assert_eq!(load(&sandbox.repo, &range, false).unwrap().files.len(), 2);
        assert!(load(&sandbox.repo, &Scope::Commit("--output=x".into()), false).is_err());
    }

    #[test]
    fn both_object_formats_are_read() {
        for format in ["sha1", "sha256"] {
            let sandbox = Sandbox::with_format(format);
            sandbox.write("a.txt", "un\n");
            let read = |scope| String::from_utf8(patch(&sandbox.repo, &scope, false).unwrap()).unwrap();
            assert!(read(Scope::Worktree).contains("+un"), "{format} : dépôt sans commit");
            let first = sandbox.commit("un");
            assert!(read(Scope::Commit(first)).contains("+un"), "{format} : premier commit");
        }
    }

    #[test]
    fn a_merge_is_read_against_its_first_parent() {
        let sandbox = Sandbox::new();
        sandbox.write("a.txt", "un\n");
        sandbox.commit("un");
        sandbox.git(&["checkout", "-q", "-b", "sujet"]);
        sandbox.write("b.txt", "x\n");
        sandbox.commit("sujet");
        sandbox.git(&["checkout", "-q", "main"]);
        sandbox.write("c.txt", "x\n");
        sandbox.commit("main");
        sandbox.git(&["merge", "-q", "--no-edit", "sujet"]);
        let merge = sandbox.repo.head().unwrap();
        let patch = load(&sandbox.repo, &Scope::Commit(merge), false).unwrap();
        assert_eq!(summary(&patch), [("b.txt".to_owned(), DiffFileStatus::Added)]);
    }

    #[test]
    fn whitespace_can_be_ignored() {
        let sandbox = Sandbox::new();
        sandbox.write("a.txt", "un\n");
        sandbox.commit("un");
        sandbox.write("a.txt", "  un\n");
        assert_eq!(load(&sandbox.repo, &Scope::Worktree, false).unwrap().files.len(), 1);
        assert!(load(&sandbox.repo, &Scope::Worktree, true).unwrap().files.is_empty());
    }

    #[test]
    fn files_and_contents_follow_the_revision() {
        let sandbox = Sandbox::new();
        sandbox.write("a.txt", "un\n");
        sandbox.write("b.txt", "x\n");
        let first = sandbox.commit("un");
        sandbox.write("a.txt", "deux\n");
        sandbox.write("c.txt", "x\n");
        std::fs::remove_file(sandbox.dir.path().join("b.txt")).unwrap();
        assert_eq!(files(&sandbox.repo, None).unwrap(), ["a.txt", "c.txt"]);
        assert_eq!(files(&sandbox.repo, Some(&first)).unwrap(), ["a.txt", "b.txt"]);
        assert_eq!(content(&sandbox.repo, None, "a.txt").unwrap(), b"deux\n");
        assert_eq!(content(&sandbox.repo, Some(&first), "a.txt").unwrap(), b"un\n");
    }

    #[test]
    fn files_are_sorted_by_kind() {
        for (path, expected) in [
            ("src/main.rs", Kind::Code),
            ("src/testament.rs", Kind::Code),
            ("src/app.test.ts", Kind::Tests),
            ("pkg/git_test.go", Kind::Tests),
            ("tests/ui.rs", Kind::Tests),
            ("README.md", Kind::Docs),
            ("docs/plan.png", Kind::Docs),
            ("Cargo.lock", Kind::Generated),
            ("web/dist/app.js", Kind::Generated),
        ] {
            assert_eq!(kind(path), expected, "{path}");
        }
    }
}
