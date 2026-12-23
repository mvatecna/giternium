//! Les petites pièces communes à toutes les vues.

use gpui_kit::{
    component::{
        ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        diff::DiffFileStatus,
        h_flex,
        notification::Notification,
        spinner::Spinner,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    git::log::{Ref, RefKind},
    strings,
};

/// Une icône Lucide, par son nom.
pub fn icon(name: &str) -> Icon {
    let path = format!("icons/{name}.svg");
    // Une icône absente ne laisse qu'un trou à l'écran : autant le savoir en développant.
    debug_assert!(
        gpui_kit::assets::AllAssets.load(&path).is_ok_and(|asset| asset.is_some()),
        "icône inconnue : {name}"
    );
    Icon::empty().path(path)
}

/// Un bouton de barre d'outils : une icône, un nom au survol.
pub fn tool(id: impl Into<ElementId>, name: &str, tip: impl Into<SharedString>) -> Button {
    let tip = tip.into();
    Button::new(id).ghost().small().icon(icon(name)).tooltip(tip.clone()).accessibility_label(tip)
}

pub fn empty(title: impl Into<SharedString>, hint: impl Into<SharedString>, cx: &App) -> Div {
    let hint = hint.into();
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_1()
        .p_6()
        .text_center()
        .text_sm()
        .child(div().font_weight(FontWeight::MEDIUM).child(title.into()))
        .when(!hint.is_empty(), |this| {
            this.child(div().max_w(px(360.)).text_color(cx.theme().muted_foreground).child(hint))
        })
}

pub fn loading(cx: &App) -> Div {
    h_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(Spinner::new().small())
        .child(strings::loading())
}

/// La lettre et la couleur d'un état de fichier, comme dans `git status`.
pub fn status(status: DiffFileStatus, cx: &App) -> (&'static str, Hsla) {
    let theme = cx.theme();
    match status {
        DiffFileStatus::Added => ("A", theme.green),
        DiffFileStatus::Deleted => ("D", theme.red),
        DiffFileStatus::Renamed => ("R", theme.blue),
        DiffFileStatus::Copied => ("C", theme.blue),
        DiffFileStatus::Conflicted => ("U", theme.danger),
        _ => ("M", theme.yellow),
    }
}

/// Le nom d'un fichier, puis son dossier en retrait.
pub fn file_name(path: &str, cx: &App) -> Div {
    let (directory, name) = path.rsplit_once('/').unwrap_or(("", path));
    h_flex()
        .flex_1()
        .min_w_0()
        .gap_1p5()
        .child(div().flex_none().max_w_full().truncate().child(SharedString::from(name.to_owned())))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(SharedString::from(directory.to_owned())),
        )
}

pub fn counts(added: usize, deleted: usize, cx: &App) -> Div {
    h_flex()
        .flex_none()
        .gap_1()
        .text_xs()
        .when(added > 0, |this| this.child(div().text_color(cx.theme().green).child(format!("+{added}"))))
        .when(deleted > 0, |this| this.child(div().text_color(cx.theme().red).child(format!("−{deleted}"))))
}

pub fn copy(text: impl Into<String>, window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
    window.push_notification(Notification::success(strings::copied()), cx);
}

/// L'étiquette d'une branche, d'un tag ou d'un stash.
pub fn ref_label(reference: &Ref, color: Hsla, cx: &App) -> Div {
    let current = matches!(reference.kind, RefKind::Branch { current: true } | RefKind::Head);
    let name = match reference.kind {
        RefKind::Branch { .. } | RefKind::Remote => "git-branch",
        RefKind::Tag => "tag",
        RefKind::Stash => "archive",
        RefKind::Head => "circle-dot",
    };
    h_flex()
        .flex_none()
        .max_w(px(220.))
        .h(px(18.))
        .px_1p5()
        .gap_1()
        .rounded(px(4.))
        .border_1()
        .border_color(color.opacity(if current { 1. } else { 0.45 }))
        .bg(color.opacity(if current { 0.28 } else { 0.12 }))
        .text_xs()
        .text_color(cx.theme().foreground)
        .when(current, |this| this.font_weight(FontWeight::SEMIBOLD))
        .child(icon(name).size(px(11.)).flex_none())
        .child(div().min_w_0().truncate().child(SharedString::from(reference.name.clone())))
}

/// Un titre écrit par Claude, sans les accents graves du Markdown.
pub fn plain(title: &str) -> SharedString {
    title.replace('`', "").into()
}

/// L'importance d'une remarque, de P0 (bloquant) à P3 (mineur).
pub fn priority(level: u8, cx: &App) -> Div {
    let theme = cx.theme();
    let color = match level {
        0 | 1 => theme.red,
        2 => theme.yellow,
        _ => theme.blue,
    };
    div().flex_none().px_1().rounded(px(3.)).text_xs().bg(color.opacity(0.2)).child(format!("P{level}"))
}

/// La couleur d'une voie du graphe.
pub fn lane_color(color: usize, cx: &App) -> Hsla {
    let theme = cx.theme();
    [theme.blue, theme.magenta, theme.green, theme.yellow, theme.cyan, theme.red][color % 6]
}

/// La ligne d'en-tête d'un panneau.
pub fn header(cx: &App) -> Div {
    h_flex().h(px(38.)).flex_none().px_2().gap_1().border_b_1().border_color(cx.theme().border)
}
