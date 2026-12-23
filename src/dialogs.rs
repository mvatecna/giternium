//! Les boîtes de dialogue : créer une branche ou un tag, publier.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        command::{Command, CommandGroup, CommandItem, CommandState},
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        notification::Notification,
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

use crate::{
    claude,
    config::Config,
    git::ops::{self, Pull},
    store::Store,
    strings, ui,
};

/// Donne le clavier au champ une seule fois : la boîte se redessine souvent.
/// Après l'ouverture, car la boîte prend d'abord le clavier pour elle.
fn focus_once(done: &Cell<bool>, handle: FocusHandle, window: &mut Window, cx: &mut App) {
    if !done.replace(true) {
        window.defer(cx, move |window, cx| handle.focus(window, cx));
    }
}

pub fn create_branch(store: Entity<Store>, start: String, window: &mut Window, cx: &mut App) {
    let name = cx.new(|cx| InputState::new(window, cx).placeholder(strings::branch_name()));
    let switch = Rc::new(Cell::new(true));
    let submit: Rc<dyn Fn(&mut App) -> bool> = Rc::new({
        let (name, switch) = (name.clone(), switch.clone());
        move |cx| {
            let branch = name.read(cx).value().trim().to_owned();
            if branch.is_empty() {
                return false;
            }
            let (start, switch) = (start.clone(), switch.get());
            store.update(cx, |store, cx| {
                store.run(
                    strings::create_branch(),
                    move |repo| ops::create_branch(repo, &branch, &start, switch).map(|()| strings::branch_created().into()),
                    |_, _, _| {},
                    cx,
                )
            });
            true
        }
    });
    submit_on_enter(&name, submit.clone(), window, cx);
    let focused = Cell::new(false);
    window.open_dialog(cx, move |dialog, window, cx| {
        focus_once(&focused, name.focus_handle(cx), window, cx);
        let (switch, submit) = (switch.clone(), submit.clone());
        dialog
            .title(strings::create_branch())
            .w(px(420.))
            .child(
                v_flex().gap_3().child(Input::new(&name)).child(
                    Checkbox::new("switch-after").checked(switch.get()).label(strings::switch_after()).on_click(
                        move |checked: &bool, window, _| {
                            switch.set(*checked);
                            window.refresh();
                        },
                    ),
                ),
            )
            .footer(footer(strings::create_branch(), submit))
    });
}

pub fn create_tag(store: Entity<Store>, hash: String, window: &mut Window, cx: &mut App) {
    let name = cx.new(|cx| InputState::new(window, cx).placeholder(strings::tag_name()));
    let message = cx.new(|cx| InputState::new(window, cx).placeholder(strings::tag_message()));
    let submit: Rc<dyn Fn(&mut App) -> bool> = Rc::new({
        let (name, message) = (name.clone(), message.clone());
        move |cx| {
            let tag = name.read(cx).value().trim().to_owned();
            if tag.is_empty() {
                return false;
            }
            let (hash, message) = (hash.clone(), message.read(cx).value().trim().to_owned());
            store.update(cx, |store, cx| {
                store.run(
                    strings::create_tag(),
                    move |repo| ops::create_tag(repo, &tag, &hash, &message).map(|()| strings::tag_created().into()),
                    |_, _, _| {},
                    cx,
                )
            });
            true
        }
    });
    submit_on_enter(&name, submit.clone(), window, cx);
    submit_on_enter(&message, submit.clone(), window, cx);
    let focused = Cell::new(false);
    window.open_dialog(cx, move |dialog, window, cx| {
        focus_once(&focused, name.focus_handle(cx), window, cx);
        dialog
            .title(strings::create_tag())
            .w(px(420.))
            .child(v_flex().gap_3().child(Input::new(&name)).child(Input::new(&message)))
            .footer(footer(strings::create_tag(), submit.clone()))
    });
}

fn submit_on_enter(input: &Entity<InputState>, submit: Rc<dyn Fn(&mut App) -> bool>, window: &mut Window, cx: &mut App) {
    window
        .subscribe(input, cx, move |_, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) && submit(cx) {
                window.close_dialog(cx);
            }
        })
        .detach();
}

fn footer(ok: &'static str, submit: Rc<dyn Fn(&mut App) -> bool>) -> impl IntoElement {
    h_flex()
        .w_full()
        .gap_2()
        .justify_end()
        .child(Button::new("cancel").label(strings::cancel()).on_click(|_, window, cx| window.close_dialog(cx)))
        .child(Button::new("ok").primary().label(ok).on_click(move |_, window, cx| {
            if submit(cx) {
                window.close_dialog(cx);
            }
        }))
}

/// Tout commiter puis pousser, avec un message écrit par Claude que l'on relit.
/// Sans rien à commiter, il ne reste qu'à pousser.
pub fn ship(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let head = store.read(cx).history.head.clone();
    if head.changed == 0 && head.ahead == 0 {
        window.push_notification(Notification::info(strings::nothing_to_ship()), cx);
        return;
    }
    let has_changes = head.changed > 0;
    let message = cx.new(|cx| TextareaState::new(window, cx).placeholder(strings::commit_message()));
    let writing = Rc::new(Cell::new(has_changes));
    if has_changes {
        let repo = store.read(cx).repo.clone();
        let model = Config::settings(cx).message_model.clone();
        let task = cx.background_spawn(async move { claude::commit_message(&repo, &model) });
        let (message, writing) = (message.downgrade(), writing.clone());
        window
            .spawn(cx, async move |cx| {
                let result = task.await;
                writing.set(false);
                let _ = cx.update(|window, cx| {
                    match result {
                        Ok(text) => {
                            let _ = message.update(cx, |input, cx| {
                                // Ne jamais écraser ce que l'utilisateur a déjà tapé.
                                if input.value().is_empty() {
                                    input.set_value(text, window, cx);
                                }
                            });
                        }
                        Err(error) if message.upgrade().is_some() => window
                            .push_notification(Notification::error(error).title(strings::generate_message()), cx),
                        Err(_) => {}
                    }
                    window.refresh();
                });
            })
            .detach();
    }
    let branch = head.branch.clone().unwrap_or_else(|| strings::detached().into());
    let summary = strings::ship_summary(head.changed, head.ahead, &branch);
    let focused = Cell::new(false);
    window.open_dialog(cx, move |dialog, window, cx| {
        focus_once(&focused, message.focus_handle(cx), window, cx);
        let submit: Rc<dyn Fn(&mut App) -> bool> = Rc::new({
            let (store, message) = (store.clone(), message.clone());
            move |cx| {
                let text = message.read(cx).value().to_string();
                if has_changes && text.trim().is_empty() {
                    return false;
                }
                store.update(cx, |store, cx| {
                    store.run(
                        strings::ship(),
                        move |repo| {
                            if has_changes {
                                ops::commit(repo, &text, None)?;
                            }
                            ops::push(repo).map(|_| strings::pushed().into())
                        },
                        |_, _, _| {},
                        cx,
                    )
                });
                true
            }
        });
        dialog
            .title(strings::ship_title())
            .w(px(540.))
            .child(
                v_flex()
                    .gap_3()
                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child(summary.clone()))
                    .when(has_changes, |this| {
                        this.child(Textarea::new(&message).h(px(150.))).when(writing.get(), |this| {
                            this.child(
                                h_flex()
                                    .gap_2()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(ui::icon("sparkles").xsmall())
                                    .child(strings::generating()),
                            )
                        })
                    }),
            )
            .footer(footer(strings::ship(), submit))
    });
}

/// Branches locales, distantes, puis pull requests, dans une seule liste.
struct Switcher {
    store: Entity<Store>,
    state: Entity<CommandState>,
    /// `None` : en cours de lecture.
    pulls: Option<Result<Vec<Pull>, String>>,
    _task: Task<()>,
}

pub fn switch_branch(store: Entity<Store>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let repo = store.read(cx).repo.clone();
        let task = cx.background_spawn(async move { ops::pulls(&repo) });
        Switcher {
            store,
            state: cx.new(|cx| CommandState::new(window, cx)),
            pulls: None,
            _task: cx.spawn(async move |this, cx| {
                let pulls = task.await;
                let _ = this.update(cx, |this: &mut Switcher, cx| {
                    this.pulls = Some(pulls);
                    cx.notify();
                });
            }),
        }
    });
    let focused = Cell::new(false);
    window.open_dialog(cx, move |dialog, window, cx| {
        focus_once(&focused, view.read(cx).state.focus_handle(cx), window, cx);
        dialog.close_button(false).w(px(560.)).p_0().child(view.clone())
    });
}

impl Render for Switcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let branches = self.store.read(cx).history.branches.clone();
        let (local, remote): (Vec<_>, Vec<_>) = branches.into_iter().partition(|branch| !branch.remote);
        let pulls = match &self.pulls {
            Some(Ok(pulls)) => pulls.clone(),
            _ => vec![],
        };
        let item = |branch: &crate::git::log::Branch| {
            CommandItem::new().label(branch.name.clone()).icon(ui::icon("git-branch")).checked(branch.current)
        };
        let status: Option<SharedString> = match &self.pulls {
            None => Some(strings::loading_pulls().into()),
            // Pas de `gh`, pas de compte ou pas de remote GitHub : on le dit sans bruit.
            Some(Err(error)) => Some(format!("gh : {}", error.lines().next().unwrap_or_default()).into()),
            Some(Ok(_)) => None,
        };
        let store = self.store.clone();
        let command = Command::new(&self.state)
            .bordered(false)
            .rounded(cx.theme().radius_lg)
            .placeholder(strings::search_branches())
            .max_h(px(420.))
            .group(CommandGroup::new().label(strings::pull_requests()).items(pulls.iter().map(|pull| {
                let draft = if pull.is_draft { format!(" · {}", strings::draft()) } else { String::new() };
                CommandItem::new()
                    .label(format!("#{} {}{draft}", pull.number, pull.title))
                    .icon(ui::icon("git-pull-request"))
                    .keywords([pull.head_ref_name.clone()])
            })))
            .group(CommandGroup::new().label(strings::local_branches()).items(local.iter().map(item)))
            .group(CommandGroup::new().label(strings::remote_branches()).items(remote.iter().map(item)))
            .on_confirm(move |path, window, cx| {
                window.close_dialog(cx);
                store.update(cx, |store, cx| match path.section {
                    0 => {
                        let Some(number) = pulls.get(path.row).map(|pull| pull.number) else { return };
                        store.run(
                            strings::switch_branch(),
                            move |repo| ops::checkout_pull(repo, number).map(|()| format!("PR #{number}")),
                            |_, _, _| {},
                            cx,
                        );
                    }
                    section => {
                        let list = if section == 1 { &local } else { &remote };
                        if let Some(branch) = list.get(path.row).filter(|branch| !branch.current) {
                            store.checkout(branch.name.clone(), branch.remote, cx);
                        }
                    }
                });
            });
        let create = self.store.clone();
        v_flex().w_full().child(command).child(
            h_flex()
                .px_3()
                .py_2()
                .gap_2()
                .border_t_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(div().flex_1().min_w_0().truncate().children(status))
                .child(
                    Button::new("new-branch")
                        .ghost()
                        .small()
                        .icon(ui::icon("git-branch-plus"))
                        .label(strings::create_branch())
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            create_branch(create.clone(), "HEAD".into(), window, cx);
                        }),
                ),
        )
    }
}
