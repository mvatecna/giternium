//! Le mode Graphe : toutes les branches en couleurs, le détail d'un commit
//! dessous, et les actions qui ne détruisent rien.

use std::{collections::HashSet, ops::Range, rc::Rc, sync::Arc};

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        diff::DiffFileStatus,
        h_flex,
        input::{Input, InputEvent, InputState},
        list::ListItem,
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        resizable::{resizable_panel, v_resizable},
        scroll::{ScrollableElement as _, Scrollbar},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    config::Config,
    dialogs,
    git::{
        diff::{self, Scope},
        graph::Graph,
        log::{self, Commit, Details, RefKind},
        ops,
    },
    store::{Destination, Store, StoreEvent},
    strings, ui,
    workspace::Fetch,
};

const ROW: f32 = 26.;
const LANE: f32 = 14.;
const MARGIN: f32 = 14.;
/// Au-delà, les voies sortent du cadre plutôt que d'écraser les titres.
const MAX_LANES: usize = 22;
const DOT: f32 = 4.5;

struct ChangedFile {
    path: SharedString,
    status: DiffFileStatus,
    added: usize,
    deleted: usize,
}

struct Detail {
    scope: Scope,
    details: Details,
    files: Rc<Vec<ChangedFile>>,
    loading: bool,
    error: Option<SharedString>,
}

pub struct GraphView {
    store: Entity<Store>,
    search: Entity<InputState>,
    /// Les lignes trouvées ; `None` sans recherche.
    matches: Option<Vec<usize>>,
    current: usize,
    selected: Option<String>,
    /// Le second commit d'une comparaison.
    compared: Option<String>,
    detail: Option<Detail>,
    loading: Task<()>,
    scroll: UniformListScrollHandle,
    file_scroll: UniformListScrollHandle,
    detail_scroll: ScrollHandle,
    focus: FocusHandle,
    /// Un commit à montrer dès que l'historique le contiendra.
    wanted: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl GraphView {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(strings::search_commits()).clean_on_escape());
        let subscriptions = vec![
            cx.subscribe(&store, |this, _, event, cx| {
                if matches!(event, StoreEvent::History) {
                    this.history_changed(cx);
                }
            }),
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| match event {
                InputEvent::Change => this.find(true, cx),
                InputEvent::PressEnter { shift, .. } => this.step_match(!shift, cx),
                _ => {}
            }),
        ];
        Self {
            store,
            search,
            matches: None,
            current: 0,
            selected: None,
            compared: None,
            detail: None,
            loading: Task::ready(()),
            scroll: UniformListScrollHandle::new(),
            file_scroll: UniformListScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            wanted: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    fn history_changed(&mut self, cx: &mut Context<Self>) {
        let history = self.store.read(cx).history.clone();
        let known = |hash: &Option<String>| hash.as_ref().is_none_or(|hash| history.commits.iter().any(|commit| commit.hash == *hash));
        if !known(&self.selected) || !known(&self.compared) {
            self.selected = None;
            self.compared = None;
            self.detail = None;
        } else if self.selected.as_deref() == Some(log::WORKTREE) {
            self.load_detail(cx);
        }
        self.find(false, cx);
        if let Some(hash) = self.wanted.take() {
            self.reveal(&hash, cx);
        }
        cx.notify();
    }

    // ---- Recherche

    fn find(&mut self, jump: bool, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        self.matches = (!query.is_empty()).then(|| {
            let commits = &self.store.read(cx).history.commits;
            commits.iter().enumerate().filter(|(_, commit)| commit.matches(&query)).map(|(ix, _)| ix).collect()
        });
        if jump {
            self.current = 0;
            self.show_match(cx);
        }
        cx.notify();
    }

    fn step_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.matches.as_ref().map_or(0, Vec::len);
        if count > 0 {
            self.current = (self.current + if forward { 1 } else { count - 1 }) % count;
            self.show_match(cx);
        }
    }

    fn show_match(&mut self, cx: &mut Context<Self>) {
        if let Some(ix) = self.matches.as_ref().and_then(|matches| matches.get(self.current)).copied() {
            self.select_row(ix, cx);
        }
    }

    // ---- Sélection

    fn select_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(hash) = self.store.read(cx).history.commits.get(ix).map(|commit| commit.hash.clone()) else { return };
        self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        self.select(hash, false, cx);
    }

    fn select(&mut self, hash: String, compare: bool, cx: &mut Context<Self>) {
        if compare && self.selected.as_ref().is_some_and(|selected| *selected != hash) {
            self.compared = Some(hash);
        } else {
            self.selected = Some(hash);
            self.compared = None;
        }
        self.load_detail(cx);
        cx.notify();
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let commits = &self.store.read(cx).history.commits;
        let current = self.selected.as_ref().and_then(|hash| commits.iter().position(|commit| commit.hash == *hash));
        let next = match current {
            None => Some(0),
            Some(ix) if forward => Some(ix + 1),
            Some(ix) => ix.checked_sub(1),
        };
        if let Some(next) = next {
            self.select_row(next, cx);
        }
    }

    /// Va à un commit, même s'il n'est pas encore chargé.
    pub fn reveal(&mut self, hash: &str, cx: &mut Context<Self>) {
        let position = self.store.read(cx).history.commits.iter().position(|commit| commit.hash == hash);
        if let Some(ix) = position {
            self.scroll.scroll_to_item(ix, ScrollStrategy::Center);
            self.select(hash.to_owned(), false, cx);
            return;
        }
        self.wanted = Some(hash.to_owned());
        self.store.update(cx, |store, cx| {
            if store.query.refs.is_empty() {
                store.load_more(cx);
            } else {
                store.set_query(|query| query.refs.clear(), cx);
            }
        });
    }

    pub fn go_to_head(&mut self, cx: &mut Context<Self>) {
        if let Some(hash) = self.store.read(cx).history.head.hash.clone() {
            self.reveal(&hash, cx);
        }
    }

    /// Ce que montrent les deux lignes choisies, de la plus ancienne à la plus récente.
    fn scope(&self, cx: &App) -> Option<Scope> {
        let selected = self.selected.clone()?;
        let Some(compared) = self.compared.clone() else {
            return Some(if selected == log::WORKTREE { Scope::Worktree } else { Scope::Commit(selected) });
        };
        let commits = &self.store.read(cx).history.commits;
        let at = |hash: &str| commits.iter().position(|commit| commit.hash == hash);
        let (from, to) = if at(&selected) > at(&compared) { (selected, compared) } else { (compared, selected) };
        Some(Scope::Range { from, to: (to != log::WORKTREE).then_some(to) })
    }

    fn load_detail(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.scope(cx) else { return };
        let repo = self.store.read(cx).repo.clone();
        let old = self.detail.take().filter(|detail| detail.scope == scope);
        let is_new = old.is_none();
        self.detail = Some(old.unwrap_or_else(|| Detail {
            scope: scope.clone(),
            details: Details::default(),
            files: Rc::default(),
            loading: true,
            error: None,
        }));
        if is_new {
            self.detail_scroll.set_offset(point(px(0.), px(0.)));
            self.file_scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        let task = cx.background_spawn(async move {
            let details = match &scope {
                Scope::Commit(hash) => log::details(&repo, hash)?,
                _ => Details::default(),
            };
            let patch = diff::load(&repo, &scope, false)?;
            let files: Vec<ChangedFile> = patch
                .files
                .iter()
                .map(|file| ChangedFile {
                    path: file.path().clone(),
                    status: file.status(),
                    added: file.additions(),
                    deleted: file.deletions(),
                })
                .collect();
            Ok::<_, String>((scope, details, files))
        });
        self.loading = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(detail) = &mut this.detail else { return };
                detail.loading = false;
                match result {
                    Ok((scope, details, files)) if scope == detail.scope => {
                        detail.details = details;
                        detail.files = Rc::new(files);
                    }
                    Ok(_) => {}
                    Err(error) => detail.error = Some(error.into()),
                }
                cx.notify();
            });
        });
    }

    /// Montre dans le mode Changes ce qui est sélectionné ici.
    fn open_changes(&mut self, file: Option<SharedString>, cx: &mut Context<Self>) {
        let Some(scope) = self.scope(cx) else { return };
        self.store.update(cx, |store, cx| {
            store.select(scope, file, cx);
            store.go(Destination::Changes, cx);
        });
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self.scope(cx) else { return };
        self.store.update(cx, |store, cx| {
            store.select(scope, None, cx);
            store.go(Destination::File { path: "".into(), line: 0 }, cx);
        });
    }

    // ---- Dessin

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let refs = store.query.refs.clone();
        let branches = store.history.branches.clone();
        let remotes = store.query.remotes;
        let label: SharedString = match refs.as_slice() {
            [] => strings::all_branches().into(),
            [one] => branches.iter().find(|branch| branch.full == *one).map_or(one.clone(), |branch| branch.name.clone()).into(),
            many => strings::branch_count(many.len()).into(),
        };
        let handle = self.store.clone();
        ui::header(cx)
            .px_3()
            .gap_2()
            .child(
                Button::new("filter-branches")
                    .outline()
                    .small()
                    .icon(ui::icon("git-branch"))
                    .label(label)
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        let all = handle.clone();
                        let mut menu = menu.scrollable(true).max_h(px(460.)).item(
                            PopupMenuItem::new(strings::all_branches()).checked(refs.is_empty()).on_click(move |_, _, cx| {
                                all.update(cx, |store, cx| store.set_query(|query| query.refs.clear(), cx))
                            }),
                        );
                        for remote in [false, true] {
                            if remote && !remotes {
                                break;
                            }
                            let title = if remote { strings::remote_branches() } else { strings::local_branches() };
                            menu = menu.separator().label(title);
                            for branch in branches.iter().filter(|branch| branch.remote == remote) {
                                let (store, full) = (handle.clone(), branch.full.clone());
                                menu = menu.item(
                                    PopupMenuItem::new(branch.name.clone()).checked(refs.contains(&full)).on_click(
                                        move |_, _, cx| {
                                            let full = full.clone();
                                            store.update(cx, |store, cx| {
                                                store.set_query(
                                                    |query| match query.refs.iter().position(|name| *name == full) {
                                                        Some(ix) => drop(query.refs.remove(ix)),
                                                        None => query.refs.push(full),
                                                    },
                                                    cx,
                                                )
                                            })
                                        },
                                    ),
                                );
                            }
                        }
                        menu
                    }),
            )
            .child(
                Button::new("remotes")
                    .ghost()
                    .small()
                    .icon(ui::icon("cloud"))
                    .label(strings::show_remotes())
                    .selected(remotes)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let show = !this.store.read(cx).query.remotes;
                        Config::edit(cx, |config| config.settings.show_remotes = show);
                        this.store.update(cx, |store, cx| {
                            store.set_query(
                                |query| {
                                    query.remotes = show;
                                    query.refs.retain(|name| show || !name.starts_with("refs/remotes/"));
                                },
                                cx,
                            )
                        });
                    })),
            )
            .child(div().flex_1())
            .child(
                div().w(px(280.)).child(
                    Input::new(&self.search)
                        .small()
                        .cleanable(true)
                        .prefix(ui::icon("search").small().text_color(cx.theme().muted_foreground)),
                ),
            )
            .when_some(self.matches.as_ref(), |this, matches| {
                let text = if matches.is_empty() {
                    strings::no_match().to_owned()
                } else {
                    strings::matches(self.current.min(matches.len() - 1) + 1, matches.len())
                };
                this.child(div().text_xs().text_color(cx.theme().muted_foreground).child(text))
                    .child(
                        ui::tool("previous-match", "chevron-up", strings::find_previous())
                            .on_click(cx.listener(|this, _, _, cx| this.step_match(false, cx))),
                    )
                    .child(
                        ui::tool("next-match", "chevron-down", strings::find_next())
                            .on_click(cx.listener(|this, _, _, cx| this.step_match(true, cx))),
                    )
            })
            .child(
                ui::tool("go-to-head", "locate", strings::go_to_head())
                    .on_click(cx.listener(|this, _, _, cx| this.go_to_head(cx))),
            )
            .child(
                ui::tool("graph-fetch", "refresh-cw", strings::fetch())
                    .disabled(self.store.read(cx).busy.is_some())
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(Fetch), cx)),
            )
    }

    fn render_columns(&self, graph_width: Pixels, cx: &App) -> impl IntoElement {
        h_flex()
            .h(px(26.))
            .flex_none()
            .pr_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(div().w(graph_width).pl_3().flex_none().overflow_hidden().child(strings::column_graph()))
            .child(div().flex_1().min_w_0().child(strings::column_description()))
            .child(div().w(px(140.)).flex_none().child(strings::column_date()))
            .child(div().w(px(150.)).flex_none().child(strings::column_author()))
            .child(div().w(px(76.)).flex_none().child(strings::column_commit()))
    }

    fn render_row(&self, ix: usize, graph_width: Pixels, found: Option<&HashSet<usize>>, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let Some(commit) = store.history.commits.get(ix) else { return div().into_any_element() };
        let theme = cx.theme();
        let row = &store.graph.rows[ix];
        let color = ui::lane_color(row.color, cx);
        let is_head = !commit.is_worktree() && store.history.head.hash.as_ref() == Some(&commit.hash);
        let selected = self.selected.as_ref() == Some(&commit.hash) || self.compared.as_ref() == Some(&commit.hash);
        let dimmed = found.is_some_and(|found| !found.contains(&ix));
        let subject: SharedString = if commit.is_worktree() {
            strings::uncommitted_count(store.history.head.changed).into()
        } else {
            commit.subject.clone().into()
        };
        let hash = commit.hash.clone();
        let muted = theme.muted_foreground;
        let menu_commit = commit.clone();
        let view = cx.entity();
        h_flex()
            .id(("commit", ix))
            .h(px(ROW))
            .w_full()
            .pr_3()
            .text_sm()
            .cursor_default()
            .role(Role::ListItem)
            .aria_label(subject.clone())
            .map(|this| if selected { this.bg(theme.list_active) } else { this.hover(|this| this.bg(theme.list_hover)) })
            .child(
                paint_graph(store.graph.clone(), ix, commit.is_worktree(), is_head, cx).w(graph_width).h_full().flex_none(),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .pr_3()
                    .when(dimmed, |this| this.opacity(0.4))
                    .children(commit.refs.iter().take(6).map(|name| ui::ref_label(name, color, cx)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .when(is_head, |this| this.font_weight(FontWeight::SEMIBOLD))
                            .when(commit.is_worktree(), |this| this.text_color(muted))
                            .child(subject),
                    ),
            )
            .when(!commit.is_worktree(), |this| {
                this.child(
                    h_flex()
                        .flex_none()
                        .text_xs()
                        .text_color(muted)
                        .when(dimmed, |this| this.opacity(0.4))
                        .child(div().w(px(140.)).child(strings::date(commit.time)))
                        .child(div().w(px(150.)).pr_3().truncate().child(SharedString::from(commit.author.clone())))
                        .child(
                            div()
                                .w(px(76.))
                                .font_family(theme.mono_font_family.clone())
                                .child(SharedString::from(commit.short().to_owned())),
                        ),
                )
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                if event.click_count() > 1 {
                    this.select(hash.clone(), false, cx);
                    this.open_changes(None, cx);
                } else {
                    this.select(hash.clone(), event.modifiers().platform || event.modifiers().shift, cx);
                }
            }))
            .context_menu(move |menu, _, cx| commit_menu(menu, &menu_commit, &view, cx))
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        if !store.ready {
            return ui::loading(cx).into_any_element();
        }
        let count = store.history.commits.len();
        if count == 0 {
            return ui::empty(strings::no_commits(), "", cx).into_any_element();
        }
        let width = px(MARGIN * 2. + LANE * (store.graph.width.clamp(3, MAX_LANES) - 1) as f32 + 6.);
        let found: Option<HashSet<usize>> = self.matches.as_ref().map(|matches| matches.iter().copied().collect());
        let more = store.history.more;
        v_flex()
            .size_full()
            .child(self.render_columns(width, cx))
            .child(
                div()
                    .id("graph-rows")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .role(Role::List)
                    .aria_label(strings::graph())
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        match event.keystroke.key.as_str() {
                            "down" | "j" => this.step(true, cx),
                            "up" | "k" => this.step(false, cx),
                            "enter" => this.open_changes(None, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .child(
                        uniform_list(
                            "graph",
                            count,
                            cx.processor(move |this, range: Range<usize>, _, cx| {
                                if more && range.end + 200 >= count {
                                    // Après ce rendu : une vue ne se modifie pas pendant qu'elle se dessine.
                                    let store = this.store.clone();
                                    cx.defer(move |cx| store.update(cx, |store, cx| store.load_more(cx)));
                                }
                                range.map(|ix| this.render_row(ix, width, found.as_ref(), cx)).collect::<Vec<_>>()
                            }),
                        )
                        .size_full()
                        .track_scroll(&self.scroll),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            )
            .into_any_element()
    }

    fn render_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(detail) = &self.detail else {
            return ui::empty("", strings::detail_hint(), cx).into_any_element();
        };
        let store = self.store.read(cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let line = |label: &'static str, value: AnyElement| {
            h_flex()
                .items_start()
                .gap_3()
                .text_xs()
                .child(div().w(px(84.)).flex_none().text_color(muted).child(label))
                .child(div().flex_1().min_w_0().child(value))
        };
        let commit_link = |hash: &str| {
            let hash = hash.to_owned();
            let short: SharedString = hash.get(..8).unwrap_or(&hash).to_owned().into();
            Button::new(SharedString::from(format!("parent-{hash}")))
                .link()
                .xsmall()
                .font_family(theme.mono_font_family.clone())
                .label(short)
                .on_click(cx.listener(move |this, _, _, cx| this.reveal(&hash, cx)))
        };
        let summary = |hash: &str| {
            let subject = store.commit(hash).map(|commit| commit.subject.clone()).unwrap_or_default();
            h_flex().gap_2().child(commit_link(hash)).child(div().truncate().child(SharedString::from(subject)))
        };
        let commit = match &detail.scope {
            Scope::Commit(hash) => store.commit(hash),
            _ => None,
        };
        let title: SharedString = match &detail.scope {
            Scope::Commit(hash) => commit.map_or_else(|| hash.clone(), |commit| commit.subject.clone()).into(),
            Scope::Range { .. } => strings::comparison().into(),
            _ => strings::uncommitted().into(),
        };
        let body = detail.details.message.split_once('\n').map(|(_, body)| body.trim()).filter(|body| !body.is_empty());
        let info = v_flex()
            .p_3()
            .gap_2()
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).child(title)),
            )
            .children(body.map(|body| div().text_sm().child(SharedString::from(body.to_owned()))))
            .when_some(commit, |this, commit| {
                let hash = commit.hash.clone();
                this.child(line(
                    strings::column_commit(),
                    h_flex()
                        .gap_1()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family(theme.mono_font_family.clone())
                                .child(SharedString::from(hash.clone())),
                        )
                        .child(
                            ui::tool("copy-hash", "copy", strings::copy_hash())
                                .xsmall()
                                .on_click(move |_, window, cx| ui::copy(hash.clone(), window, cx)),
                        )
                        .into_any_element(),
                ))
                .child(line(
                    strings::author(),
                    div().child(format!("{} <{}>", commit.author, commit.email)).into_any_element(),
                ))
                .when(!detail.details.committer.is_empty() && detail.details.committer != commit.author, |this| {
                    this.child(line(
                        strings::committer(),
                        div().child(SharedString::from(detail.details.committer.clone())).into_any_element(),
                    ))
                })
                .child(line(strings::column_date(), div().child(strings::date(commit.time)).into_any_element()))
                .when(!commit.parents.is_empty(), |this| {
                    let parents = commit.parents.iter().map(|hash| summary(hash));
                    this.child(line(strings::parents(), v_flex().children(parents).into_any_element()))
                })
                .when(!detail.details.contained.is_empty(), |this| {
                    let names = detail.details.contained.join(", ");
                    this.child(line(strings::contained_in(), div().child(SharedString::from(names)).into_any_element()))
                })
            })
            .when_some(
                match &detail.scope {
                    Scope::Range { from, to } => Some((from, to)),
                    _ => None,
                },
                |this, (from, to)| {
                    this.child(line(strings::from(), summary(from).into_any_element())).child(line(
                        strings::to(),
                        match to {
                            Some(to) => summary(to).into_any_element(),
                            None => div().child(strings::working_tree()).into_any_element(),
                        },
                    ))
                },
            );
        let files = detail.files.clone();
        let (added, deleted) = files.iter().fold((0, 0), |(added, deleted), file| (added + file.added, deleted + file.deleted));
        let list = if detail.loading {
            ui::loading(cx).into_any_element()
        } else if let Some(error) = &detail.error {
            ui::empty(strings::could_not_read(), error.clone(), cx).into_any_element()
        } else if files.is_empty() {
            ui::empty(strings::no_changes(), "", cx).into_any_element()
        } else {
            div()
                .relative()
                .size_full()
                .child(
                    uniform_list(
                        "commit-files",
                        files.len(),
                        cx.processor(move |_, range: Range<usize>, _, cx| {
                            range
                                .map(|ix| {
                                    let file = &files[ix];
                                    let (letter, color) = ui::status(file.status, cx);
                                    let path = file.path.clone();
                                    ListItem::new(path.clone())
                                        .h(px(26.))
                                        .w_full()
                                        .px_3()
                                        .text_sm()
                                        .accessibility_label(path.clone())
                                        .child(
                                            h_flex()
                                                .w_full()
                                                .min_w_0()
                                                .gap_2()
                                                .child(div().w(px(12.)).flex_none().text_xs().text_color(color).child(letter))
                                                .child(ui::file_name(&path, cx))
                                                .child(ui::counts(file.added, file.deleted, cx)),
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| this.open_changes(Some(path.clone()), cx)))
                                        .into_any_element()
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .size_full()
                    .track_scroll(&self.file_scroll),
                )
                .child(Scrollbar::vertical(&self.file_scroll))
                .into_any_element()
        };
        h_flex()
            .size_full()
            .items_start()
            .child(
                div()
                    .id("commit-info")
                    .h_full()
                    .w_1_2()
                    .border_r_1()
                    .border_color(theme.border)
                    .overflow_y_scroll()
                    .track_scroll(&self.detail_scroll)
                    .child(info)
                    .vertical_scrollbar(&self.detail_scroll),
            )
            .child(
                v_flex()
                    .h_full()
                    .w_1_2()
                    .min_w_0()
                    .child(
                        ui::header(cx)
                            .pl_3()
                            .gap_2()
                            .text_sm()
                            .child(strings::file_count(detail.files.len()))
                            .child(ui::counts(added, deleted, cx))
                            .child(div().flex_1())
                            .child(
                                Button::new("browse")
                                    .ghost()
                                    .small()
                                    .icon(ui::icon("folder"))
                                    .label(strings::browse_files())
                                    .on_click(cx.listener(|this, _, _, cx| this.browse(cx))),
                            )
                            .child(
                                Button::new("view-changes")
                                    .outline()
                                    .small()
                                    .icon(ui::icon("file-diff"))
                                    .label(strings::view_changes())
                                    .on_click(cx.listener(|this, _, _, cx| this.open_changes(None, cx))),
                            ),
                    )
                    .child(div().flex_1().min_h_0().child(list)),
            )
            .into_any_element()
    }
}

/// Dessine la tranche du graphe qui passe par une ligne : la fin des traits
/// venus du dessus, le début de ceux qui descendent, puis le commit.
fn paint_graph(graph: Arc<Graph>, ix: usize, worktree: bool, head: bool, cx: &App) -> Canvas<()> {
    let background = cx.theme().background;
    let muted = cx.theme().muted_foreground;
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            let x = |column: usize| bounds.left() + px(MARGIN + LANE * column as f32);
            let middle = bounds.center().y;
            window.with_content_mask(Some(ContentMask { bounds, ..Default::default() }), |window| {
                let above = ix.checked_sub(1).map(|above| (&graph.rows[above], middle - px(ROW)));
                for (row, top) in above.into_iter().chain([(&graph.rows[ix], middle)]) {
                    let bottom = top + px(ROW);
                    for edge in &row.edges {
                        let mut path = PathBuilder::stroke(px(2.));
                        if edge.dashed {
                            path = path.dash_array(&[px(3.), px(3.)]);
                        }
                        let (from, to) = (point(x(edge.from), top), point(x(edge.to), bottom));
                        path.move_to(from);
                        if edge.from == edge.to {
                            path.line_to(to);
                        } else {
                            let bend = px(ROW * 0.55);
                            path.cubic_bezier_to(to, point(from.x, top + bend), point(to.x, bottom - bend));
                        }
                        let color = if edge.dashed { muted } else { ui::lane_color(edge.color, cx) };
                        if let Ok(path) = path.build() {
                            window.paint_path(path, color);
                        }
                    }
                }
                let row = &graph.rows[ix];
                let color = if worktree { muted } else { ui::lane_color(row.color, cx) };
                let hollow = worktree || head;
                let radius = px(if head { DOT + 1. } else { DOT });
                let dot = Bounds::centered_at(point(x(row.column), middle), size(radius * 2., radius * 2.));
                window.paint_quad(quad(
                    dot,
                    radius,
                    if hollow { background } else { color },
                    if hollow { px(2.) } else { px(0.) },
                    color,
                    BorderStyle::Solid,
                ));
            });
        },
    )
}

fn commit_menu(mut menu: PopupMenu, commit: &Commit, view: &Entity<GraphView>, cx: &App) -> PopupMenu {
    let store = view.read(cx).store.clone();
    let item = |label: &'static str, name: &str, run: fn(&mut GraphView, &str, &mut Window, &mut Context<GraphView>)| {
        let (view, hash) = (view.clone(), commit.hash.clone());
        PopupMenuItem::new(label)
            .icon(ui::icon(name))
            .on_click(move |_, window, cx| view.update(cx, |this, cx| run(this, &hash, window, cx)))
    };
    let selected = view.read(cx).selected.clone();
    let comparable = selected.is_some_and(|selected| selected != commit.hash);
    menu = menu.item(item(strings::view_changes(), "file-diff", |this, hash, _, cx| {
        this.select(hash.to_owned(), false, cx);
        this.open_changes(None, cx);
    }));
    if comparable {
        menu = menu.item(item(strings::compare_with_selected(), "git-compare", |this, hash, _, cx| {
            this.select(hash.to_owned(), true, cx)
        }));
    }
    if commit.is_worktree() {
        return menu;
    }
    menu = menu.item(item(strings::compare_with_worktree(), "git-compare", |this, hash, _, cx| {
        this.selected = Some(hash.to_owned());
        this.select(log::WORKTREE.to_owned(), true, cx);
    }));

    // Les branches posées sur ce commit : c'est elles que l'on veut d'abord.
    menu = menu.separator();
    for reference in &commit.refs {
        let remote = match reference.kind {
            RefKind::Branch { current: false } => false,
            RefKind::Remote => true,
            _ => continue,
        };
        let (store, name) = (store.clone(), reference.name.clone());
        menu = menu.item(
            PopupMenuItem::new(strings::checkout_name(&reference.name)).icon(ui::icon("git-branch")).on_click(
                move |_, _, cx| {
                    let name = name.clone();
                    store.update(cx, |store, cx| store.checkout(name, remote, cx));
                },
            ),
        );
    }
    let is_stash = commit.refs.iter().any(|name| name.kind == RefKind::Stash);
    if !is_stash {
        let (checkout, hash) = (store.clone(), commit.hash.clone());
        menu = menu
            .item(PopupMenuItem::new(strings::checkout_commit()).icon(ui::icon("circle-dot")).on_click(move |_, _, cx| {
                let hash = hash.clone();
                checkout.update(cx, |store, cx| {
                    store.run(
                        strings::checkout(),
                        move |repo| ops::checkout_commit(repo, &hash).map(|()| strings::detached().into()),
                        |_, _, _| {},
                        cx,
                    )
                });
            }))
            .item(item(strings::create_branch_here(), "git-branch-plus", |this, hash, window, cx| {
                dialogs::create_branch(this.store.clone(), hash.to_owned(), window, cx)
            }))
            .item(item(strings::create_tag_here(), "tag", |this, hash, window, cx| {
                dialogs::create_tag(this.store.clone(), hash.to_owned(), window, cx)
            }));
    }
    let subject = commit.subject.clone();
    menu = menu
        .separator()
        .item(item(strings::copy_hash(), "copy", |_, hash, window, cx| ui::copy(hash, window, cx)))
        .item(PopupMenuItem::new(strings::copy_subject()).on_click(move |_, window, cx| ui::copy(subject.clone(), window, cx)));
    for reference in &commit.refs {
        let name = reference.name.clone();
        menu = menu.item(
            PopupMenuItem::new(strings::copy_named(&reference.name))
                .on_click(move |_, window, cx| ui::copy(name.clone(), window, cx)),
        );
    }
    menu
}

impl Render for GraphView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().size_full().child(self.render_toolbar(cx)).child(
            div().flex_1().min_h_0().child(
                v_resizable("graph-split").child(resizable_panel().child(self.render_list(cx))).child(
                    resizable_panel()
                        .size(px(260.))
                        .size_range(px(120.)..px(700.))
                        .child(div().size_full().bg(cx.theme().background).child(self.render_detail(cx))),
                ),
            ),
        )
    }
}
