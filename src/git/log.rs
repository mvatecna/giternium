//! L'historique, les références et l'état de la branche courante.

use std::collections::{HashMap, HashSet};

use super::{Repo, Result, is_object_id};

const FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%ct%x1f%s";

/// L'identifiant de la ligne « modifications en cours ».
pub const WORKTREE: &str = "";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefKind {
    Branch { current: bool },
    Remote,
    Tag,
    Stash,
    /// HEAD détaché.
    Head,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ref {
    pub kind: RefKind,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub subject: String,
    pub refs: Vec<Ref>,
}

impl Commit {
    pub fn is_worktree(&self) -> bool {
        self.hash == WORKTREE
    }
    pub fn short(&self) -> &str {
        self.hash.get(..8).unwrap_or(&self.hash)
    }
    /// `query` est en minuscules : titre, auteur, début du hash ou référence.
    pub fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.subject.to_lowercase().contains(query)
            || self.author.to_lowercase().contains(query)
            || self.hash.starts_with(query)
            || self.refs.iter().any(|name| name.name.to_lowercase().contains(query))
    }
}

/// Une branche locale ou distante, pour les menus et les filtres.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    /// `refs/heads/…` ou `refs/remotes/…`
    pub full: String,
    pub name: String,
    pub remote: bool,
    pub current: bool,
    pub time: i64,
}

/// Où en est la branche courante.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Head {
    pub hash: Option<String>,
    /// `None` quand HEAD est détaché.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub changed: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct History {
    pub commits: Vec<Commit>,
    /// Les commits de la branche courante seulement.
    pub line: Vec<Commit>,
    pub branches: Vec<Branch>,
    pub head: Head,
    /// Il reste des commits plus anciens que la limite demandée.
    pub more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    /// Références complètes à montrer ; vide : toutes.
    pub refs: Vec<String>,
    pub remotes: bool,
    pub limit: usize,
}

struct Stash {
    hash: String,
    base: String,
    /// Commits internes au stash (index, fichiers non suivis) : jamais montrés.
    hidden: Vec<String>,
    name: String,
}

pub fn head(repo: &Repo) -> Result<Head> {
    let text = repo.read(&["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"])?;
    let mut head = Head::default();
    let mut fields = text.split('\0');
    while let Some(field) = fields.next() {
        if let Some(header) = field.strip_prefix("# branch.") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
            match key {
                "oid" if value != "(initial)" => head.hash = Some(value.into()),
                "head" if value != "(detached)" => head.branch = Some(value.into()),
                "upstream" => head.upstream = Some(value.into()),
                "ab" => {
                    for part in value.split(' ') {
                        if let Some(count) = part.strip_prefix('+') {
                            head.ahead = count.parse().unwrap_or(0);
                        } else if let Some(count) = part.strip_prefix('-') {
                            head.behind = count.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
        } else if !field.is_empty() && !field.starts_with('#') {
            head.changed += 1;
            // Un renommage porte l'ancien chemin dans le champ suivant.
            if field.starts_with("2 ") {
                fields.next();
            }
        }
    }
    Ok(head)
}

fn stashes(repo: &Repo) -> Vec<Stash> {
    let Ok(text) = repo.read(&["stash", "list", "-z", "--format=%H%x1f%P%x1f%gd"]) else {
        return Vec::new();
    };
    text.split('\0')
        .filter_map(|line| {
            let mut fields = line.split('\x1f');
            let hash = fields.next().filter(|hash| is_object_id(hash))?.to_owned();
            let mut parents = fields.next()?.split(' ').map(str::to_owned);
            let base = parents.next()?;
            Some(Stash { hash, base, hidden: parents.collect(), name: fields.next()?.to_owned() })
        })
        .collect()
}

fn references(repo: &Repo, head: &Head) -> Result<(HashMap<String, Vec<Ref>>, Vec<Branch>)> {
    // `%(*objectname)` : le commit visé par un tag annoté.
    let text = repo.read(&[
        "for-each-ref",
        "--sort=-committerdate",
        "--format=%(refname)%1f%(objectname)%1f%(*objectname)%1f%(symref)%1f%(committerdate:unix)",
        "refs/heads",
        "refs/remotes",
        "refs/tags",
    ])?;
    let mut refs: HashMap<String, Vec<Ref>> = HashMap::new();
    let mut branches = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\x1f').collect();
        let [full, object, peeled, symref, time] = fields[..] else { continue };
        // `origin/HEAD` ne fait que répéter une autre branche.
        if !symref.is_empty() {
            continue;
        }
        let target = if peeled.is_empty() { object } else { peeled };
        let time = time.parse().unwrap_or(0);
        let (kind, name) = if let Some(name) = full.strip_prefix("refs/heads/") {
            let current = head.branch.as_deref() == Some(name);
            branches.push(Branch { full: full.into(), name: name.into(), remote: false, current, time });
            (RefKind::Branch { current }, name)
        } else if let Some(name) = full.strip_prefix("refs/remotes/") {
            branches.push(Branch { full: full.into(), name: name.into(), remote: true, current: false, time });
            (RefKind::Remote, name)
        } else if let Some(name) = full.strip_prefix("refs/tags/") {
            (RefKind::Tag, name)
        } else {
            continue;
        };
        refs.entry(target.into()).or_default().push(Ref { kind, name: name.into() });
    }
    Ok((refs, branches))
}

fn rank(kind: &RefKind) -> u8 {
    match kind {
        RefKind::Head => 0,
        RefKind::Branch { current: true } => 1,
        RefKind::Branch { .. } => 2,
        RefKind::Remote => 3,
        RefKind::Tag => 4,
        RefKind::Stash => 5,
    }
}

pub fn history(repo: &Repo, query: &Query) -> Result<History> {
    let head = head(repo)?;
    let (mut refs, branches) = references(repo, &head)?;
    let stashes = if query.refs.is_empty() { stashes(repo) } else { Vec::new() };
    for stash in &stashes {
        refs.entry(stash.hash.clone())
            .or_default()
            .push(Ref { kind: RefKind::Stash, name: stash.name.clone() });
    }
    if let (None, Some(hash)) = (&head.branch, &head.hash) {
        refs.entry(hash.clone()).or_default().push(Ref { kind: RefKind::Head, name: "HEAD".into() });
    }
    for list in refs.values_mut() {
        list.sort_by_key(|item| rank(&item.kind));
    }

    // Les révisions passent par l'entrée standard : un nom de branche ne peut
    // alors ni être pris pour une option, ni dépasser la taille d'une commande.
    let mut revisions = String::new();
    if query.refs.is_empty() {
        if head.hash.is_some() {
            revisions.push_str("HEAD\n");
        }
        revisions.push_str("--branches\n--tags\n");
        if query.remotes {
            revisions.push_str("--remotes\n");
        }
        for stash in &stashes {
            revisions.push_str(&stash.hash);
            revisions.push('\n');
        }
    } else {
        let known: HashSet<&str> = branches.iter().map(|branch| branch.full.as_str()).collect();
        for name in query.refs.iter().filter(|name| known.contains(name.as_str())) {
            revisions.push_str(name);
            revisions.push('\n');
        }
    }

    let mut line = Vec::new();
    if head.hash.is_some() {
        let count = format!("--max-count={}", query.limit);
        line = parse(&repo.read(&["log", "--no-show-signature", "--no-color", "--encoding=UTF-8", "-z", &count, FORMAT, "HEAD", "--"])?)?;
        for commit in &mut line {
            commit.refs = refs.get(&commit.hash).cloned().unwrap_or_default();
        }
    }

    let mut commits = Vec::new();
    let mut more = false;
    if head.changed > 0 {
        commits.push(Commit {
            hash: WORKTREE.into(),
            parents: head.hash.iter().cloned().collect(),
            ..Commit::default()
        });
    }
    if !revisions.is_empty() && (head.hash.is_some() || !branches.is_empty()) {
        let hidden: HashSet<&str> =
            stashes.iter().flat_map(|stash| stash.hidden.iter().map(String::as_str)).collect();
        let bases: HashMap<&str, &str> =
            stashes.iter().map(|stash| (stash.hash.as_str(), stash.base.as_str())).collect();
        let limit = query.limit + hidden.len() + 1;
        let text = repo.with_input(
            &[
                "log",
                "--stdin",
                "--date-order",
                "--no-show-signature",
                "--no-color",
                "--encoding=UTF-8",
                "-z",
                &format!("--max-count={limit}"),
                FORMAT,
            ],
            revisions.as_bytes(),
        )?;
        let mut loaded = parse(&text)?;
        loaded.retain(|commit| !hidden.contains(commit.hash.as_str()));
        more = loaded.len() > query.limit;
        loaded.truncate(query.limit);
        for commit in &mut loaded {
            if let Some(base) = bases.get(commit.hash.as_str()) {
                commit.parents = vec![(*base).to_owned()];
            }
            commit.refs = refs.remove(&commit.hash).unwrap_or_default();
        }
        commits.append(&mut loaded);
    }
    Ok(History { commits, line, branches, head, more })
}

fn parse(text: &str) -> Result<Vec<Commit>> {
    text.split('\0')
        .filter(|record| !record.is_empty())
        .map(|record| {
            let mut fields = record.splitn(6, '\x1f');
            let mut next = || fields.next().unwrap_or_default().to_owned();
            let hash = next();
            if !is_object_id(&hash) {
                return Err(format!("git log: enregistrement illisible ({hash:.20})"));
            }
            let parents = next().split(' ').filter(|parent| !parent.is_empty()).map(str::to_owned).collect();
            Ok(Commit {
                hash,
                parents,
                author: next(),
                email: next(),
                time: next().parse().unwrap_or(0),
                subject: next(),
                refs: Vec::new(),
            })
        })
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Details {
    pub message: String,
    pub committer: String,
    /// Branches et tags qui contiennent le commit.
    pub contained: Vec<String>,
}

pub fn details(repo: &Repo, hash: &str) -> Result<Details> {
    if !is_object_id(hash) {
        return Err(crate::strings::invalid_id(hash));
    }
    let text = repo.read(&["show", "--no-patch", "--no-show-signature", "--encoding=UTF-8", "--format=%cn%x1f%B", hash, "--"])?;
    let (committer, message) = text.split_once('\x1f').unwrap_or(("", &text));
    let contained = repo
        .read(&["for-each-ref", "--format=%(refname)%09%(refname:short)", &format!("--contains={hash}"), "refs/heads", "refs/remotes", "refs/tags"])
        .map(|text| text.lines().filter_map(|line| line.split_once('\t')).filter(|(full, _)| !full.ends_with("/HEAD")).map(|(_, name)| name.to_owned()).collect())
        .unwrap_or_default();
    Ok(Details { message: message.trim_end().into(), committer: committer.into(), contained })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testing::Sandbox;

    fn all(limit: usize) -> Query {
        Query { refs: vec![], remotes: true, limit }
    }

    #[test]
    fn an_empty_repository_has_no_commit() {
        let sandbox = Sandbox::new();
        let history = history(&sandbox.repo, &all(10)).unwrap();
        assert!(history.commits.is_empty());
        assert_eq!(history.head.branch.as_deref(), Some("main"));
        assert_eq!(history.head.hash, None);
    }

    #[test]
    fn refs_worktree_and_stashes_are_listed() {
        let sandbox = Sandbox::new();
        sandbox.write("a.txt", "un\n");
        let first = sandbox.commit("Premier : é\tà");
        sandbox.git(&["tag", "-a", "v1", "-m", "version"]);
        sandbox.git(&["branch", "feat/a"]);
        sandbox.write("a.txt", "deux\n");
        sandbox.write("nouveau.txt", "x\n");
        sandbox.git(&["stash", "push", "-q", "-u"]);
        sandbox.write("b.txt", "x\n");

        let history = history(&sandbox.repo, &all(10)).unwrap();
        assert!(history.commits[0].is_worktree());
        assert_eq!(history.commits[0].parents, [first.clone()]);
        let stash = &history.commits[1];
        assert_eq!(stash.refs[0].kind, RefKind::Stash);
        assert_eq!(stash.parents, [first.clone()], "les commits internes du stash sont cachés");
        assert_eq!(history.commits.len(), 3);
        let commit = &history.commits[2];
        assert_eq!(commit.subject, "Premier : é\tà");
        let names: Vec<_> = commit.refs.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["main", "feat/a", "v1"]);
        assert_eq!(history.head.changed, 1);
    }

    #[test]
    fn the_limit_and_the_branch_filter_apply() {
        let sandbox = Sandbox::new();
        sandbox.commit("un");
        sandbox.git(&["checkout", "-q", "-b", "autre"]);
        sandbox.commit("deux");
        sandbox.git(&["checkout", "-q", "main"]);
        sandbox.commit("trois");
        assert!(history(&sandbox.repo, &all(2)).unwrap().more);
        assert!(!history(&sandbox.repo, &all(3)).unwrap().more);

        let only = Query { refs: vec!["refs/heads/autre".into(), "--all".into()], remotes: true, limit: 10 };
        let subjects: Vec<_> =
            history(&sandbox.repo, &only).unwrap().commits.into_iter().map(|commit| commit.subject).collect();
        assert_eq!(subjects, ["deux", "un"], "une valeur inconnue est ignorée");
    }

    #[test]
    fn ahead_behind_and_renames_are_counted() {
        let sandbox = Sandbox::new();
        sandbox.write("a.txt", "un\ndeux\ntrois\n");
        sandbox.commit("un");
        let remote = tempfile::tempdir().unwrap();
        Sandbox::git_in(remote.path(), &["init", "-q", "--bare"]);
        sandbox.git(&["remote", "add", "origin", remote.path().to_str().unwrap()]);
        sandbox.git(&["push", "-q", "-u", "origin", "main"]);
        sandbox.commit("deux");
        sandbox.git(&["mv", "a.txt", "b.txt"]);
        let head = head(&sandbox.repo).unwrap();
        assert_eq!((head.ahead, head.behind, head.changed), (1, 0, 1));
        assert_eq!(head.upstream.as_deref(), Some("origin/main"));
    }

    #[test]
    fn details_tell_the_message_and_what_contains_the_commit() {
        let sandbox = Sandbox::new();
        let hash = sandbox.commit("Titre\n\nCorps du message");
        let details = details(&sandbox.repo, &hash).unwrap();
        assert_eq!(details.message, "Titre\n\nCorps du message");
        assert_eq!(details.contained, ["main"]);
        assert!(super::details(&sandbox.repo, "--all").is_err());
    }
}
