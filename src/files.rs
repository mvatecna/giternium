//! Le mode Fichiers : l'arbre du dépôt, au commit regardé, et un lecteur.

use std::{
    collections::HashSet,
    path::Path,
    rc::Rc,
    sync::Arc,
};

use gpui_kit::{
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        diff::DiffFile,
        h_flex,
        input::{DefinitionProvider, Editor, EditorState, Input, InputEvent, InputState, Position, Rope, RopeExt as _},
        list::ListItem,
        menu::PopupMenuItem,
        resizable::{h_resizable, resizable_panel},
        scroll::ScrollableElement as _,
        text::TextView,
        tree::{TreeEvent, TreeItem, TreeState, tree},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    config::Config,
    git::diff,
    lsp,
    store::{Store, StoreEvent},
    strings, ui,
};

const MAX_TEXT: usize = 4 * 1024 * 1024;
const MAX_PLACES: usize = 100;

enum Content {
    Text,
    Image(Arc<Image>),
    Binary,
    Error(SharedString),
}

struct Opened {
    path: SharedString,
    bytes: Arc<Vec<u8>>,
    text: SharedString,
    content: Content,
}

#[derive(Clone, PartialEq)]
struct Place {
    path: SharedString,
    line: usize,
}

pub struct FilesView {
    store: Entity<Store>,
    files: Arc<Vec<String>>,
    /// Le commit dont `files` est la liste.
    revision: Option<String>,
    tree: Entity<TreeState>,
    expanded: HashSet<SharedString>,
    filter: Entity<InputState>,
    editor: Entity<EditorState>,
    opened: Option<Opened>,
    preview: bool,
    preview_scroll: ScrollHandle,
    places: Vec<Place>,
    place: usize,
    listing: Task<()>,
    reading: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl FilesView {
    pub fn new(store: Entity<Store>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(strings::filter_files()).clean_on_escape());
        let editor = cx.new(|cx| EditorState::new(window, cx).line_number(true).searchable(true));
        let view = cx.entity().downgrade();
        editor.update(cx, |editor, _| {
            editor.lsp_mut().definition_provider = Some(Rc::new(Definitions(view.clone())));
            editor.lsp_mut().show_document = Some(Rc::new(move |params, _, cx| {
                let Some(path) = lsp::path(params.uri.as_str()) else { return false };
                let line = params.selection.map_or(0, |range| range.start.line) as usize + 1;
                let _ = view.update(cx, |this, cx| {
                    this.store.update(cx, |store, cx| store.show_location(&path, line, cx));
                });
                true
            }));
        });
        let subscriptions = vec![
            cx.subscribe_in(&store, window, |this, _, event, window, cx| {
                if matches!(event, StoreEvent::Files) {
                    this.refresh(window, cx);
                }
            }),
            cx.observe_in(&tree, window, |this, tree, window, cx| {
                let selected = tree.read(cx).selected_item().filter(|item| !item.is_folder()).map(|item| item.id.clone());
                if let Some(path) = selected
                    && this.opened.as_ref().is_none_or(|opened| opened.path != path)
                {
                    this.open(path, 1, window, cx);
                }
            }),
            cx.subscribe(&tree, |this, _, event, _| match event {
                TreeEvent::Expanded(id) => {
                    this.expanded.insert(id.clone());
                }
                TreeEvent::Collapsed(id) => {
                    this.expanded.remove(id);
                }
            }),
            cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.rebuild_tree(cx);
                }
            }),
            cx.observe_global::<Config>(|_, cx| cx.notify()),
        ];
        let mut this = Self {
            store,
            files: Arc::default(),
            revision: None,
            tree,
            expanded: HashSet::new(),
            filter,
            editor,
            opened: None,
            preview: true,
            preview_scroll: ScrollHandle::new(),
            places: vec![],
            place: 0,
            listing: Task::ready(()),
            reading: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.refresh(window, cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.editor.update(cx, |editor, cx| editor.focus(window, cx));
    }

    pub fn find(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus(window, cx);
        window.dispatch_action(Box::new(gpui_kit::component::input::Search), cx);
    }

    /// Relit la liste des fichiers, et le fichier ouvert s'il a changé.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let (repo, revision) = (store.repo.clone(), store.revision().map(str::to_owned));
        let wanted = revision.clone();
        let old = (revision == self.revision).then(|| self.files.clone());
        let task = cx.background_spawn(async move { diff::files(&repo, revision.as_deref()) });
        self.listing = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.revision = wanted;
                match result {
                    Ok(files) if old.as_deref() != Some(&files) => {
                        this.files = Arc::new(files);
                        this.rebuild_tree(cx);
                    }
                    Ok(_) => {}
                    Err(error) => {
                        this.store.update(cx, |store, cx| store.notice(true, strings::could_not_read(), error, cx))
                    }
                }
            });
        });
        if let Some(opened) = &self.opened {
            let path = opened.path.clone();
            self.read(path, None, window, cx);
        }
    }

    fn rebuild_tree(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value().to_lowercase();
        let files: Vec<&str> =
            self.files.iter().map(String::as_str).filter(|path| path.to_lowercase().contains(&query)).collect();
        let expanded = &self.expanded;
        let open = |id: &str| if query.is_empty() { expanded.contains(id) } else { files.len() < 2000 };
        let items = build_tree(&files, 0, &open);
        self.tree.update(cx, |tree, cx| tree.set_items(items, cx));
        self.select_in_tree(cx);
        cx.notify();
    }

    fn select_in_tree(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.opened.as_ref().map(|opened| opened.path.clone()) else { return };
        if self.files.binary_search_by(|file| file.as_str().cmp(&path)).is_ok() {
            self.tree.update(cx, |tree, cx| {
                tree.reveal_item(&path, ScrollStrategy::Nearest, cx);
                if let Some(ix) = tree.index_of(&path) {
                    tree.set_selected_indices([ix], cx);
                }
            });
        }
    }

    /// Ouvre un fichier et retient d'où l'on vient.
    pub fn open(&mut self, path: SharedString, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.remember(cx);
        let place = Place { path: path.clone(), line };
        self.places.truncate(self.place + 1);
        if self.places.last() != Some(&place) {
            self.places.push(place);
        }
        if self.places.len() > MAX_PLACES {
            self.places.remove(0);
        }
        self.place = self.places.len() - 1;
        self.preview = line <= 1;
        self.read(path, Some(line), window, cx);
    }

    /// Note la ligne où l'on est avant d'en partir.
    fn remember(&mut self, cx: &App) {
        let line = self.editor.read(cx).cursor_position().line as usize + 1;
        if let (Some(place), Some(opened)) = (self.places.get_mut(self.place), &self.opened)
            && place.path == opened.path
        {
            place.line = line;
        }
    }

    pub fn travel(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.remember(cx);
        let next = if forward { Some(self.place + 1) } else { self.place.checked_sub(1) };
        if let Some(place) = next.and_then(|next| self.places.get(next)).cloned() {
            self.place = next.unwrap_or(0);
            self.read(place.path, Some(place.line), window, cx);
        }
    }

    /// `line` : où aller ; `None` : une simple relecture, sans bouger.
    fn read(&mut self, path: SharedString, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let (repo, revision) = (store.repo.clone(), store.revision().map(str::to_owned));
        let wanted = path.clone();
        let task = cx.background_spawn(async move {
            // Un fichier d'une dépendance, hors du dépôt, se lit toujours sur le disque.
            let revision = revision.filter(|_| !wanted.starts_with('/'));
            diff::content(&repo, revision.as_deref(), &wanted)
        });
        self.reading = cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| this.show(path, result, line, window, cx));
        });
    }

    fn show(
        &mut self,
        path: SharedString,
        result: Result<Vec<u8>, String>,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = self.opened.as_ref().filter(|opened| opened.path == path);
        let (bytes, content, text) = match result {
            Ok(bytes) => {
                if same.is_some_and(|opened| *opened.bytes == bytes && !matches!(opened.content, Content::Error(_))) {
                    if let Some(line) = line {
                        self.go_to_line(line, window, cx);
                    }
                    return;
                }
                if let Some(format) = image_format(&path) {
                    let image = Image::from_bytes(format, bytes.clone());
                    (bytes, Content::Image(Arc::new(image)), "".into())
                } else if bytes.len() > MAX_TEXT || bytes[..bytes.len().min(8000)].contains(&0) {
                    (bytes, Content::Binary, "".into())
                } else {
                    let text: SharedString = String::from_utf8_lossy(&bytes).into_owned().into();
                    (bytes, Content::Text, text)
                }
            }
            Err(error) => (vec![], Content::Error(error.into()), "".into()),
        };
        let is_new = same.is_none();
        let language = DiffFile::unchanged(path.clone(), "").language();
        let line = line.unwrap_or_else(|| self.editor.read(cx).cursor_position().line as usize + 1);
        self.editor.update(cx, |editor, cx| {
            if is_new {
                editor.set_highlighter(language, cx);
            }
            editor.set_value(text.clone(), window, cx);
        });
        self.opened = Some(Opened { path, bytes: Arc::new(bytes), text, content });
        if is_new {
            self.preview_scroll.set_offset(point(px(0.), px(0.)));
        }
        self.go_to_line(line, window, cx);
        self.select_in_tree(cx);
    }

    fn go_to_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let position = Position::new(line.saturating_sub(1) as u32, 0);
        self.editor.update(cx, |editor, cx| editor.set_cursor_position(position, window, cx));
        cx.notify();
    }

    pub fn go_to_definition(&mut self, cx: &mut Context<Self>) {
        let Some(opened) = &self.opened else { return };
        let position = self.editor.read(cx).cursor_position();
        let (path, text) = (opened.path.clone(), opened.text.clone());
        self.store.update(cx, |store, cx| {
            store.go_to_definition(path, position.line, position.character, Some(text), cx);
        });
    }

    fn is_markdown(&self) -> bool {
        self.opened.as_ref().is_some_and(|opened| {
            let path = opened.path.to_lowercase();
            matches!(opened.content, Content::Text) && (path.ends_with(".md") || path.ends_with(".markdown"))
        })
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let opened = self.opened.as_ref();
        let markdown = self.is_markdown();
        ui::header(cx)
            .child(
                ui::tool("back", "arrow-left", strings::go_back())
                    .disabled(self.place == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.travel(false, window, cx))),
            )
            .child(
                ui::tool("forward", "arrow-right", strings::go_forward())
                    .disabled(self.place + 1 >= self.places.len())
                    .on_click(cx.listener(|this, _, window, cx| this.travel(true, window, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_1()
                    .truncate()
                    .text_sm()
                    .children(opened.map(|opened| opened.path.clone())),
            )
            .when_some(self.revision.as_ref(), |this, hash| {
                this.child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(SharedString::from(hash.get(..8).unwrap_or(hash).to_owned())),
                )
            })
            .when(markdown, |this| {
                this.child(
                    Button::new("preview")
                        .ghost()
                        .small()
                        .icon(ui::icon(if self.preview { "code" } else { "eye" }))
                        .label(if self.preview { strings::source() } else { strings::preview() })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preview ^= true;
                            cx.notify();
                        })),
                )
            })
            .when_some(opened.map(|opened| opened.path.clone()), |this, path| {
                this.child(
                    ui::tool("copy-path", "copy", strings::copy_path())
                        .on_click(move |_, window, cx| ui::copy(path.to_string(), window, cx)),
                )
            })
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(opened) = &self.opened else {
            return ui::empty(strings::pick_file(), "", cx).into_any_element();
        };
        match &opened.content {
            Content::Error(error) => ui::empty(strings::could_not_read(), error.clone(), cx).into_any_element(),
            Content::Binary => ui::empty(opened.path.clone(), strings::binary_or_large(), cx).into_any_element(),
            Content::Image(image) => h_flex()
                .size_full()
                .items_center()
                .justify_center()
                .p_6()
                .bg(cx.theme().muted)
                .child(img(image.clone()).max_w_full().max_h_full().object_fit(ObjectFit::ScaleDown))
                .into_any_element(),
            Content::Text if self.preview && self.is_markdown() => {
                let root = self.store.read(cx).repo.root().to_path_buf();
                let base = root.join(opened.path.as_str());
                let folder = base.parent().map(Path::to_path_buf).unwrap_or_default();
                div()
                    .id("preview")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.preview_scroll)
                    .child(
                        div().max_w(px(860.)).mx_auto().px_6().py_5().child(
                            TextView::markdown("markdown", opened.text.clone())
                                .selectable(true)
                                .image_source(move |uri| local_image(uri.as_ref(), &folder, &root)),
                        ),
                    )
                    .vertical_scrollbar(&self.preview_scroll)
                    .into_any_element()
            }
            Content::Text => Editor::new(&self.editor)
                .readonly(true)
                .bordered(false)
                .appearance(false)
                .size_full()
                .text_size(px(Config::settings(cx).code_size))
                .into_any_element(),
        }
    }
}

/// Une image du document : seulement celles du dépôt, jamais celles d'un site.
fn local_image(uri: &str, folder: &Path, root: &Path) -> ImageSource {
    let clean = uri.split(['?', '#']).next().unwrap_or(uri);
    let path = match clean.strip_prefix('/') {
        Some(rest) => root.join(rest),
        None => folder.join(clean),
    };
    let inside = path.canonicalize().ok().filter(|path| root.canonicalize().is_ok_and(|root| path.starts_with(root)));
    inside.unwrap_or_else(|| root.join(".git/absent")).into()
}

fn image_format(path: &str) -> Option<ImageFormat> {
    Some(match Path::new(path).extension()?.to_str()?.to_lowercase().as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::Webp,
        "gif" => ImageFormat::Gif,
        "svg" => ImageFormat::Svg,
        "bmp" => ImageFormat::Bmp,
        "tif" | "tiff" => ImageFormat::Tiff,
        "ico" => ImageFormat::Ico,
        _ => return None,
    })
}

/// Transforme une liste triée de chemins en arbre, dossiers d'abord.
fn build_tree(files: &[&str], depth: usize, open: &dyn Fn(&str) -> bool) -> Vec<TreeItem> {
    let (mut folders, mut leaves) = (vec![], vec![]);
    let mut ix = 0;
    while ix < files.len() {
        let rest = &files[ix][depth..];
        let Some(slash) = rest.find('/') else {
            leaves.push(TreeItem::new(files[ix].to_owned(), rest.to_owned()));
            ix += 1;
            continue;
        };
        let prefix = &files[ix][..depth + slash + 1];
        let count = files[ix..].iter().take_while(|path| path.starts_with(prefix)).count();
        let id = prefix.trim_end_matches('/');
        folders.push(
            TreeItem::new(id.to_owned(), rest[..slash].to_owned())
                .folder(true)
                .expanded(open(id))
                .children(build_tree(&files[ix..ix + count], prefix.len(), open)),
        );
        ix += count;
    }
    folders.extend(leaves);
    folders
}

/// Répond à ⌘-survol et ⌘-clic dans l'éditeur.
struct Definitions(WeakEntity<FilesView>);

impl DefinitionProvider for Definitions {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<Vec<lsp_types::LocationLink>>> {
        let Some(view) = self.0.upgrade() else { return Task::ready(Ok(vec![])) };
        let position = text.offset_to_position(offset);
        let task = {
            let view = view.read(cx);
            let Some(opened) = &view.opened else { return Task::ready(Ok(vec![])) };
            let (path, text) = (opened.path.clone(), opened.text.clone());
            view.store.read(cx).definition(&path, position.line, position.character, Some(text), cx)
        };
        cx.spawn(async move |_| {
            let found = task.await.map_err(anyhow::Error::msg)?;
            Ok(found
                .into_iter()
                .filter_map(|location| {
                    let start = Position::new(location.line, location.column);
                    let range = lsp_types::Range { start, end: start };
                    Some(lsp_types::LocationLink {
                        origin_selection_range: None,
                        target_uri: lsp::uri(&location.path).parse().ok()?,
                        target_range: range,
                        target_selection_range: range,
                    })
                })
                .collect())
        })
    }
}

impl Render for FilesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.clone();
        let list = tree(&self.tree, |_, entry, selected, _, cx| {
            let item = entry.item();
            let name = match (entry.is_folder(), entry.is_expanded()) {
                (true, true) => "folder-open",
                (true, false) => "folder",
                _ => "file",
            };
            ListItem::new(item.id.clone())
                .h(px(26.))
                .w_full()
                .text_sm()
                .pl(px(8. + 14. * entry.depth() as f32))
                .selected(selected)
                .child(
                    h_flex()
                        .gap_1p5()
                        .child(ui::icon(name).xsmall().flex_none().text_color(cx.theme().muted_foreground))
                        .child(div().truncate().child(item.label.clone())),
                )
        })
        .context_menu(move |_, entry, menu, _, _| {
            let (path, store) = (entry.item().id.clone(), store.clone());
            let copied = path.clone();
            menu.item(
                PopupMenuItem::new(strings::copy_path())
                    .on_click(move |_, window, cx| ui::copy(copied.to_string(), window, cx)),
            )
            .item(PopupMenuItem::new(strings::reveal()).on_click(move |_, _, cx| {
                let full = store.read(cx).repo.root().join(path.as_str());
                cx.reveal_path(&full);
            }))
        });
        h_resizable("files")
            .child(
                resizable_panel().size(px(290.)).size_range(px(190.)..px(560.)).child(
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
                        .child(div().flex_1().min_h_0().py_1().child(list)),
                ),
            )
            .child(
                resizable_panel().child(
                    v_flex()
                        .size_full()
                        .min_w_0()
                        .child(self.render_header(cx))
                        .child(div().flex_1().min_h_0().child(self.render_content(cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{build_tree, local_image};
    use gpui_kit::{ImageSource, Resource};

    #[test]
    fn the_tree_puts_folders_first() {
        let files = ["Cargo.toml", "a.rs", "src/git/mod.rs", "src/main.rs", "z/y.rs"];
        let items = build_tree(&files, 0, &|id| id == "src");
        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["src", "z", "Cargo.toml", "a.rs"]);
        assert!(items[0].is_expanded() && !items[1].is_expanded());
        assert_eq!(items[0].children[0].id, "src/git");
        assert_eq!(items[0].children[1].label, "main.rs");
    }

    #[test]
    fn images_never_come_from_outside_the_repository() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("depot");
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("docs/a.png"), "x").unwrap();
        std::fs::write(dir.path().join("secret.png"), "x").unwrap();
        let source = |uri: &str| match local_image(uri, &root.join("docs"), &root) {
            ImageSource::Resource(Resource::Path(path)) => path.to_path_buf(),
            _ => panic!("une ressource locale est attendue"),
        };
        assert!(source("a.png?raw=true").ends_with("docs/a.png"));
        assert!(source("/docs/a.png").ends_with("docs/a.png"));
        assert!(source("../../secret.png").ends_with("absent"));
        assert!(source("https://example.com/a.png").ends_with("absent"));
    }
}
