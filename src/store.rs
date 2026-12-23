//! L'état d'un dépôt ouvert, partagé par toutes les vues.
//!
//! Lui seul lance git. Il surveille le dossier, relit ce qui a changé en tâche
//! de fond et prévient les vues ; elles n'ont qu'à dessiner ce qu'il contient.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use gpui_kit::{App, AppContext as _, Context, EventEmitter, SharedString, Task};
use notify::Watcher as _;

use crate::{
    config::Config,
    git::{
        self, Repo,
        diff::{self, Patch, Scope},
        graph::{self, Graph},
        log::{self, History, Query},
        ops,
    },
    lsp, strings,
};

const FIRST_COMMITS: usize = 1000;
const MORE_COMMITS: usize = 3000;

/// Où une vue demande à l'app de se rendre.
#[derive(Clone, Debug, PartialEq)]
pub enum Destination {
    Changes,
    File { path: SharedString, line: usize },
    Graph(Option<String>),
    /// Poser cette question à Claude ; vide : seulement ouvrir la conversation.
    Claude(String),
}

pub enum StoreEvent {
    Go(Destination),
    /// Commits, références ou état de la branche.
    History,
    /// Un patch est arrivé. `reset` : on regarde autre chose qu'avant.
    Patch { reset: bool },
    /// Le contenu du dossier a peut-être changé.
    Files,
    Notice { error: bool, title: SharedString, text: SharedString },
}

pub struct Store {
    pub repo: Repo,
    pub history: Arc<History>,
    pub graph: Arc<Graph>,
    /// Branche à laquelle la comparaison se réfère.
    pub base: Option<SharedString>,
    pub query: Query,
    pub scope: Scope,
    pub patch: Patch,
    pub patch_error: Option<SharedString>,
    pub loading_patch: bool,
    pub ready: bool,
    /// L'opération en cours, une seule à la fois.
    pub busy: Option<SharedString>,
    /// Le fichier à montrer une fois le patch chargé.
    pub wanted_file: Option<SharedString>,
    lsp: Arc<lsp::Client>,
    _definition: Task<()>,
    chosen: bool,
    ignored: Arc<Mutex<HashSet<PathBuf>>>,
    refreshing: bool,
    refresh_again: bool,
    patch_revision: usize,
    _patch_task: Task<()>,
    _watcher: Option<notify::RecommendedWatcher>,
    _tasks: Vec<Task<()>>,
}

impl EventEmitter<StoreEvent> for Store {}

impl Store {
    pub fn new(repo: Repo, cx: &mut Context<Self>) -> Self {
        let ignored = Arc::new(Mutex::new(HashSet::new()));
        let (watcher, watching) = watch(&repo, ignored.clone(), cx);
        let mut this = Self {
            lsp: Arc::new(lsp::Client::new(repo.root().to_path_buf())),
            _definition: Task::ready(()),
            repo,
            history: Arc::default(),
            graph: Arc::default(),
            base: None,
            query: Query { refs: Vec::new(), remotes: Config::settings(cx).show_remotes, limit: FIRST_COMMITS },
            scope: Scope::Worktree,
            patch: Patch::default(),
            patch_error: None,
            loading_patch: true,
            ready: false,
            busy: None,
            wanted_file: None,
            chosen: false,
            ignored,
            refreshing: false,
            refresh_again: false,
            patch_revision: 0,
            _patch_task: Task::ready(()),
            _watcher: watcher,
            _tasks: vec![watching, Self::fetch_loop(cx)],
        };
        this.refresh(cx);
        this
    }

    fn fetch_loop(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut waited = 0;
            loop {
                cx.background_executor().timer(Duration::from_secs(60)).await;
                waited += 1;
                let Ok(repo) = this.read_with(cx, |this, cx| {
                    let every = Config::settings(cx).fetch_minutes;
                    (every > 0 && waited >= every && this.busy.is_none()).then(|| this.repo.clone())
                }) else {
                    return;
                };
                if let Some(repo) = repo {
                    waited = 0;
                    // Hors ligne, un échec ne mérite pas une alerte toutes les dix minutes.
                    let fetched = cx.background_spawn(async move { ops::fetch(&repo) }).await;
                    if fetched.is_ok() && this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                        return;
                    }
                }
            }
        })
    }

    /// Relit l'historique, puis le patch s'il peut avoir changé.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            self.refresh_again = true;
            return;
        }
        self.refreshing = true;
        let (repo, query) = (self.repo.clone(), self.query.clone());
        let (old, ignored) = (self.history.clone(), self.ignored.clone());
        let task = cx.background_spawn(async move {
            let directories = repo
                .bytes(&["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"])
                .unwrap_or_default();
            *ignored.lock().unwrap() = directories
                .split(|byte| *byte == 0)
                .filter(|path| path.ends_with(b"/"))
                .map(|path| repo.root().join(String::from_utf8_lossy(path).trim_end_matches('/')))
                .collect();
            let history = log::history(&repo, &query)?;
            if *old == history {
                return Ok(None);
            }
            let graph = graph::layout(
                history.commits.iter().map(|commit| (commit.hash.as_str(), commit.parents.as_slice())),
            );
            Ok::<_, String>(Some((history, graph, diff::base_branch(&repo))))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.refreshing = false;
                let first = !this.ready;
                this.ready = true;
                match result {
                    Ok(Some((history, graph, base))) => {
                        this.history = Arc::new(history);
                        this.graph = Arc::new(graph);
                        this.base = base.map(Into::into);
                        cx.emit(StoreEvent::History);
                    }
                    Ok(None) => {}
                    Err(error) => this.notice(true, strings::could_not_read(), error, cx),
                }
                if first && !this.chosen {
                    // Rien en cours : autant ouvrir sur le dernier commit.
                    if let (0, Some(hash)) = (this.history.head.changed, this.history.head.hash.clone()) {
                        this.scope = Scope::Commit(hash);
                    }
                }
                if first || matches!(this.scope, Scope::Worktree | Scope::Branch | Scope::Range { to: None, .. }) {
                    this.load_patch(first, cx);
                }
                cx.emit(StoreEvent::Files);
                cx.notify();
                if std::mem::take(&mut this.refresh_again) {
                    this.refresh(cx);
                }
            });
        })
        .detach();
    }

    /// Regarde autre chose, et va au fichier `file` s'il en fait partie.
    pub fn select(&mut self, scope: Scope, file: Option<SharedString>, cx: &mut Context<Self>) {
        self.chosen = true;
        self.wanted_file = file;
        if self.scope == scope {
            if self.wanted_file.is_some() && !self.loading_patch {
                cx.emit(StoreEvent::Patch { reset: false });
            }
            return;
        }
        self.scope = scope;
        self.patch = Patch::default();
        self.patch_error = None;
        self.load_patch(true, cx);
        cx.emit(StoreEvent::Files);
    }

    pub fn reload_patch(&mut self, cx: &mut Context<Self>) {
        self.load_patch(false, cx);
    }

    fn load_patch(&mut self, reset: bool, cx: &mut Context<Self>) {
        self.patch_revision += 1;
        let revision = self.patch_revision;
        self.loading_patch = self.loading_patch || reset;
        let reset = self.loading_patch;
        let (repo, scope) = (self.repo.clone(), self.scope.clone());
        let ignore_whitespace = Config::settings(cx).ignore_whitespace;
        let old = self.patch.fingerprint;
        let task = cx.background_spawn(async move { diff::load(&repo, &scope, ignore_whitespace) });
        self._patch_task = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.patch_revision != revision {
                    return;
                }
                this.loading_patch = false;
                match result {
                    Ok(patch) => {
                        this.patch_error = None;
                        if reset || patch.fingerprint != old {
                            this.patch = patch;
                            cx.emit(StoreEvent::Patch { reset });
                        }
                    }
                    Err(error) => {
                        this.patch = Patch::default();
                        this.patch_error = Some(error.into());
                        cx.emit(StoreEvent::Patch { reset: true });
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    pub fn set_query(&mut self, edit: impl FnOnce(&mut Query), cx: &mut Context<Self>) {
        let old = self.query.clone();
        edit(&mut self.query);
        if self.query != old {
            self.refresh(cx);
        }
    }

    pub fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.history.more && !self.refreshing {
            self.set_query(|query| query.limit += MORE_COMMITS, cx);
        }
    }

    pub fn go(&mut self, destination: Destination, cx: &mut Context<Self>) {
        cx.emit(StoreEvent::Go(destination));
    }

    pub fn notice(
        &mut self,
        error: bool,
        title: impl Into<SharedString>,
        text: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        cx.emit(StoreEvent::Notice { error, title: title.into(), text: text.into() });
    }

    /// Lance une action git en tâche de fond, dit ce qu'il en est, puis relit le
    /// dépôt. `done` reçoit la réussite, pour enchaîner ou vider un champ.
    pub fn run(
        &mut self,
        label: &'static str,
        action: impl FnOnce(&Repo) -> git::Result<String> + Send + 'static,
        done: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.busy.is_some() {
            return;
        }
        self.busy = Some(label.into());
        cx.notify();
        let repo = self.repo.clone();
        let task = cx.background_spawn(async move { action(&repo) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                let ok = result.is_ok();
                match result {
                    Ok(text) => this.notice(false, text, "", cx),
                    Err(error) => this.notice(true, label, error, cx),
                }
                done(this, ok, cx);
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Demande où est défini le nom à cette position. `text` : ce qui est affiché,
    /// à comparer au disque, seul état que connaît le serveur de langage.
    pub fn definition(
        &self,
        path: &str,
        line: u32,
        column: u32,
        text: Option<SharedString>,
        cx: &App,
    ) -> Task<Result<Vec<lsp::Location>, String>> {
        let (client, full) = (self.lsp.clone(), self.repo.root().join(path));
        cx.background_spawn(async move {
            let disk = std::fs::read_to_string(&full).map_err(|error| error.to_string())?;
            if text.is_some_and(|text| *text != *disk) {
                return Err(strings::worktree_only().into());
            }
            client.definition(&full, &disk, line, column)
        })
    }

    pub fn go_to_definition(
        &mut self,
        path: SharedString,
        line: u32,
        column: u32,
        text: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let Some(language) = lsp::language(&path) else {
            return self.notice(false, strings::definition_languages(), "", cx);
        };
        if !self.lsp.is_ready(language) {
            self.notice(false, strings::lsp_starting(), "", cx);
        }
        let task = self.definition(&path, line, column, text, cx);
        self._definition = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(found) => match found.first() {
                    Some(location) => this.show_location(&location.path, location.line as usize + 1, cx),
                    None => this.notice(false, strings::definition_not_found(), "", cx),
                },
                Err(error) => this.notice(true, strings::go_to_definition(), error, cx),
            });
        });
    }

    /// Depuis un diff on ne connaît qu'une ligne : elle doit être la même sur le disque.
    pub fn definition_from_diff(
        &mut self,
        path: SharedString,
        line: u32,
        column: u32,
        text: SharedString,
        cx: &mut Context<Self>,
    ) {
        let disk = std::fs::read_to_string(self.repo.root().join(path.as_str())).unwrap_or_default();
        if disk.lines().nth(line as usize) != Some(text.trim_end_matches(['\r', '\n'])) {
            return self.notice(true, strings::go_to_definition(), strings::worktree_only(), cx);
        }
        self.go_to_definition(path, line, column, None, cx);
    }

    pub fn show_location(&mut self, path: &Path, line: usize, cx: &mut Context<Self>) {
        let path = path.strip_prefix(self.repo.root()).unwrap_or(path).to_string_lossy().into_owned().into();
        self.go(Destination::File { path, line }, cx);
    }

    pub fn checkout(&mut self, name: String, remote: bool, cx: &mut Context<Self>) {
        self.run(
            strings::switch_branch(),
            move |repo| {
                let branch = if remote {
                    ops::checkout_remote(repo, &name)?
                } else {
                    ops::checkout_branch(repo, &name)?;
                    name
                };
                Ok(strings::on_branch(&branch))
            },
            |_, _, _| {},
            cx,
        );
    }

    /// Le commit dont on parcourt les fichiers ; `None` : le dossier de travail.
    pub fn revision(&self) -> Option<&str> {
        match &self.scope {
            Scope::Commit(hash) | Scope::Range { to: Some(hash), .. } => Some(hash),
            Scope::Worktree | Scope::Branch | Scope::Range { to: None, .. } => None,
        }
    }

    pub fn commit(&self, hash: &str) -> Option<&log::Commit> {
        self.history.commits.iter().chain(&self.history.line).find(|commit| commit.hash == hash)
    }

    pub fn scope_title(&self) -> SharedString {
        let short = |hash: &str| hash.get(..8).unwrap_or(hash).to_owned();
        match &self.scope {
            Scope::Worktree => strings::uncommitted().into(),
            Scope::Branch => format!(
                "{} → {}",
                self.base.as_deref().unwrap_or("?"),
                self.history.head.branch.as_deref().unwrap_or("HEAD")
            )
            .into(),
            Scope::Commit(hash) => {
                self.commit(hash).map_or_else(|| short(hash), |commit| commit.subject.clone()).into()
            }
            Scope::Range { from, to } => {
                format!("{} → {}", short(from), to.as_deref().map_or_else(|| strings::working_tree().into(), short)).into()
            }
        }
    }
}

/// Surveille le dossier et ne réveille l'app que pour ce qui compte : ni les
/// dossiers ignorés (compilation, dépendances), ni les objets internes de git.
fn watch(
    repo: &Repo,
    ignored: Arc<Mutex<HashSet<PathBuf>>>,
    cx: &mut Context<Store>,
) -> (Option<notify::RecommendedWatcher>, Task<()>) {
    let (sender, receiver) = smol::channel::bounded::<()>(1);
    let git_dir = repo.git_dir().to_path_buf();
    let watched_git = git_dir.clone();
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        let ignored = ignored.lock().unwrap();
        if event.paths.iter().any(|path| matters(path, &watched_git, &ignored)) {
            let _ = sender.try_send(());
        }
    });
    let watcher = watcher.ok().and_then(|mut watcher| {
        watcher.watch(repo.root(), notify::RecursiveMode::Recursive).ok()?;
        if !git_dir.starts_with(repo.root()) {
            // Un worktree secondaire : son état git vit ailleurs.
            let common = repo.line(&["rev-parse", "--path-format=absolute", "--git-common-dir"]);
            let common = common.map_or(git_dir, PathBuf::from);
            watcher.watch(&common, notify::RecursiveMode::Recursive).ok()?;
        }
        Some(watcher)
    });
    let task = cx.spawn(async move |this, cx| {
        while receiver.recv().await.is_ok() {
            // Une sauvegarde ou un checkout produit une rafale : on attend sa fin.
            cx.background_executor().timer(Duration::from_millis(250)).await;
            while receiver.try_recv().is_ok() {}
            if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                return;
            }
        }
    });
    (watcher, task)
}

fn matters(path: &Path, git_dir: &Path, ignored: &HashSet<PathBuf>) -> bool {
    if path.extension().is_some_and(|extension| extension == "lock") && path.starts_with(git_dir) {
        return false;
    }
    if let Ok(inside) = path.strip_prefix(git_dir) {
        return !inside.starts_with("objects") && !inside.starts_with("logs") && !inside.as_os_str().is_empty();
    }
    !path.ancestors().any(|ancestor| ignored.contains(ancestor))
}

/// Compte les lignes d'un patch, par fichier.
pub fn totals(patch: &Patch) -> (usize, usize) {
    patch.files.iter().fold((0, 0), |(added, deleted), file| (added + file.additions(), deleted + file.deletions()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_meaningful_paths_wake_the_app() {
        let git = Path::new("/r/.git");
        let ignored = HashSet::from([PathBuf::from("/r/target")]);
        for (path, expected) in [
            ("/r/src/main.rs", true),
            ("/r/Cargo.lock", true),
            ("/r/target/debug/x", false),
            ("/r/.git/index", true),
            ("/r/.git/HEAD", true),
            ("/r/.git/refs/heads/main", true),
            ("/r/.git/index.lock", false),
            ("/r/.git/objects/ab/cd", false),
            ("/r/.git/logs/HEAD", false),
        ] {
            assert_eq!(matters(Path::new(path), git, &ignored), expected, "{path}");
        }
    }
}
