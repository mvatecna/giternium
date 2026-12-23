//! Le panneau Historique : ce que l'on peut regarder, du plus récent au plus ancien.

use std::rc::Rc;

use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _,
        input::{Input, InputEvent, InputState},
        list::ListItem,
        menu::{ContextMenuExt as _, PopupMenuItem},
        scroll::Scrollbar,
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    git::diff::Scope,
    store::{Destination, Store, StoreEvent},
    strings, ui,
};

#[derive(Clone, Copy)]
enum Row {
    Worktree,
    Branch,
    Commit(usize),
}

pub struct HistoryPanel {
    store: Entity<Store>,
    filter: Entity<InputState>,
    rows: Rc<Vec<Row>>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl HistoryPanel {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(strings::search_commits()).clean_on_escape());
        let subscriptions = vec![
            cx.subscribe(&store, |this, _, event, cx| {
                if matches!(event, StoreEvent::History) {
                    this.rebuild(cx);
                }
            }),
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.rebuild(cx);
                }
            }),
        ];
        let mut this = Self {
            store,
            filter,
            rows: Rc::default(),
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.rebuild(cx);
        this
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value().to_lowercase();
        let store = self.store.read(cx);
        let mut rows = vec![];
        if query.is_empty() {
            rows.push(Row::Worktree);
            if store.base.is_some() {
                rows.push(Row::Branch);
            }
        }
        rows.extend(
            store
                .history
                .line
                .iter()
                .enumerate()
                .filter(|(_, commit)| !commit.is_worktree() && commit.matches(&query))
                .map(|(ix, _)| Row::Commit(ix)),
        );
        self.rows = Rc::new(rows);
        cx.notify();
    }

    fn scope(&self, row: Row, cx: &App) -> Scope {
        match row {
            Row::Worktree => Scope::Worktree,
            Row::Branch => Scope::Branch,
            Row::Commit(ix) => Scope::Commit(self.store.read(cx).history.line[ix].hash.clone()),
        }
    }

    fn choose(&mut self, row: Row, compare: bool, cx: &mut Context<Self>) {
        let scope = self.scope(row, cx);
        self.store.update(cx, |store, cx| {
            let scope = match (compare, &store.scope, &scope) {
                (true, Scope::Commit(from), Scope::Commit(to)) if from != to => {
                    // L'historique va du plus récent au plus ancien : on compare vers le plus récent.
                    let at = |hash: &str| store.history.line.iter().position(|commit| commit.hash == hash);
                    let (from, to) = if at(from) < at(to) { (to, from) } else { (from, to) };
                    Scope::Range { from: from.clone(), to: Some(to.clone()) }
                }
                (true, Scope::Commit(from), Scope::Worktree) | (true, Scope::Worktree, Scope::Commit(from)) => {
                    Scope::Range { from: from.clone(), to: None }
                }
                _ => scope,
            };
            store.select(scope, None, cx);
        });
    }

    fn render_row(&self, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let head = &store.history.head;
        let muted = cx.theme().muted_foreground;
        let (id, title, detail, refs, hash): (SharedString, SharedString, SharedString, Vec<Div>, Option<String>) = match row {
            Row::Worktree => (
                "worktree".into(),
                strings::uncommitted().into(),
                if head.changed == 0 { strings::nothing_uncommitted().into() } else { strings::file_count(head.changed).into() },
                vec![],
                None,
            ),
            Row::Branch => (
                "branch".into(),
                strings::branch_comparison().into(),
                format!("{} → {}", store.base.as_deref().unwrap_or_default(), head.branch.as_deref().unwrap_or("HEAD")).into(),
                vec![],
                None,
            ),
            Row::Commit(ix) => {
                let commit = &store.history.line[ix];
                (
                    commit.hash.clone().into(),
                    commit.subject.clone().into(),
                    format!("{} · {}", commit.author, strings::when(commit.time, strings::now())).into(),
                    commit.refs.iter().take(2).map(|name| ui::ref_label(name, cx.theme().blue, cx).max_w(px(110.))).collect(),
                    Some(commit.hash.clone()),
                )
            }
        };
        let selected = match (&store.scope, row) {
            (Scope::Range { from, to }, Row::Commit(ix)) => {
                let hash = &store.history.line[ix].hash;
                hash == from || Some(hash) == to.as_ref()
            }
            (Scope::Range { to: None, .. }, Row::Worktree) => true,
            (scope, _) => *scope == self.scope(row, cx),
        };
        let item = ListItem::new(id)
            .h(px(46.))
            .w_full()
            .px_3()
            .selected(selected)
            .accessibility_label(title.clone())
            .child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_1p5()
                            .text_sm()
                            .when(!matches!(row, Row::Commit(_)), |this| {
                                let name = if matches!(row, Row::Worktree) { "pencil-line" } else { "git-compare" };
                                this.child(ui::icon(name).xsmall().text_color(muted))
                            })
                            .child(div().min_w_0().flex_1().truncate().child(title)),
                    )
                    .child(
                        h_flex()
                            .gap_1p5()
                            .text_xs()
                            .text_color(muted)
                            .child(div().min_w_0().flex_1().truncate().child(detail))
                            .children(refs),
                    ),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.choose(row, event.modifiers().platform || event.modifiers().shift, cx)
            }));
        let Some(hash) = hash else { return item.into_any_element() };
        let view = cx.entity();
        item.context_menu(move |menu, _, _| {
            let (graph, compare, copied) = (hash.clone(), hash.clone(), hash.clone());
            let (graph_view, compare_view) = (view.clone(), view.clone());
            menu.item(PopupMenuItem::new(strings::compare_with_worktree()).on_click(move |_, _, cx| {
                let store = compare_view.read(cx).store.clone();
                let from = compare.clone();
                store.update(cx, |store, cx| store.select(Scope::Range { from, to: None }, None, cx));
            }))
            .item(PopupMenuItem::new(strings::show_in_graph()).on_click(move |_, _, cx| {
                let store = graph_view.read(cx).store.clone();
                let hash = graph.clone();
                store.update(cx, |store, cx| store.go(Destination::Graph(Some(hash)), cx));
            }))
            .separator()
            .item(
                PopupMenuItem::new(strings::copy_hash())
                    .on_click(move |_, window, cx| ui::copy(copied.clone(), window, cx)),
            )
        })
        .into_any_element()
    }
}

impl Render for HistoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows.clone();
        v_flex()
            .size_full()
            .child(
                div().px_1().border_b_1().border_color(cx.theme().border).child(
                    Input::new(&self.filter)
                        .small()
                        .appearance(false)
                        .cleanable(true)
                        .prefix(ui::icon("search").small().text_color(cx.theme().muted_foreground)),
                ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(
                            "history",
                            rows.len(),
                            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                                range.map(|ix| this.render_row(rows[ix], cx)).collect::<Vec<_>>()
                            }),
                        )
                        .size_full()
                        .track_scroll(&self.scroll),
                    )
                    .child(Scrollbar::vertical(&self.scroll)),
            )
    }
}
