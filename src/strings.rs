//! La table de traduction : tous les textes de l'interface, en français puis en
//! anglais. Une entrée sans l'une des deux langues ne compile pas.

use std::sync::atomic::{AtomicBool, Ordering};

static FRENCH: AtomicBool = AtomicBool::new(true);

pub fn set_french(french: bool) {
    FRENCH.store(french, Ordering::Relaxed);
}

pub fn is_french() -> bool {
    FRENCH.load(Ordering::Relaxed)
}

/// La langue du système, d'après la première langue préférée de macOS.
pub fn system_is_french() -> bool {
    std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLanguages"])
        .output()
        .ok()
        .and_then(|output| {
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            let first = text.split(['(', ')', ',', '"', '\n', ' ']).find(|part| !part.is_empty())?.to_lowercase();
            Some(first.starts_with("fr"))
        })
        .unwrap_or(false)
}

macro_rules! strings {
    ($($name:ident: $fr:literal, $en:literal;)*) => {
        $(pub fn $name() -> &'static str { if is_french() { $fr } else { $en } })*
    };
}

strings! {
    changes: "Changements", "Changes";
    files: "Fichiers", "Files";
    graph: "Graphe", "Graph";
    history: "Historique", "History";
    claude: "Claude", "Claude";

    uncommitted: "Modifications en cours", "Uncommitted changes";
    nothing_uncommitted: "Aucune modification", "No changes";
    branch_comparison: "Comparaison de la branche", "Branch comparison";
    comparison: "Comparaison", "Comparison";
    working_tree: "Dossier de travail", "Working tree";
    no_commits: "Ce dépôt n'a pas encore de commit", "This repository has no commits yet";
    no_changes: "Rien à montrer ici", "Nothing to show here";
    no_changes_hint: "Choisissez un autre commit dans l'historique.", "Choose another commit in the history.";
    clean_hint: "Le dossier de travail est identique au dernier commit.", "The working tree matches the last commit.";
    no_match: "Aucun résultat", "No results";
    loading: "Lecture…", "Loading…";
    could_not_read: "Lecture impossible", "Couldn't read this";
    truncated: "Diff trop volumineux : seul le début est affiché.", "This diff is very large: only its start is shown.";

    group_code: "Code", "Code";
    group_tests: "Tests", "Tests";
    group_docs: "Documentation", "Docs";
    group_generated: "Fichiers générés", "Generated";

    filter_files: "Filtrer les fichiers", "Filter files";
    search_commits: "Rechercher un commit", "Search commits";
    find_in_diff: "Rechercher dans le diff", "Find in diff";
    find_next: "Résultat suivant", "Next match";
    find_previous: "Résultat précédent", "Previous match";
    close: "Fermer", "Close";
    cancel: "Annuler", "Cancel";

    unified: "Unifié", "Unified";
    side_by_side: "Côte à côte", "Side by side";
    ignore_whitespace: "Ignorer les espaces", "Ignore whitespace";
    wrap_lines: "Retour à la ligne", "Wrap long lines";
    expand_context: "Déplier les lignes inchangées", "Expand unchanged lines";
    collapse_context: "Replier les lignes inchangées", "Collapse unchanged lines";
    display_options: "Options d'affichage", "Display options";
    next_change: "Changement suivant", "Next change";
    previous_change: "Changement précédent", "Previous change";
    next_file: "Fichier suivant", "Next file";
    previous_file: "Fichier précédent", "Previous file";
    ship_menu: "Publier…", "Ship…";
    ask_claude: "Demander à Claude", "Ask Claude";
    viewed: "Vu", "Viewed";
    open_file: "Ouvrir le fichier", "Open file";
    copy_path: "Copier le chemin", "Copy path";
    copied: "Copié", "Copied";
    reveal: "Afficher dans le Finder", "Show in Finder";
    binary_or_large: "Ce fichier est binaire ou trop volumineux pour être affiché.", "This file is binary or too large to display.";
    pick_file: "Choisissez un fichier", "Choose a file";
    preview: "Aperçu", "Preview";
    source: "Source", "Source";
    go_back: "Position précédente", "Go back";
    go_forward: "Position suivante", "Go forward";
    go_to_definition: "Aller à la définition", "Go to definition";
    definition_not_found: "Aucune définition trouvée", "No definition found";
    definition_languages: "La définition se cherche en Rust, TypeScript et JavaScript", "Definitions work for Rust, TypeScript and JavaScript";
    lsp_starting: "Démarrage du serveur de langage…", "Starting the language server…";
    worktree_only: "Disponible dans le dossier de travail seulement", "Available in the working tree only";

    commit_message: "Message du commit", "Commit message";
    commit: "Commiter", "Commit";
    commit_and_push: "Commiter et pousser", "Commit and push";
    committed: "Commit créé", "Commit created";
    generate_message: "Écrire le message avec Claude", "Write the message with Claude";
    generating: "Claude écrit le message…", "Claude is writing the message…";
    ship: "Publier", "Ship";
    ship_title: "Publier les modifications", "Ship changes";
    nothing_to_ship: "Rien à publier", "Nothing to ship";
    include_file: "Inclure dans le commit", "Include in the commit";
    include_all: "Tout inclure", "Include all";

    push: "Pousser", "Push";
    pull: "Tirer", "Pull";
    fetch: "Récupérer", "Fetch";
    pushed: "Branche poussée", "Branch pushed";
    pulled: "Branche à jour", "Branch up to date";
    fetched: "Remotes à jour", "Remotes up to date";
    refresh: "Actualiser", "Refresh";

    switch_branch: "Changer de branche", "Switch branch";
    detached: "HEAD détaché", "Detached HEAD";
    search_branches: "Branche ou pull request…", "Branch or pull request…";
    local_branches: "Branches locales", "Local branches";
    remote_branches: "Branches distantes", "Remote branches";
    pull_requests: "Pull requests", "Pull requests";
    loading_pulls: "Lecture des pull requests…", "Loading pull requests…";
    draft: "brouillon", "draft";
    create_branch: "Créer une branche", "Create branch";
    create_branch_here: "Créer une branche ici…", "Create branch here…";
    create_tag: "Créer un tag", "Create tag";
    create_tag_here: "Créer un tag ici…", "Create tag here…";
    branch_name: "Nom de la branche", "Branch name";
    tag_name: "Nom du tag", "Tag name";
    tag_message: "Message (facultatif)", "Message (optional)";
    switch_after: "Passer sur la nouvelle branche", "Switch to the new branch";
    checkout: "Basculer ici", "Check out";
    checkout_commit: "Basculer sur ce commit (HEAD détaché)", "Check out this commit (detached HEAD)";
    branch_created: "Branche créée", "Branch created";
    tag_created: "Tag créé", "Tag created";

    copy_hash: "Copier le hash", "Copy hash";
    copy_subject: "Copier le titre", "Copy subject";
    view_changes: "Voir les changements", "View changes";
    browse_files: "Parcourir les fichiers", "Browse files";
    show_in_graph: "Montrer dans le graphe", "Show in graph";
    compare_with_selected: "Comparer avec la sélection", "Compare with selected";
    compare_with_worktree: "Comparer avec le dossier de travail", "Compare with working tree";

    column_graph: "Graphe", "Graph";
    column_description: "Description", "Description";
    column_date: "Date", "Date";
    column_author: "Auteur", "Author";
    column_commit: "Commit", "Commit";
    all_branches: "Toutes les branches", "All branches";
    show_remotes: "Branches distantes", "Remote branches";
    go_to_head: "Aller à HEAD", "Go to HEAD";
    contained_in: "Présent dans", "Contained in";
    parents: "Parents", "Parents";
    author: "Auteur", "Author";
    committer: "Commiteur", "Committer";
    from: "De", "From";
    to: "À", "To";
    detail_hint: "Cliquez sur un commit pour le détail, ⌘-clic sur un second pour comparer.", "Click a commit for its details, ⌘-click a second one to compare.";

    ask_placeholder: "Une question sur ces changements ?", "Ask about these changes";
    send: "Envoyer", "Send";
    stop: "Arrêter", "Stop";
    new_conversation: "Nouvelle conversation", "New conversation";
    conversations: "Conversations", "Conversations";
    delete_conversation: "Supprimer cette conversation", "Delete this conversation";
    no_conversations: "Aucune conversation", "No conversations";
    explain: "Expliquer", "Explain";
    review: "Relire", "Review";
    summarize: "Résumer", "Summarize";
    suggest_tests: "Proposer des tests", "Suggest tests";
    claude_intro: "Claude lit le diff et le code du dépôt, sans pouvoir rien modifier.", "Claude reads the diff and the repository's code. It cannot change anything.";
    claude_missing: "Claude Code est introuvable. Installez la commande claude, puis relancez l'app.", "Claude Code was not found. Install the claude command, then restart the app.";
    thinking: "Claude réfléchit…", "Claude is thinking…";
    stopped: "Arrêté", "Stopped";
    review_passed: "Relecture : rien de bloquant", "Review: nothing blocking";
    review_failed: "Relecture : à corriger", "Review: needs work";
    copy_answer: "Copier la réponse", "Copy answer";

    comment: "Commentaire", "Comment";
    add_comment: "Ajouter un commentaire", "Add comment";
    add: "Ajouter", "Add";
    comments: "Commentaires", "Comments";
    copy_comments: "Copier pour un agent", "Copy for an agent";
    send_comments: "Envoyer à Claude", "Send to Claude";
    clear_comments: "Effacer les commentaires", "Clear comments";
    remove: "Retirer", "Remove";

    open_folder: "Ouvrir un dossier…", "Open Folder…";
    open_repository: "Ouvrir un dépôt", "Open a repository";
    welcome: "Ouvrez un dépôt git pour commencer", "Open a git repository to start";
    not_a_repository: "Ce dossier n'est pas un dépôt git", "This folder is not a git repository";

    settings: "Réglages", "Settings";
    settings_menu: "Réglages…", "Settings…";
    language: "Langue", "Language";
    automatic: "Automatique", "Automatic";
    appearance: "Apparence", "Appearance";
    light: "Claire", "Light";
    dark: "Sombre", "Dark";
    diff_layout: "Présentation des diffs", "Diff layout";
    code_size: "Taille du code", "Code size";
    auto_fetch: "Récupération automatique", "Automatic fetch";
    never: "Jamais", "Never";
    chat_model: "Modèle des conversations", "Conversation model";
    message_model: "Modèle des messages de commit", "Commit message model";
    default_model: "Par défaut", "Default";

    menu_file: "Fichier", "File";
    menu_edit: "Édition", "Edit";
    menu_view: "Présentation", "View";
    menu_navigate: "Navigation", "Navigate";
    menu_repository: "Dépôt", "Repository";
    menu_window: "Fenêtre", "Window";
    quit: "Quitter Giternium", "Quit Giternium";
    hide: "Masquer Giternium", "Hide Giternium";
    undo: "Annuler", "Undo";
    redo: "Rétablir", "Redo";
    cut: "Couper", "Cut";
    copy: "Copier", "Copy";
    paste: "Coller", "Paste";
    select_all: "Tout sélectionner", "Select All";
    find: "Rechercher", "Find";
    minimize: "Réduire", "Minimize";
    toggle_history: "Panneau de droite", "Right panel";
    toggle_terminal: "Terminal", "Terminal";
    toggle_layout: "Unifié / côte à côte", "Unified / side by side";
    terminal_ended: "Le shell s'est arrêté.", "The shell has ended.";
    restart: "Relancer", "Restart";

    detached_push: "HEAD est détaché : créez d'abord une branche.", "HEAD is detached: create a branch first.";
    no_remote: "Aucun remote où pousser.", "There is no remote to push to.";
    empty_message: "Le message de commit est vide.", "The commit message is empty.";
    unresolved: "Des conflits restent à résoudre.", "Some conflicts are still unresolved.";
    no_file_chosen: "Aucun fichier choisi.", "No file is selected.";
    no_base: "Aucune branche de base trouvée.", "No base branch was found.";
}

fn choose(fr: String, en: String) -> String {
    if is_french() { fr } else { en }
}

pub fn invalid_name(name: &str) -> String {
    choose(format!("Nom invalide : « {name} »"), format!("Invalid name: “{name}”"))
}

pub fn invalid_id(id: &str) -> String {
    choose(format!("Identifiant invalide : {id}"), format!("Invalid object id: {id}"))
}

pub fn unknown_remote(name: &str) -> String {
    choose(format!("Remote inconnu : {name}"), format!("Unknown remote: {name}"))
}

pub fn file_count(count: usize) -> String {
    let s = if count > 1 { "s" } else { "" };
    choose(format!("{count} fichier{s}"), format!("{count} file{}", if count == 1 { "" } else { "s" }))
}

pub fn commit_files(chosen: usize, total: usize) -> String {
    if chosen == total { file_count(total) } else { choose(format!("{chosen} sur {total}"), format!("{chosen} of {total}")) }
}

pub fn server_missing(program: &str) -> String {
    let command = if program == "rust-analyzer" {
        "rustup component add rust-analyzer"
    } else {
        "npm install -g typescript-language-server typescript"
    };
    choose(
        format!("{program} n'est pas installé. Dans un terminal : {command}"),
        format!("{program} is not installed. In a terminal: {command}"),
    )
}

pub fn branch_count(count: usize) -> String {
    choose(format!("{count} branches"), format!("{count} branches"))
}

pub fn uncommitted_count(count: usize) -> String {
    format!("{} ({count})", uncommitted())
}

pub fn checkout_name(name: &str) -> String {
    choose(format!("Basculer sur {name}"), format!("Check out {name}"))
}

pub fn copy_named(name: &str) -> String {
    choose(format!("Copier « {name} »"), format!("Copy “{name}”"))
}

/// Ce que fera « Publier », dit avant de le faire.
pub fn ship_summary(changed: usize, ahead: usize, branch: &str) -> String {
    let s = |count: usize| if count > 1 { "s" } else { "" };
    match (changed, ahead) {
        (0, _) => choose(
            format!("{ahead} commit{} à pousser sur {branch}.", s(ahead)),
            format!("{ahead} commit{} to push to {branch}.", s(ahead)),
        ),
        (_, 0) => choose(
            format!("{changed} fichier{} à commiter, puis pousser sur {branch}.", s(changed)),
            format!("{changed} file{} to commit, then push to {branch}.", s(changed)),
        ),
        _ => choose(
            format!("{changed} fichier{} à commiter, puis pousser avec {ahead} commit{} déjà en attente sur {branch}.", s(changed), s(ahead)),
            format!("{changed} file{} to commit, then push to {branch} along with {ahead} waiting commit{}.", s(changed), s(ahead)),
        ),
    }
}

pub fn on_branch(name: &str) -> String {
    choose(format!("Sur la branche {name}"), format!("On branch {name}"))
}

pub fn minutes(count: u64) -> String {
    choose(format!("Toutes les {count} minutes"), format!("Every {count} minutes"))
}

pub fn matches(current: usize, total: usize) -> String {
    choose(format!("{current} sur {total}"), format!("{current} of {total}"))
}

/// Une date relative courte, puis la date complète au-delà d'une semaine.
pub fn when(time: i64, now: i64) -> String {
    let age = now - time;
    match age {
        ..60 => choose("à l'instant".into(), "just now".into()),
        60..3600 => choose(format!("il y a {} min", age / 60), format!("{} min ago", age / 60)),
        3600..86_400 => choose(format!("il y a {} h", age / 3600), format!("{} h ago", age / 3600)),
        86_400..604_800 => choose(format!("il y a {} j", age / 86_400), format!("{} d ago", age / 86_400)),
        _ => date(time),
    }
}

const MONTHS: [(&str, &str); 12] = [
    ("janv.", "Jan"), ("févr.", "Feb"), ("mars", "Mar"), ("avr.", "Apr"), ("mai", "May"), ("juin", "Jun"),
    ("juil.", "Jul"), ("août", "Aug"), ("sept.", "Sep"), ("oct.", "Oct"), ("nov.", "Nov"), ("déc.", "Dec"),
];

pub fn date(time: i64) -> String {
    let (year, month, day, hour, minute) = local(time);
    let (fr, en) = MONTHS[month as usize - 1];
    choose(
        format!("{day} {fr} {year} {hour:02}:{minute:02}"),
        format!("{day} {en} {year} {hour:02}:{minute:02}"),
    )
}

/// L'heure locale, demandée à la bibliothèque C pour suivre l'heure d'été.
fn local(time: i64) -> (i32, i32, i32, i32, i32) {
    let time = time as libc::time_t;
    let mut parts = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY : les deux pointeurs sont valides ; `localtime_r` écrit `parts`.
    let parts = unsafe {
        libc::localtime_r(&time, parts.as_mut_ptr());
        parts.assume_init()
    };
    (parts.tm_year + 1900, parts.tm_mon + 1, parts.tm_mday, parts.tm_hour, parts.tm_min)
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}
