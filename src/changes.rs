//! Le mode Changes : les fichiers modifiés, leur diff, et de quoi les valider.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        diff::{
            Diff, DiffAnnotation, DiffEvent, DiffFileStatus, DiffLinePosition, DiffLineRange, DiffMode, DiffSide,
            DiffSpanHighlight, DiffState,
        },
        h_flex,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        list::ListItem,
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
        notification::Notification,
        resizable::{h_resizable, resizable_panel},
        scroll::Scrollbar,
        text::TextView,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    chat::Finding,
    claude,
    config::Config,
    git::{
        diff::{Kind, Scope, kind},
        ops,
    },
    lsp,
    store::{Destination, Store, StoreEvent, totals},
    strings, ui,
};

const MAX_MATCHES: usize = 2000;
const FOLDED_CONTEXT: usize = 3;

struct FileInfo {
    path: SharedString,
    old: Option<SharedString>,
    kind: Kind,
    status: DiffFileStatus,
    added: usize,
    deleted: usize,
    mark: u64,
}

#[derive(Clone, Copy)]
enum Row {
    Group { kind: Kind, count: usize },
    File(usize),
}

/// Une remarque laissée sur une ligne.
#[derive(Clone)]
struct Note {
    id: usize,
    position: DiffLinePosition,
    /// Le texte de la ligne, pour la retrouver quand le fichier bouge.
    quote: SharedString,
    text: SharedString,
}

struct Find {
    input: Entity<InputState>,
    matches: Vec<(DiffLinePosition, std::ops::Range<usize>)>,
    current: usize,
    _subscription: Subscription,
}

#[derive(Clone)]
enum Card {
    Note { id: usize, text: SharedString },
    Draft(Entity<TextareaState>),
    Finding(Finding),
}

pub struct ChangesView {
    store: Entity<Store>,
    diff: Entity<DiffState>,
    files: Rc<Vec<FileInfo>>,
    rows: Rc<Vec<Row>>,
    filter: Entity<InputState>,
    folded: HashSet<Kind>,
    /// Fichiers laissés hors du prochain commit.
    excluded: HashSet<SharedString>,
    viewed: HashSet<u64>,
    selected: Option<SharedString>,
    scroll: UniformListScrollHandle,
    message: Entity<TextareaState>,
    writing: bool,
    find: Option<Find>,
    notes: HashMap<Scope, Vec<Note>>,
    next_note: usize,
    draft: Option<(DiffLinePosition, SharedString, Entity<TextareaState>)>,
    findings: Option<(Scope, Vec<Finding>)>,
    expanded: bool,
    _subscriptions: Vec<Subscription>,
}

impl ChangesView {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mode = mode(cx);
        let diff = cx.new(|cx| {
            DiffState::new([], cx).with_mode(mode).with_context_lines(Some(FOLDED_CONTEXT))
        });
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(strings::filter_files()).clean_on_escape());
        let message = cx.new(|cx| TextareaState::new(window, cx).placeholder(strings::commit_message()));
        let subscriptions = vec![
            cx.subscribe_in(&store, window, |this, _, event, _, cx| match event {
                StoreEvent::Patch { reset } => this.show_patch(*reset, cx),
                StoreEvent::History => cx.notify(),
                _ => {}
            }),
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&diff, |_, _, cx| cx.notify()),
            cx.subscribe(&diff, |this, _, event: &DiffEvent, cx| match event {
                DiffEvent::Scrolled => this.follow_scroll(cx),
                DiffEvent::SelectionChanged(Some(range)) => {
                    this.selected = Some(range.path().clone());
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.rebuild_rows(cx);
                }
            }),
            cx.observe_global::<Config>(|this, cx| {
                let mode = self::mode(cx);
                if this.diff.read(cx).mode() != mode {
                    this.diff.update(cx, |diff, cx| diff.set_mode(mode, cx));
                }
                cx.notify();
            }),
        ];
        let viewed = Config::get(cx).viewed(store.read(cx).repo.root());
        let mut this = Self {
            store,
            diff,
            files: Rc::default(),
            rows: Rc::default(),
            filter,
            folded: HashSet::from([Kind::Generated]),
            excluded: HashSet::new(),
            viewed,
            selected: None,
            scroll: UniformListScrollHandle::new(),
            message,
            writing: false,
            find: None,
            notes: HashMap::new(),
            next_note: 0,
            draft: None,
            findings: None,
            expanded: false,
            _subscriptions: subscriptions,
        };
        this.show_patch(true, cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.diff.focus_handle(cx).focus(window, cx);
    }

    fn show_patch(&mut self, reset: bool, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let wanted = store.update(cx, |store, _| store.wanted_file.take());
        let store = store.read(cx);
        let scope = store.scope.clone();
        let patch = store.patch.clone();
        self.files = Rc::new(
            patch
                .files
                .iter()
                .zip(&patch.marks)
                .map(|(file, mark)| FileInfo {
                    path: file.path().clone(),
                    old: file.original_path().filter(|old| *old != file.path()).cloned(),
                    kind: kind(file.path()),
                    status: file.status(),
                    added: file.additions(),
                    deleted: file.deletions(),
                    mark: *mark,
                })
                .collect(),
        );
        // Ce qui est généré ou déjà vu reste replié ; une simple relecture
        // garde en plus ce que l'utilisateur a replié et l'endroit où il lit.
        let diff = self.diff.read(cx);
        let top = (!reset).then(|| {
            [DiffSide::Modified, DiffSide::Original].into_iter().find_map(|side| diff.top_visible_line(side))
        });
        let known: HashSet<SharedString> = diff.files().iter().map(|file| file.path().clone()).collect();
        let collapsed: Vec<SharedString> = self
            .files
            .iter()
            .filter(|file| {
                if !reset && known.contains(&file.path) {
                    diff.is_file_collapsed(&file.path)
                } else {
                    file.kind == Kind::Generated || self.viewed.contains(&file.mark)
                }
            })
            .map(|file| file.path.clone())
            .collect();
        let expanded = self.expanded && !reset;
        self.expanded = expanded;
        self.diff.update(cx, |diff, cx| {
            diff.set_files(patch.files, cx);
            diff.set_files_collapsed(collapsed, true, cx);
            if expanded {
                diff.expand_unchanged(cx);
            }
            if let Some(top) = top.flatten()
                && !diff.is_file_collapsed(top.path())
                && diff.has_line(&top)
            {
                diff.scroll_to_line(top, cx);
            }
        });
        if reset {
            self.selected = self.files.first().map(|file| file.path.clone());
            self.draft = None;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        let paths: HashSet<&SharedString> = self.files.iter().map(|file| &file.path).collect();
        if scope == Scope::Worktree {
            self.excluded.retain(|path| paths.contains(path));
        }
        self.move_notes(&scope, cx);
        self.rebuild_rows(cx);
        self.search(false, cx);
        if let Some(path) = wanted {
            self.show_file(&path, cx);
        }
    }

    /// Suit les lignes commentées quand du code est ajouté ou retiré au-dessus.
    fn move_notes(&mut self, scope: &Scope, cx: &App) {
        let Some(notes) = self.notes.get_mut(scope) else { return };
        let files = self.diff.read(cx).files();
        for note in notes {
            let Some(file) = files.iter().find(|file| file.path() == note.position.path()) else { continue };
            let nearest = file
                .source_lines()
                .filter(|(position, text)| position.side() == note.position.side() && **text == note.quote)
                .min_by_key(|(position, _)| position.line().abs_diff(note.position.line()));
            if let Some((position, _)) = nearest {
                note.position = position;
            }
        }
    }

    fn rebuild_rows(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value().to_lowercase();
        let mut rows = Vec::new();
        for kind in [Kind::Code, Kind::Tests, Kind::Docs, Kind::Generated] {
            let files: Vec<usize> = (0..self.files.len())
                .filter(|ix| self.files[*ix].kind == kind && self.files[*ix].path.to_lowercase().contains(&query))
                .collect();
            if files.is_empty() {
                continue;
            }
            rows.push(Row::Group { kind, count: files.len() });
            if !self.folded.contains(&kind) || !query.is_empty() {
                rows.extend(files.into_iter().map(Row::File));
            }
        }
        self.rows = Rc::new(rows);
        cx.notify();
    }

    fn follow_scroll(&mut self, cx: &mut Context<Self>) {
        let diff = self.diff.read(cx);
        let top = [DiffSide::Modified, DiffSide::Original].into_iter().find_map(|side| diff.top_visible_line(side));
        if let Some(top) = top
            && self.selected.as_ref() != Some(top.path())
        {
            self.selected = Some(top.path().clone());
            self.reveal_row();
            cx.notify();
        }
    }

    fn reveal_row(&self) {
        let row = self.rows.iter().position(
            |row| matches!(row, Row::File(ix) if Some(&self.files[*ix].path) == self.selected.as_ref()),
        );
        if let Some(row) = row {
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    pub fn show_file(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(path) = self.files.iter().map(|file| &file.path).find(|other| *other == path).cloned() else { return };
        self.selected = Some(path.clone());
        self.reveal_row();
        self.diff.update(cx, |diff, cx| {
            diff.set_file_collapsed(&path, false, cx);
            diff.scroll_to_file(&path, cx);
        });
        cx.notify();
    }

    pub fn step_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        let order: Vec<usize> =
            self.rows.iter().filter_map(|row| if let Row::File(ix) = row { Some(*ix) } else { None }).collect();
        let current = order.iter().position(|ix| Some(&self.files[*ix].path) == self.selected.as_ref());
        let next = match (current, forward) {
            (None, _) => Some(0),
            (Some(ix), true) => Some(ix + 1),
            (Some(ix), false) => ix.checked_sub(1),
        };
        if let Some(ix) = next.and_then(|next| order.get(next)) {
            let path = self.files[*ix].path.clone();
            self.show_file(&path, cx);
        }
    }

    pub fn step_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.diff.update(cx, |diff, cx| if forward { diff.next_change(cx) } else { diff.previous_change(cx) });
    }

    fn toggle_viewed(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter().find(|file| file.path == path) else { return };
        let viewed = !self.viewed.contains(&file.mark);
        if viewed {
            self.viewed.insert(file.mark);
        } else {
            self.viewed.remove(&file.mark);
        }
        let (mark, root) = (file.mark, self.store.read(cx).repo.root().to_path_buf());
        Config::edit(cx, |config| config.set_viewed(&root, mark, viewed));
        self.diff.update(cx, |diff, cx| diff.set_file_collapsed(path, viewed, cx));
        cx.notify();
    }

    fn toggle_expanded(&mut self, cx: &mut Context<Self>) {
        self.expanded = !self.expanded;
        let expanded = self.expanded;
        self.diff.update(cx, |diff, cx| if expanded { diff.expand_unchanged(cx) } else { diff.collapse_unchanged(cx) });
        cx.notify();
    }

    // ---- Recherche dans le diff

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(strings::find_in_diff()));
            let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => this.search(true, cx),
                InputEvent::PressEnter { shift, .. } => this.step_match(!shift, cx),
                _ => {}
            });
            self.find = Some(Find { input, matches: vec![], current: 0, _subscription: subscription });
        }
        if let Some(find) = &self.find {
            find.input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        }
        cx.notify();
    }

    /// Rend `false` s'il n'y avait pas de recherche à fermer.
    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let open = self.find.take().is_some();
        if open {
            self.focus(window, cx);
            cx.notify();
        }
        open
    }

    fn search(&mut self, jump: bool, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        let query = find.input.read(cx).value().to_lowercase();
        find.matches = if query.is_empty() {
            vec![]
        } else {
            self.diff
                .read(cx)
                .files()
                .iter()
                .flat_map(|file| file.source_lines())
                .flat_map(|(position, text)| {
                    occurrences(text, &query).into_iter().map(move |span| (position.clone(), span))
                })
                .take(MAX_MATCHES)
                .collect()
        };
        find.current = if jump { 0 } else { find.current.min(find.matches.len().saturating_sub(1)) };
        if jump {
            self.show_match(cx);
        }
        cx.notify();
    }

    fn step_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        let count = find.matches.len();
        if count > 0 {
            find.current = (find.current + if forward { 1 } else { count - 1 }) % count;
            self.show_match(cx);
        }
    }

    fn show_match(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &self.find else { return };
        if let Some((position, _)) = find.matches.get(find.current) {
            let position = position.clone();
            self.selected = Some(position.path().clone());
            self.reveal_row();
            self.diff.update(cx, |diff, cx| diff.scroll_to_line(position, cx));
        }
        cx.notify();
    }

    // ---- Commentaires et relecture

    fn start_note(&mut self, range: &DiffLineRange, window: &mut Window, cx: &mut Context<Self>) {
        let position = DiffLinePosition::new(range.path().clone(), range.end_side(), range.end());
        let quote = self
            .diff
            .read(cx)
            .files()
            .iter()
            .filter(|file| file.path() == range.path())
            .flat_map(|file| file.source_lines())
            .find(|(other, _)| *other == position)
            .map(|(_, text)| text.clone())
            .unwrap_or_default();
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder(strings::add_comment()));
        input.update(cx, |input, cx| input.focus(window, cx));
        self.draft = Some((position, quote, input));
        cx.notify();
    }

    fn keep_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((position, quote, input)) = self.draft.take() else { return };
        let text: SharedString = input.read(cx).value().trim().to_owned().into();
        if !text.is_empty() {
            self.next_note += 1;
            let scope = self.store.read(cx).scope.clone();
            self.notes.entry(scope).or_default().push(Note { id: self.next_note, position, quote, text });
        }
        self.focus(window, cx);
        cx.notify();
    }

    fn drop_note(&mut self, id: usize, cx: &mut Context<Self>) {
        for notes in self.notes.values_mut() {
            notes.retain(|note| note.id != id);
        }
        cx.notify();
    }

    fn current_notes(&self, cx: &App) -> &[Note] {
        self.notes.get(&self.store.read(cx).scope).map_or(&[], Vec::as_slice)
    }

    /// Les commentaires, sous une forme qu'un agent sait suivre.
    fn notes_text(&self, cx: &App) -> String {
        self.current_notes(cx)
            .iter()
            .map(|note| {
                format!("{}:{}\n> {}\n{}\n", note.position.path(), note.position.line(), note.quote.trim(), note.text)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn show_findings(&mut self, scope: Scope, findings: Vec<Finding>, cx: &mut Context<Self>) {
        self.findings = Some((scope, findings));
        cx.notify();
    }

    pub fn show_line(&mut self, path: &str, line: usize, cx: &mut Context<Self>) {
        self.show_file(path, cx);
        let position = DiffLinePosition::new(path.to_owned(), DiffSide::Modified, line);
        self.diff.update(cx, |diff, cx| diff.scroll_to_line(position, cx));
    }

    // ---- Commit

    fn chosen_paths(&self) -> Option<Vec<String>> {
        if self.excluded.is_empty() {
            return None;
        }
        Some(
            self.files
                .iter()
                .filter(|file| !self.excluded.contains(&file.path))
                // Un renommage, ce sont deux chemins : l'ancien part, le nouveau arrive.
                .flat_map(|file| std::iter::once(&file.path).chain(&file.old))
                .map(|path| path.to_string())
                .collect(),
        )
    }

    fn commit(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let message = self.message.read(cx).value().to_string();
        if message.trim().is_empty() {
            window.push_notification(Notification::warning(strings::empty_message()), cx);
            return;
        }
        let paths = self.chosen_paths();
        let input = self.message.clone();
        let window = window.window_handle();
        self.store.update(cx, |store, cx| {
            store.run(
                if push { strings::commit_and_push() } else { strings::commit() },
                move |repo| {
                    ops::commit(repo, &message, paths.as_deref())?;
                    if push { ops::push(repo).map(|_| strings::pushed().into()) } else { Ok(strings::committed().into()) }
                },
                move |store, ok, cx| {
                    // Un push refusé laisse quand même le commit : le message a servi.
                    let done = ok || (push && store.repo.line(&["status", "--porcelain"]).is_none());
                    if done {
                        cx.defer(move |cx| {
                            let _ = window.update(cx, |_, window, cx| {
                                input.update(cx, |input, cx| input.set_value("", window, cx));
                            });
                        });
                    }
                },
                cx,
            );
        });
    }

    fn write_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        self.writing = true;
        cx.notify();
        let repo = self.store.read(cx).repo.clone();
        let model = Config::settings(cx).message_model.clone();
        let task = cx.background_spawn(async move { claude::commit_message(&repo, &model) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.writing = false;
                match result {
                    Ok(message) => this.message.update(cx, |input, cx| input.set_value(message, window, cx)),
                    Err(error) => {
                        window.push_notification(Notification::error(error).title(strings::generate_message()), cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ---- Dessin

    fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows.clone();
        let count = rows.len();
        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .child(
                ui::header(cx).child(
                    Input::new(&self.filter)
                        .small()
                        .appearance(false)
                        .cleanable(true)
                        .prefix(ui::icon("list-filter").small().text_color(cx.theme().muted_foreground)),
                ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .py_1()
                    .child(
                        uniform_list(
                            "changed-files",
                            count,
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                range.map(|ix| this.render_row(rows[ix], cx)).collect::<Vec<_>>()
                            }),
                        )
                        .size_full()
                        .track_scroll(&self.scroll),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            )
            .when(self.store.read(cx).scope == Scope::Worktree && !self.files.is_empty(), |this| {
                this.child(self.render_commit_box(cx))
            })
    }

    fn render_row(&self, row: Row, cx: &mut Context<Self>) -> AnyElement {
        match row {
            Row::Group { kind, count } => {
                let label = match kind {
                    Kind::Code => strings::group_code(),
                    Kind::Tests => strings::group_tests(),
                    Kind::Docs => strings::group_docs(),
                    Kind::Generated => strings::group_generated(),
                };
                let folded = self.folded.contains(&kind);
                ListItem::new(label)
                    .h(px(28.))
                    .w_full()
                    .px_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        h_flex()
                            .gap_1()
                            .child(ui::icon(if folded { "chevron-right" } else { "chevron-down" }).xsmall())
                            .child(label)
                            .child(format!("{count}")),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.folded.remove(&kind) {
                            this.folded.insert(kind);
                        }
                        this.rebuild_rows(cx);
                    }))
                    .into_any_element()
            }
            Row::File(ix) => {
                let file = &self.files[ix];
                let path = file.path.clone();
                let viewed = self.viewed.contains(&file.mark);
                let (letter, color) = ui::status(file.status, cx);
                let worktree = self.store.read(cx).scope == Scope::Worktree;
                let included = !self.excluded.contains(&path);
                ListItem::new(path.clone())
                    .h(px(28.))
                    .w_full()
                    .px_2()
                    .text_sm()
                    .selected(self.selected.as_ref() == Some(&path))
                    .accessibility_label(path.clone())
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap_2()
                            .when(worktree, |this| {
                                let path = path.clone();
                                this.child(
                                    Checkbox::new(SharedString::from(format!("include-{path}")))
                                        .small()
                                        .checked(included)
                                        .accessibility_label(strings::include_file())
                                        .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                            if *checked {
                                                this.excluded.remove(&path);
                                            } else {
                                                this.excluded.insert(path.clone());
                                            }
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(div().w(px(12.)).flex_none().text_xs().text_color(color).child(letter))
                            .child(ui::file_name(&path, cx).when(viewed, |this| this.opacity(0.5)))
                            .when(viewed, |this| {
                                this.child(ui::icon("check").xsmall().text_color(cx.theme().muted_foreground))
                            })
                            .child(ui::counts(file.added, file.deleted, cx)),
                    )
                    .on_click(cx.listener({
                        let path = path.clone();
                        move |this, _, window, cx| {
                            this.show_file(&path, cx);
                            this.focus(window, cx);
                        }
                    }))
                    .context_menu({
                        let view = cx.entity();
                        move |menu, _, _| {
                            let item = |label: &'static str, run: fn(&mut Self, &SharedString, &mut Window, &mut Context<Self>)| {
                                let (view, path) = (view.clone(), path.clone());
                                PopupMenuItem::new(label)
                                    .on_click(move |_, window, cx| view.update(cx, |this, cx| run(this, &path, window, cx)))
                            };
                            menu.item(item(strings::open_file(), |this, path, _, cx| this.open_file(path, cx)))
                                .item(item(strings::viewed(), |this, path, _, cx| this.toggle_viewed(path, cx)).checked(viewed))
                                .separator()
                                .item(item(strings::copy_path(), |_, path, window, cx| ui::copy(path.to_string(), window, cx)))
                                .item(item(strings::reveal(), |this, path, _, cx| {
                                    let full = this.store.read(cx).repo.root().join(path.as_str());
                                    cx.reveal_path(&full);
                                }))
                        }
                    })
                    .into_any_element()
            }
        }
    }

    fn open_file(&mut self, path: &SharedString, cx: &mut Context<Self>) {
        let diff = self.diff.read(cx);
        let line = diff
            .top_visible_line(DiffSide::Modified)
            .filter(|top| top.path() == path)
            .map_or(1, |top| top.line());
        let path = path.clone();
        self.store.update(cx, |store, cx| store.go(Destination::File { path, line }, cx));
    }

    fn render_commit_box(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.store.read(cx).busy.is_some();
        let total = self.files.len();
        let chosen = total - self.excluded.len();
        v_flex()
            .flex_none()
            .gap_2()
            .p_2()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        Checkbox::new("include-all")
                            .small()
                            .checked(chosen == total)
                            .indeterminate(chosen > 0 && chosen < total)
                            .accessibility_label(strings::include_all())
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.excluded.clear();
                                if !*checked {
                                    this.excluded.extend(this.files.iter().map(|file| file.path.clone()));
                                }
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1().child(strings::commit_files(chosen, total)))
                    .child(
                        ui::tool("write-message", "sparkles", strings::generate_message())
                            .xsmall()
                            .loading(self.writing)
                            .on_click(cx.listener(|this, _, window, cx| this.write_message(window, cx))),
                    ),
            )
            .child(Textarea::new(&self.message).h(px(76.)).aria_label(strings::commit_message()))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("commit")
                            .primary()
                            .small()
                            .flex_1()
                            .label(strings::commit())
                            .disabled(busy || chosen == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.commit(false, window, cx))),
                    )
                    .child(
                        Button::new("commit-push")
                            .outline()
                            .small()
                            .icon(ui::icon("arrow-up"))
                            .tooltip(strings::commit_and_push())
                            .accessibility_label(strings::commit_and_push())
                            .disabled(busy || chosen == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.commit(true, window, cx))),
                    ),
            )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let (added, deleted) = totals(&store.patch);
        let settings = Config::settings(cx).clone();
        let notes = self.current_notes(cx).len();
        let view = cx.entity();
        let expanded = self.expanded;
        ui::header(cx)
            .pl_3()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .text_sm()
                    .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(store.scope_title()))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(strings::file_count(self.files.len())),
                    )
                    .child(ui::counts(added, deleted, cx)),
            )
            .when(notes > 0, |this| {
                let view = view.clone();
                this.child(
                    Button::new("comments")
                        .ghost()
                        .small()
                        .icon(ui::icon("message-square"))
                        .label(format!("{notes}"))
                        .tooltip(strings::comments())
                        .accessibility_label(strings::comments())
                        .dropdown_menu(move |menu, _, _| {
                            let (send, copy, clear) = (view.clone(), view.clone(), view.clone());
                            menu.item(PopupMenuItem::new(strings::send_comments()).icon(ui::icon("sparkles")).on_click(
                                move |_, _, cx| {
                                    send.update(cx, |this, cx| {
                                        let text = this.notes_text(cx);
                                        this.store.update(cx, |store, cx| store.go(Destination::Claude(text), cx));
                                    })
                                },
                            ))
                            .item(PopupMenuItem::new(strings::copy_comments()).icon(ui::icon("copy")).on_click(
                                move |_, window, cx| {
                                    let text = copy.read(cx).notes_text(cx);
                                    ui::copy(text, window, cx);
                                },
                            ))
                            .separator()
                            .item(PopupMenuItem::new(strings::clear_comments()).icon(ui::icon("trash")).on_click(
                                move |_, _, cx| {
                                    clear.update(cx, |this, cx| {
                                        let scope = this.store.read(cx).scope.clone();
                                        this.notes.remove(&scope);
                                        cx.notify();
                                    })
                                },
                            ))
                        }),
                )
            })
            .child(
                ui::tool("find", "search", strings::find_in_diff())
                    .selected(self.find.is_some())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if !this.close_find(window, cx) {
                            this.open_find(window, cx);
                        }
                    })),
            )
            .child(
                ui::tool("previous-change", "chevron-up", strings::previous_change())
                    .on_click(cx.listener(|this, _, _, cx| this.step_change(false, cx))),
            )
            .child(
                ui::tool("next-change", "chevron-down", strings::next_change())
                    .on_click(cx.listener(|this, _, _, cx| this.step_change(true, cx))),
            )
            .child(
                ui::tool(
                    "layout",
                    if settings.split { "columns-2" } else { "rows-3" },
                    if settings.split { strings::side_by_side() } else { strings::unified() },
                )
                .on_click(|_, _, cx| Config::edit(cx, |config| config.settings.split ^= true)),
            )
            .child(
                ui::tool("display", "sliders-horizontal", strings::display_options()).dropdown_menu(move |menu, _, _| {
                    let (expand, reload) = (view.clone(), view.clone());
                    menu.item(PopupMenuItem::new(strings::wrap_lines()).checked(settings.wrap).on_click(|_, _, cx| {
                        Config::edit(cx, |config| config.settings.wrap ^= true)
                    }))
                    .item(PopupMenuItem::new(strings::ignore_whitespace()).checked(settings.ignore_whitespace).on_click(
                        move |_, _, cx| {
                            Config::edit(cx, |config| config.settings.ignore_whitespace ^= true);
                            reload.update(cx, |this, cx| this.store.update(cx, |store, cx| store.reload_patch(cx)));
                        },
                    ))
                    .item(
                        PopupMenuItem::new(if expanded {
                            strings::collapse_context()
                        } else {
                            strings::expand_context()
                        })
                        .on_click(move |_, _, cx| expand.update(cx, |this, cx| this.toggle_expanded(cx))),
                    )
                }),
            )
    }

    fn render_find(&self, find: &Find, cx: &mut Context<Self>) -> impl IntoElement {
        let count = find.matches.len();
        h_flex()
            .flex_none()
            .h(px(36.))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(Input::new(&find.input).small().flex_1().prefix(ui::icon("search").small()))
            .child(
                div().px_2().text_xs().text_color(cx.theme().muted_foreground).child(if count == 0 {
                    strings::no_match().to_owned()
                } else {
                    strings::matches(find.current + 1, count)
                }),
            )
            .child(
                ui::tool("find-previous", "chevron-up", strings::find_previous())
                    .on_click(cx.listener(|this, _, _, cx| this.step_match(false, cx))),
            )
            .child(
                ui::tool("find-next", "chevron-down", strings::find_next())
                    .on_click(cx.listener(|this, _, _, cx| this.step_match(true, cx))),
            )
            .child(ui::tool("find-close", "x", strings::close()).on_click(cx.listener(|this, _, window, cx| {
                this.close_find(window, cx);
            })))
    }

    fn render_diff(&self, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        if store.loading_patch {
            return ui::loading(cx).into_any_element();
        }
        if let Some(error) = &store.patch_error {
            return ui::empty(strings::could_not_read(), error.clone(), cx).into_any_element();
        }
        if self.files.is_empty() {
            return if store.scope == Scope::Worktree {
                ui::empty(strings::nothing_uncommitted(), strings::clean_hint(), cx)
            } else {
                ui::empty(strings::no_changes(), strings::no_changes_hint(), cx)
            }
            .into_any_element();
        }
        let truncated = store.patch.truncated;
        let settings = Config::settings(cx).clone();
        let mut cards: HashMap<ElementId, Card> = HashMap::new();
        let mut annotations = Vec::new();
        let state = self.diff.read(cx);
        let mut add = |id: SharedString, position: &DiffLinePosition, card: Card| {
            // Une ligne disparue du diff : la remarque reste, en tête du fichier.
            let annotation = if state.has_line(position) {
                DiffAnnotation::line(id.clone(), position.clone())
            } else {
                DiffAnnotation::file(id.clone(), position.path().clone())
            };
            annotations.push(annotation);
            cards.insert(id.into(), card);
        };
        for note in self.current_notes(cx) {
            add(format!("note-{}", note.id).into(), &note.position, Card::Note { id: note.id, text: note.text.clone() });
        }
        if let Some((position, _, input)) = &self.draft {
            add("draft".into(), position, Card::Draft(input.clone()));
        }
        if let Some((scope, findings)) = &self.findings
            && *scope == store.scope
        {
            for (ix, finding) in findings.iter().enumerate() {
                let position = DiffLinePosition::new(finding.path.clone(), DiffSide::Modified, finding.line);
                add(format!("finding-{ix}").into(), &position, Card::Finding(finding.clone()));
            }
        }
        let highlights = self.find.iter().flat_map(|find| {
            find.matches.iter().enumerate().map(|(ix, (position, span))| {
                let strength = if ix == find.current { 0.75 } else { 0.3 };
                DiffSpanHighlight::new(position.clone(), span.clone()).with_background(cx.theme().yellow.opacity(strength))
            })
        });
        let viewed: Rc<HashSet<SharedString>> = Rc::new(
            self.files.iter().filter(|file| self.viewed.contains(&file.mark)).map(|file| file.path.clone()).collect(),
        );
        let view = cx.entity();
        let (add_view, card_view) = (view.clone(), view.clone());
        v_flex()
            .size_full()
            .when(truncated, |this| {
                this.child(
                    div().px_3().py_1().text_xs().bg(cx.theme().warning.opacity(0.15)).child(strings::truncated()),
                )
            })
            .child(
                div().flex_1().min_h_0().child(
                    Diff::new(&self.diff)
                        .size_full()
                        .text_size(px(settings.code_size))
                        .soft_wrap(settings.wrap)
                        .annotations(annotations)
                        .render_annotation(move |annotation, _, cx| {
                            div().children(
                                cards.get(annotation.id()).map(|card| render_card(card, annotation.id(), &card_view, cx)),
                            )
                        })
                        .span_highlights(highlights.collect::<Vec<_>>())
                        .render_header_suffix(move |file, _, cx| {
                            let path = file.path().clone();
                            let is_viewed = viewed.contains(&path);
                            let (open, mark) = (view.clone(), view.clone());
                            let open_path = path.clone();
                            h_flex()
                                .gap_1()
                                .child(
                                    ui::tool(SharedString::from(format!("open-{path}")), "file-code", strings::open_file())
                                        .xsmall()
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            open.update(cx, |this, cx| this.open_file(&open_path, cx));
                                        }),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("viewed-{path}")))
                                        .ghost()
                                        .xsmall()
                                        .icon(ui::icon(if is_viewed { "square-check" } else { "square" }))
                                        .label(strings::viewed())
                                        .text_color(cx.theme().muted_foreground)
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            mark.update(cx, |this, cx| this.toggle_viewed(&path, cx));
                                        }),
                                )
                        })
                        .on_text_click({
                            let store = self.store.clone();
                            move |at, event, _, cx| {
                                let position = at.position();
                                if !event.modifiers().platform || position.side() != DiffSide::Modified {
                                    return false;
                                }
                                let column = lsp::utf16_column(at.text(), at.offset());
                                let (path, line) = (position.path().clone(), position.line() as u32 - 1);
                                let text = at.text().clone();
                                store.update(cx, |store, cx| store.definition_from_diff(path, line, column, text, cx));
                                true
                            }
                        })
                        .on_add_annotation(move |range, window, cx| {
                            add_view.update(cx, |this, cx| this.start_note(range, window, cx));
                        }),
                ),
            )
            .into_any_element()
    }
}

fn render_card(card: &Card, id: &ElementId, view: &Entity<ChangesView>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let frame = v_flex()
        .my_1()
        .mx_2()
        .p_2()
        .gap_1p5()
        .max_w(px(680.))
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.popover)
        .text_sm()
        .font_family(theme.font_family.clone());
    match card {
        Card::Note { id, text } => {
            let (view, id) = (view.clone(), *id);
            frame
                .child(
                    h_flex()
                        .gap_2()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(ui::icon("message-square").xsmall())
                        .child(div().flex_1().child(strings::comment()))
                        .child(
                            ui::tool(("remove-note", id), "x", strings::remove())
                                .xsmall()
                                .on_click(move |_, _, cx| view.update(cx, |this, cx| this.drop_note(id, cx))),
                        ),
                )
                .child(div().child(text.clone()))
                .into_any_element()
        }
        Card::Draft(input) => {
            let (keep, cancel) = (view.clone(), view.clone());
            frame
                .child(Textarea::new(input).h(px(64.)))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(Button::new("cancel-note").ghost().small().label(strings::cancel()).on_click(
                            move |_, _, cx| {
                                cancel.update(cx, |this, cx| {
                                    this.draft = None;
                                    cx.notify();
                                })
                            },
                        ))
                        .child(
                            Button::new("keep-note")
                                .primary()
                                .small()
                                .label(strings::add())
                                .on_click(move |_, window, cx| keep.update(cx, |this, cx| this.keep_note(window, cx))),
                        ),
                )
                .into_any_element()
        }
        Card::Finding(finding) => {
            frame
                .child(
                    h_flex()
                        .gap_2()
                        .items_start()
                        .child(ui::priority(finding.priority, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_weight(FontWeight::MEDIUM)
                                .child(ui::plain(&finding.title)),
                        ),
                )
                .child(TextView::markdown(id.clone(), finding.body.clone()).selectable(true))
                .into_any_element()
        }
    }
}

fn mode(cx: &App) -> DiffMode {
    if Config::settings(cx).split { DiffMode::Split } else { DiffMode::Unified }
}

/// Les occurrences de `query`, déjà en minuscules, dans `text`.
fn occurrences(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    let lower = text.to_lowercase();
    if lower.len() != text.len() {
        // Une minuscule de longueur différente décalerait les positions.
        return text.match_indices(query).map(|(at, found)| at..at + found.len()).collect();
    }
    lower
        .match_indices(query)
        .map(|(at, found)| at..at + found.len())
        .filter(|span| text.is_char_boundary(span.start) && text.is_char_boundary(span.end))
        .collect()
}

impl Render for ChangesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_resizable("changes")
            .child(resizable_panel().size(px(290.)).size_range(px(190.)..px(560.)).child(self.render_list(cx)))
            .child(
                resizable_panel().child(
                    v_flex()
                        .size_full()
                        .min_w_0()
                        .child(self.render_toolbar(cx))
                        .when_some(self.find.as_ref(), |this, find| this.child(self.render_find(find, cx)))
                        .child(div().flex_1().min_h_0().child(self.render_diff(cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::occurrences;

    #[test]
    fn matches_ignore_case_and_stay_on_characters() {
        assert_eq!(occurrences("Let let LET", "let"), [0..3, 4..7, 8..11]);
        assert_eq!(occurrences("Été été", "été"), [0..5, 6..11]);
        assert!(occurrences("abc", "x").is_empty());
        // « İ » change de longueur en minuscules.
        assert_eq!(occurrences("İ let", "let"), [3..6]);
    }
}
