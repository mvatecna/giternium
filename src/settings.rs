//! Les réglages : la langue, l'apparence, les diffs et Claude.

use std::rc::Rc;

use gpui_kit::{
    component::{
        ActiveTheme as _, Sizable as _, Theme, ThemeMode, WindowExt as _,
        button::Button,
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        switch::Switch,
        v_flex,
    },
    *,
};

use crate::{
    config::{Appearance, Config, Language, Settings},
    strings,
};

/// Applique la langue et l'apparence choisies à toute l'app.
pub fn apply(window: Option<&mut Window>, cx: &mut App) {
    let settings = Config::settings(cx).clone();
    strings::set_french(match settings.language {
        Language::Auto => strings::system_is_french(),
        language => language == Language::Fr,
    });
    gpui_kit::component::set_locale(if strings::is_french() { "fr" } else { "en" });
    match settings.appearance {
        Appearance::Auto => Theme::sync_system_appearance(window, cx),
        Appearance::Light => Theme::change(ThemeMode::Light, window, cx),
        Appearance::Dark => Theme::change(ThemeMode::Dark, window, cx),
    }
}

type Choice<T> = (T, SharedString);

fn choice<T: Clone + PartialEq + 'static>(
    id: &'static str,
    current: T,
    choices: Vec<Choice<T>>,
    set: fn(&mut Settings, T),
) -> impl IntoElement {
    let label = choices.iter().find(|(value, _)| *value == current).map(|(_, label)| label.clone()).unwrap_or_default();
    let choices = Rc::new(choices);
    Button::new(id).outline().small().label(label).dropdown_caret(true).dropdown_menu(move |mut menu, _, _| {
        for (value, label) in choices.iter() {
            let picked = value.clone();
            menu = menu.item(PopupMenuItem::new(label.clone()).checked(*value == current).on_click(
                move |_, window, cx| {
                    let picked = picked.clone();
                    Config::edit(cx, |config| set(&mut config.settings, picked));
                    apply(Some(window), cx);
                    crate::workspace::set_menus(cx);
                    window.refresh();
                },
            ));
        }
        menu
    })
}

fn toggle(id: &'static str, on: bool, set: fn(&mut Settings, bool)) -> impl IntoElement {
    Switch::new(id).checked(on).on_click(move |on: &bool, window, cx| {
        let on = *on;
        Config::edit(cx, |config| set(&mut config.settings, on));
        window.refresh();
    })
}

pub fn open(window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, |dialog, _, cx| {
        let settings = Config::settings(cx).clone();
        let row = |label: &'static str, control: AnyElement| {
            h_flex().h(px(34.)).gap_4().text_sm().child(div().flex_1().child(label)).child(control)
        };
        let models = |first: &'static str| -> Vec<Choice<String>> {
            [("", first), ("haiku", "Haiku"), ("sonnet", "Sonnet"), ("opus", "Opus")]
                .map(|(value, label)| (value.to_owned(), label.into()))
                .to_vec()
        };
        dialog.title(strings::settings()).w(px(500.)).child(
            v_flex()
                .child(row(
                    strings::language(),
                    choice(
                        "language",
                        settings.language,
                        vec![
                            (Language::Auto, strings::automatic().into()),
                            (Language::Fr, "Français".into()),
                            (Language::En, "English".into()),
                        ],
                        |settings, value| settings.language = value,
                    )
                    .into_any_element(),
                ))
                .child(row(
                    strings::appearance(),
                    choice(
                        "appearance",
                        settings.appearance,
                        vec![
                            (Appearance::Auto, strings::automatic().into()),
                            (Appearance::Light, strings::light().into()),
                            (Appearance::Dark, strings::dark().into()),
                        ],
                        |settings, value| settings.appearance = value,
                    )
                    .into_any_element(),
                ))
                .child(row(
                    strings::diff_layout(),
                    choice(
                        "diff-layout",
                        settings.split,
                        vec![(true, strings::side_by_side().into()), (false, strings::unified().into())],
                        |settings, value| settings.split = value,
                    )
                    .into_any_element(),
                ))
                .child(row(
                    strings::wrap_lines(),
                    toggle("wrap", settings.wrap, |settings, on| settings.wrap = on).into_any_element(),
                ))
                .child(row(
                    strings::code_size(),
                    choice(
                        "code-size",
                        settings.code_size,
                        (10..=18).map(|size| (size as f32, format!("{size} px").into())).collect(),
                        |settings, value| settings.code_size = value,
                    )
                    .into_any_element(),
                ))
                .child(row(
                    strings::auto_fetch(),
                    choice(
                        "auto-fetch",
                        settings.fetch_minutes,
                        [0, 5, 10, 30]
                            .map(|count| {
                                let label = if count == 0 { strings::never().to_owned() } else { strings::minutes(count) };
                                (count, label.into())
                            })
                            .to_vec(),
                        |settings, value| settings.fetch_minutes = value,
                    )
                    .into_any_element(),
                ))
                .child(div().my_2().h(px(1.)).bg(cx.theme().border))
                .child(row(
                    strings::chat_model(),
                    choice("chat-model", settings.chat_model, models(strings::default_model()), |settings, value| {
                        settings.chat_model = value
                    })
                    .into_any_element(),
                ))
                .child(row(
                    strings::message_model(),
                    choice("message-model", settings.message_model, models(strings::default_model()), |settings, value| {
                        settings.message_model = value
                    })
                    .into_any_element(),
                )),
        )
    });
}
