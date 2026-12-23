extern crate gpui_kit as gpui;

mod changes;
mod chat;
mod claude;
mod config;
mod dialogs;
mod env;
mod files;
mod git;
mod graph_view;
mod history;
mod lsp;
mod settings;
mod store;
mod strings;
mod terminal;
mod ui;
mod workspace;

use std::path::PathBuf;

use gpui_kit::{component::TitleBar, *};

use config::Config;
use workspace::Workspace;

fn main() {
    let argument = std::env::args_os().nth(1).map(PathBuf::from).and_then(|path| std::path::absolute(path).ok());
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        let config = Config::load();
        let path = argument.or_else(|| config.open.clone());
        cx.set_global(config);
        settings::apply(None, cx);
        workspace::init(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1440.), px(900.)), cx)),
            window_min_size: Some(size(px(820.), px(480.))),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Workspace::new(path, window, cx)))
            .detach_and_log_err(cx);
        cx.activate(true);
    });
}
