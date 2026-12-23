//! La fenêtre : la barre de titre, les trois modes et les panneaux autour.

use std::path::{Path, PathBuf};

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, TitleBar, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        notification::Notification,
        resizable::{h_resizable, resizable_panel},
        spinner::Spinner,
        tab::{Tab, TabBar},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    changes::ChangesView,
    chat::{Ask, ChatEvent, ChatPanel},
    config::Config,
    files::FilesView,
    dialogs,
    git::{Repo, ops},
    graph_view::GraphView,
    history::HistoryPanel,
    settings,
    store::{Destination, Store, StoreEvent},
    strings,
    terminal::TerminalPanel,
    ui,
};

actions!(
    giternium,
    [
        OpenFolder, ShowChanges, ShowFiles, ShowGraph, ToggleSide, ShowClaude, ToggleTerminal, ToggleLayout, NextChange,
        PreviousChange, NextFile, PreviousFile, Find, Refresh, Fetch, Pull, Push, Ship, SwitchBranch, NewBranch,
        GoBack, GoForward, OpenSettings, CloseWindow, Minimize, Hide, Quit, Dismiss, Explain, Review, Definition
    ]
);

pub const CONTEXT: &str = "Giternium";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-o", OpenFolder, None),
        KeyBinding::new("cmd-1", ShowChanges, None),
        KeyBinding::new("cmd-2", ShowFiles, None),
        KeyBinding::new("cmd-3", ShowGraph, None),
        KeyBinding::new("ctrl-cmd-i", ToggleSide, None),
        KeyBinding::new("ctrl-cmd-d", ToggleLayout, None),
        KeyBinding::new("ctrl-cmd-down", NextChange, None),
        KeyBinding::new("ctrl-cmd-up", PreviousChange, None),
        KeyBinding::new("ctrl-alt-cmd-down", NextFile, None),
        KeyBinding::new("ctrl-alt-cmd-up", PreviousFile, None),
        KeyBinding::new("cmd-f", Find, Some(CONTEXT)),
        KeyBinding::new("escape", Dismiss, Some(CONTEXT)),
        KeyBinding::new("cmd-r", Refresh, None),
        KeyBinding::new("cmd-b", SwitchBranch, None),
        KeyBinding::new("shift-cmd-n", NewBranch, None),
        KeyBinding::new("shift-cmd-p", Pull, None),
        KeyBinding::new("cmd-p", Ship, None),
        KeyBinding::new("shift-cmd-a", ShowClaude, None),
        KeyBinding::new("shift-cmd-e", Explain, None),
        KeyBinding::new("shift-cmd-r", Review, None),
        KeyBinding::new("ctrl-`", ToggleTerminal, None),
        KeyBinding::new("cmd-j", ToggleTerminal, None),
        KeyBinding::new("ctrl-cmd-left", GoBack, None),
        KeyBinding::new("ctrl-cmd-right", GoForward, None),
        KeyBinding::new("f12", Definition, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    set_menus(cx);
}

/// Les menus de macOS ; à refaire quand la langue change.
pub fn set_menus(cx: &mut App) {
    use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
    cx.set_menus(vec![
        Menu::new("Giternium").items([
            MenuItem::action(strings::settings_menu(), OpenSettings),
            MenuItem::separator(),
            MenuItem::action(strings::hide(), Hide),
            MenuItem::action(strings::quit(), Quit),
        ]),
        Menu::new(strings::menu_file()).items([
            MenuItem::action(strings::open_folder(), OpenFolder),
            MenuItem::separator(),
            MenuItem::action(strings::close(), CloseWindow),
        ]),
        Menu::new(strings::menu_edit()).items([
            MenuItem::os_action(strings::undo(), Undo, OsAction::Undo),
            MenuItem::os_action(strings::redo(), Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(strings::cut(), Cut, OsAction::Cut),
            MenuItem::os_action(strings::copy(), Copy, OsAction::Copy),
            MenuItem::os_action(strings::paste(), Paste, OsAction::Paste),
            MenuItem::os_action(strings::select_all(), SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action(strings::find(), Find),
        ]),
        Menu::new(strings::menu_view()).items([
            MenuItem::action(strings::changes(), ShowChanges),
            MenuItem::action(strings::files(), ShowFiles),
            MenuItem::action(strings::graph(), ShowGraph),
            MenuItem::separator(),
            MenuItem::action(strings::toggle_history(), ToggleSide),
            MenuItem::action(strings::toggle_terminal(), ToggleTerminal),
            MenuItem::action(strings::toggle_layout(), ToggleLayout),
        ]),
        Menu::new(strings::menu_navigate()).items([
            MenuItem::action(strings::next_change(), NextChange),
            MenuItem::action(strings::previous_change(), PreviousChange),
            MenuItem::action(strings::next_file(), NextFile),
            MenuItem::action(strings::previous_file(), PreviousFile),
            MenuItem::separator(),
            MenuItem::action(strings::go_to_definition(), Definition),
            MenuItem::action(strings::go_back(), GoBack),
            MenuItem::action(strings::go_forward(), GoForward),
        ]),
        Menu::new(strings::menu_repository()).items([
            MenuItem::action(strings::ship_menu(), Ship),
            MenuItem::action(strings::push(), Push),
            MenuItem::action(strings::pull(), Pull),
            MenuItem::action(strings::fetch(), Fetch),
            MenuItem::separator(),
            MenuItem::action(strings::switch_branch(), SwitchBranch),
            MenuItem::action(strings::create_branch(), NewBranch),
            MenuItem::separator(),
            MenuItem::action(strings::refresh(), Refresh),
        ]),
        Menu::new("Claude").items([
            MenuItem::action(strings::ask_claude(), ShowClaude),
            MenuItem::action(strings::explain(), Explain),
            MenuItem::action(strings::review(), Review),
        ]),
        Menu::new(strings::menu_window()).items([MenuItem::action(strings::minimize(), Minimize)]),
    ]);
}

/// Le bord du terminal, pendant qu'on le tire.
struct ResizeTerminal;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Changes,
    Files,
    Graph,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    History,
    Claude,
}

/// Un dépôt ouvert, avec ses vues : passer à un autre ne perd rien.
struct Session {
    store: Entity<Store>,
    changes: Entity<ChangesView>,
    files: Entity<FilesView>,
    graph: Entity<GraphView>,
    history: Entity<HistoryPanel>,
    chat: Entity<ChatPanel>,
    /// Créé à la première ouverture : un shell inutile ne tourne jamais.
    terminal: Option<Entity<TerminalPanel>>,
    mode: Mode,
    _subscriptions: Vec<Subscription>,
}

pub struct Workspace {
    sessions: Vec<Session>,
    active: usize,
    side: Side,
    side_open: bool,
    terminal_open: bool,
    terminal_height: Pixels,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let subscriptions = vec![
            cx.on_focus_lost(window, |this, window, cx| this.focus.focus(window, cx)),
            cx.observe_global_in::<Config>(window, |_, _, cx| cx.notify()),
        ];
        let mut this =
            Self { sessions: vec![], active: 0, side: Side::History, side_open: true, terminal_open: false, terminal_height: px(260.), focus, _subscriptions: subscriptions };
        if let Some(path) = path {
            this.open(&path, window, cx);
        }
        this
    }

    fn session(&self) -> Option<&Session> {
        self.sessions.get(self.active)
    }

    pub fn open(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let repo = match Repo::open(path) {
            Ok(repo) => repo,
            Err(_) => {
                let text = path.display().to_string();
                window.push_notification(Notification::error(text).title(strings::not_a_repository()), cx);
                Config::edit(cx, |config| config.forget(path));
                return;
            }
        };
        let root = repo.root().to_path_buf();
        window.set_window_title(&repo.name());
        Config::edit(cx, |config| config.opened(&root));
        if let Some(ix) = self.sessions.iter().position(|session| session.store.read(cx).repo.root() == root) {
            self.active = ix;
        } else {
            let store = cx.new(|cx| Store::new(repo, cx));
            let chat = cx.new(|cx| ChatPanel::new(store.clone(), window, cx));
            let session = Session {
                changes: cx.new(|cx| ChangesView::new(store.clone(), window, cx)),
                files: cx.new(|cx| FilesView::new(store.clone(), window, cx)),
                graph: cx.new(|cx| GraphView::new(store.clone(), window, cx)),
                history: cx.new(|cx| HistoryPanel::new(store.clone(), window, cx)),
                terminal: None,
                mode: Mode::Changes,
                _subscriptions: vec![
                    cx.subscribe_in(&chat, window, |this, _, event, window, cx| this.on_chat(event, window, cx)),
                    cx.observe(&store, |_, _, cx| cx.notify()),
                    cx.subscribe_in(&store, window, |this, _, event, window, cx| this.on_store(event, window, cx)),
                ],
                chat,
                store,
            };
            self.sessions.push(session);
            self.active = self.sessions.len() - 1;
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn on_store(&mut self, event: &StoreEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            StoreEvent::Notice { error, title, text } => {
                let note = if text.is_empty() {
                    Notification::new().message(title.clone())
                } else {
                    Notification::new().title(title.clone()).message(text.clone())
                };
                let kind = if *error {
                    gpui_kit::component::notification::NotificationType::Error
                } else {
                    gpui_kit::component::notification::NotificationType::Success
                };
                window.push_notification(note.with_type(kind).autohide(!*error), cx);
            }
            StoreEvent::Go(destination) => self.go(destination.clone(), window, cx),
            _ => {}
        }
    }

    fn go(&mut self, destination: Destination, window: &mut Window, cx: &mut Context<Self>) {
        match destination {
            Destination::Changes => self.set_mode(Mode::Changes, window, cx),
            Destination::File { path, line } => {
                self.set_mode(Mode::Files, window, cx);
                if let Some(session) = self.session().filter(|_| !path.is_empty()) {
                    session.files.update(cx, |files, cx| {
                        files.open(path, line, window, cx);
                        files.focus(window, cx);
                    });
                }
            }
            Destination::Graph(hash) => {
                self.set_mode(Mode::Graph, window, cx);
                if let (Some(session), Some(hash)) = (self.session(), hash) {
                    session.graph.update(cx, |graph, cx| graph.reveal(&hash, cx));
                }
            }
            Destination::Claude(text) => {
                self.show_claude(window, cx);
                if let Some(session) = self.session().filter(|_| !text.is_empty()) {
                    session.chat.update(cx, |chat, cx| chat.ask(Ask::Question, text, cx));
                }
            }
        }
    }

    fn on_chat(&mut self, event: &ChatEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session() else { return };
        let changes = session.changes.clone();
        match event {
            ChatEvent::Findings(scope, findings) => {
                changes.update(cx, |changes, cx| changes.show_findings(scope.clone(), findings.clone(), cx))
            }
            ChatEvent::ShowLine { path, line } => {
                self.set_mode(Mode::Changes, window, cx);
                changes.update(cx, |changes, cx| changes.show_line(path, *line, cx));
            }
        }
    }

    fn show_claude(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.side = Side::Claude;
        self.side_open = true;
        if let Some(session) = self.sessions.get_mut(self.active) {
            // Le graphe prend toute la largeur : on revient au diff pour discuter.
            if session.mode == Mode::Graph {
                session.mode = Mode::Changes;
            }
            session.chat.update(cx, |chat, cx| chat.focus(window, cx));
        }
        cx.notify();
    }

    fn ask(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        self.show_claude(window, cx);
        if let Some(session) = self.session() {
            session.chat.update(cx, |chat, cx| chat.ask(ask, String::new(), cx));
        }
    }

    fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get_mut(self.active) else { return };
        let focused = session.terminal.as_ref().is_some_and(|terminal| terminal.focus_handle(cx).is_focused(window));
        // Ouvert mais ailleurs : le raccourci y ramène le clavier avant de le fermer.
        self.terminal_open = !self.terminal_open || !focused;
        if self.terminal_open {
            let root = session.store.read(cx).repo.root().to_path_buf();
            let terminal = session.terminal.get_or_insert_with(|| cx.new(|cx| TerminalPanel::new(root, cx)));
            terminal.update(cx, |terminal, cx| terminal.focus(window, cx));
        } else {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session() else { return };
        match session.mode {
            Mode::Changes => session.changes.update(cx, |view, cx| view.open_find(window, cx)),
            Mode::Files => session.files.update(cx, |view, cx| view.find(window, cx)),
            Mode::Graph => session.graph.update(cx, |view, cx| view.focus_search(window, cx)),
        }
    }

    fn in_changes(&mut self, cx: &mut Context<Self>, run: impl FnOnce(&mut ChangesView, &mut Context<ChangesView>)) {
        if let Some(session) = self.session().filter(|session| session.mode == Mode::Changes) {
            session.changes.update(cx, run);
        }
    }

    fn in_files(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut FilesView, &mut Window, &mut Context<FilesView>),
    ) {
        if let Some(session) = self.session().filter(|session| session.mode == Mode::Files) {
            session.files.update(cx, |files, cx| run(files, window, cx));
        }
    }

    fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.sessions.get_mut(self.active) {
            session.mode = mode;
            match mode {
                Mode::Changes => session.changes.update(cx, |view, cx| view.focus(window, cx)),
                Mode::Files => self.focus.focus(window, cx),
                Mode::Graph => session.graph.update(cx, |view, cx| view.focus(window, cx)),
            }
            cx.notify();
        }
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(strings::open_repository().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await
                && let Some(path) = paths.first()
            {
                let _ = this.update_in(cx, |this, window, cx| this.open(path, window, cx));
            }
        })
        .detach();
    }

    fn run(&mut self, label: &'static str, done: &'static str, action: fn(&Repo) -> Result<(), String>, cx: &mut Context<Self>) {
        if let Some(session) = self.session() {
            session.store.update(cx, |store, cx| {
                store.run(label, move |repo| action(repo).map(|()| done.into()), |_, _, _| {}, cx)
            });
        }
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        self.run(strings::fetch(), strings::fetched(), ops::fetch, cx);
    }

    fn pull(&mut self, cx: &mut Context<Self>) {
        self.run(strings::pull(), strings::pulled(), ops::pull, cx);
    }

    fn push(&mut self, cx: &mut Context<Self>) {
        self.run(strings::push(), strings::pushed(), |repo| ops::push(repo).map(drop), cx);
    }

    fn render_repo_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let name: SharedString =
            self.session().map_or("Giternium".into(), |session| session.store.read(cx).repo.name().into());
        let recent = Config::get(cx).recent.clone();
        let current = self.session().map(|session| session.store.read(cx).repo.root().to_path_buf());
        let view = cx.entity();
        Button::new("repository")
            .ghost()
            .small()
            .label(name)
            .font_weight(FontWeight::SEMIBOLD)
            .dropdown_caret(true)
            .tooltip(strings::open_repository())
            .dropdown_menu(move |mut menu, _, _| {
                for path in &recent {
                    let (view, target) = (view.clone(), path.clone());
                    let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into());
                    menu = menu.item(
                        PopupMenuItem::new(name)
                            .checked(Some(path) == current.as_ref())
                            .on_click(move |_, window, cx| view.update(cx, |this, cx| this.open(&target, window, cx))),
                    );
                }
                if !recent.is_empty() {
                    menu = menu.separator();
                }
                menu.menu(strings::open_folder(), Box::new(OpenFolder))
            })
    }

    fn render_title(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self.session();
        TitleBar::new().h(px(44.)).child(
            h_flex()
                .w_full()
                .h_full()
                .pr_2()
                .gap_2()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(self.render_repo_button(cx))
                        .when_some(session, |this, session| {
                            let store = session.store.read(cx);
                            let head = &store.history.head;
                            this.child(
                                Button::new("branch")
                                    .ghost()
                                    .small()
                                    .icon(ui::icon("git-branch"))
                                    .label(head.branch.clone().unwrap_or_else(|| strings::detached().into()))
                                    .tooltip_with_action(strings::switch_branch(), &SwitchBranch, Some(CONTEXT))
                                    .on_click(|_, window, cx| window.dispatch_action(Box::new(SwitchBranch), cx)),
                            )
                            .when_some(store.busy.clone(), |this, label| {
                                this.child(Spinner::new().xsmall())
                                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(label))
                            })
                        }),
                )
                .when_some(session, |this, session| {
                    let modes = [
                        (Mode::Changes, strings::changes()),
                        (Mode::Files, strings::files()),
                        (Mode::Graph, strings::graph()),
                    ];
                    let selected = modes.iter().position(|(mode, _)| *mode == session.mode).unwrap_or(0);
                    this.child(
                        TabBar::new("modes")
                            .segmented()
                            .small()
                            .selected_index(selected)
                            .children(modes.map(|(_, label)| Tab::from(label)))
                            .on_click(cx.listener(move |this, ix: &usize, window, cx| {
                                this.set_mode(modes[*ix].0, window, cx)
                            })),
                    )
                })
                .child(h_flex().flex_1().min_w_0().justify_end().gap_1().when_some(session, |this, session| {
                    let store = session.store.read(cx);
                    let head = &store.history.head;
                    let full_width = session.mode == Mode::Graph;
                    let busy = store.busy.is_some();
                    let sync = |id: &'static str, name: &str, tip: &'static str, count: usize| {
                        ui::tool(id, name, tip).disabled(busy).when(count > 0, |this| this.label(format!("{count}")))
                    };
                    this.child(
                        sync("fetch", "refresh-cw", strings::fetch(), 0)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(Fetch), cx)),
                    )
                    .child(
                        sync("pull", "arrow-down", strings::pull(), head.behind)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(Pull), cx)),
                    )
                    .child(
                        sync("push", "arrow-up", strings::push(), head.ahead)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(Push), cx)),
                    )
                    .child(
                        Button::new("ship")
                            .primary()
                            .small()
                            .icon(ui::icon("rocket"))
                            .label(strings::ship())
                            .disabled(busy || (head.changed == 0 && head.ahead == 0))
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(Ship), cx)),
                    )
                    .child(
                        ui::tool("terminal", "square-terminal", strings::toggle_terminal())
                            .selected(self.terminal_open)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleTerminal), cx)),
                    )
                    .child(
                        ui::tool("side", "panel-right", strings::toggle_history())
                            .selected(self.side_open && !full_width)
                            .disabled(full_width)
                            .on_click(|_, window, cx| window.dispatch_action(Box::new(ToggleSide), cx)),
                    )
                }))
                .child(
                    ui::tool("settings", "settings", strings::settings())
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx)),
                ),
        )
    }

    fn render_side(&self, session: &Session, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(cx.theme().sidebar)
            .child(
                ui::header(cx).child(
                    TabBar::new("side")
                        .underline()
                        .small()
                        .selected_index(if self.side == Side::History { 0 } else { 1 })
                        .child(Tab::from(strings::history()))
                        .child(Tab::from(strings::claude()))
                        .on_click(cx.listener(|this, ix: &usize, _, cx| {
                            this.side = if *ix == 0 { Side::History } else { Side::Claude };
                            cx.notify();
                        })),
                ),
            )
            .child(div().flex_1().min_h_0().map(|this| match self.side {
                Side::History => this.child(session.history.clone()),
                Side::Claude => this.child(session.chat.clone()),
            }))
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> AnyElement {
        let recent = Config::get(cx).recent.clone();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_4()
            .child(ui::icon("git-graph").size(px(40.)).text_color(cx.theme().muted_foreground))
            .child(div().text_base().child(strings::welcome()))
            .child(
                Button::new("open-folder")
                    .primary()
                    .label(strings::open_folder())
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFolder), cx)),
            )
            .child(v_flex().gap_1().items_center().children(recent.into_iter().take(6).enumerate().map(|(ix, path)| {
                Button::new(("recent", ix)).ghost().small().label(path.display().to_string()).on_click(
                    cx.listener(move |this, _, window, cx| this.open(&path, window, cx)),
                )
            })))
            .into_any_element()
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(session) = self.session() else { return self.render_welcome(cx) };
        let center: AnyElement = match session.mode {
            Mode::Changes => session.changes.clone().into_any_element(),
            Mode::Files => session.files.clone().into_any_element(),
            Mode::Graph => session.graph.clone().into_any_element(),
        };
        let main = h_resizable("main").child(resizable_panel().child(center)).child(
            resizable_panel()
                .size(px(330.))
                .fixed()
                .size_range(px(240.)..px(700.))
                .visible(self.side_open && session.mode != Mode::Graph)
                .child(self.render_side(session, cx)),
        );
        let terminal = session.terminal.clone().filter(|_| self.terminal_open);
        v_flex()
            .size_full()
            .on_drag_move(cx.listener(|this, event: &DragMoveEvent<ResizeTerminal>, _, cx| {
                let height = event.bounds.bottom() - event.event.position.y;
                this.terminal_height = height.clamp(px(90.), (event.bounds.size.height - px(160.)).max(px(90.)));
                cx.notify();
            }))
            .child(div().flex_1().min_h_0().child(main))
            .children(terminal.map(|terminal| {
                v_flex()
                    .flex_none()
                    .h(self.terminal_height)
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .id("resize-terminal")
                            .flex_none()
                            .h(px(5.))
                            .cursor_row_resize()
                            .on_drag(ResizeTerminal, |_, _, _, cx| cx.new(|_| Empty)),
                    )
                    .child(div().flex_1().min_h_0().child(terminal))
            }))
            .into_any_element()
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_action(cx.listener(|this, _: &OpenFolder, window, cx| this.choose_folder(window, cx)))
            .on_action(cx.listener(|this, _: &ShowChanges, window, cx| this.set_mode(Mode::Changes, window, cx)))
            .on_action(cx.listener(|this, _: &ShowFiles, window, cx| this.set_mode(Mode::Files, window, cx)))
            .on_action(cx.listener(|this, _: &ShowGraph, window, cx| this.set_mode(Mode::Graph, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleSide, _, cx| {
                this.side_open ^= true;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Fetch, _, cx| this.fetch(cx)))
            .on_action(cx.listener(|this, _: &Pull, _, cx| this.pull(cx)))
            .on_action(cx.listener(|this, _: &Push, _, cx| this.push(cx)))
            .on_action(cx.listener(|this, _: &Ship, window, cx| {
                if let Some(session) = this.session() {
                    dialogs::ship(session.store.clone(), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowClaude, window, cx| this.show_claude(window, cx)))
            .on_action(cx.listener(|this, _: &Explain, window, cx| this.ask(Ask::Explain, window, cx)))
            .on_action(cx.listener(|this, _: &Review, window, cx| this.ask(Ask::Review, window, cx)))
            .on_action(cx.listener(|this, _: &ToggleTerminal, window, cx| this.toggle_terminal(window, cx)))
            .on_action(cx.listener(|_, _: &OpenSettings, window, cx| settings::open(window, cx)))
            .on_action(cx.listener(|_, _: &ToggleLayout, _, cx| Config::edit(cx, |config| config.settings.split ^= true)))
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| window.remove_window()))
            .on_action(cx.listener(|_, _: &Minimize, window, _| window.minimize_window()))
            .on_action(cx.listener(|this, _: &Find, window, cx| this.find(window, cx)))
            .on_action(cx.listener(|this, _: &NextFile, _, cx| this.in_changes(cx, |view, cx| view.step_file(true, cx))))
            .on_action(cx.listener(|this, _: &PreviousFile, _, cx| this.in_changes(cx, |view, cx| view.step_file(false, cx))))
            .on_action(cx.listener(|this, _: &NextChange, _, cx| this.in_changes(cx, |view, cx| view.step_change(true, cx))))
            .on_action(
                cx.listener(|this, _: &PreviousChange, _, cx| this.in_changes(cx, |view, cx| view.step_change(false, cx))),
            )
            .on_action(cx.listener(|this, _: &GoBack, window, cx| {
                this.in_files(window, cx, |view, window, cx| view.travel(false, window, cx))
            }))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| {
                this.in_files(window, cx, |view, window, cx| view.travel(true, window, cx))
            }))
            .on_action(cx.listener(|this, _: &Definition, window, cx| {
                this.in_files(window, cx, |view, _, cx| view.go_to_definition(cx))
            }))
            .on_action(cx.listener(|this, _: &Dismiss, window, cx| {
                let session = this.session().filter(|session| session.mode == Mode::Changes);
                let closed = session.is_some_and(|session| {
                    session.changes.update(cx, |changes, cx| changes.close_find(window, cx))
                });
                if !closed {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &Refresh, _, cx| {
                if let Some(session) = this.session() {
                    session.store.update(cx, |store, cx| {
                        store.refresh(cx);
                        store.reload_patch(cx);
                    });
                }
            }))
            .on_action(cx.listener(|this, _: &SwitchBranch, window, cx| {
                if let Some(session) = this.session() {
                    dialogs::switch_branch(session.store.clone(), window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NewBranch, window, cx| {
                if let Some(session) = this.session() {
                    dialogs::create_branch(session.store.clone(), "HEAD".into(), window, cx);
                }
            }))
            .child(self.render_title(cx))
            .child(div().flex_1().min_h_0().child(self.render_body(cx)))
    }
}
