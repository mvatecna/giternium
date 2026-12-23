//! Un terminal dans le dossier du dépôt : le shell de l'utilisateur, dessiné ici.

use std::{borrow::Cow, collections::HashMap, path::PathBuf, sync::Arc};

use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    event_loop::{EventLoop, EventLoopSender, Msg},
    grid::{Dimensions, Scroll},
    index::{Column, Point as Cell, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{Config as TermConfig, Term, TermMode, cell::Flags, viewport_to_point},
    tty,
    vte::ansi::{Color, CursorShape, NamedColor, Rgb},
};
use gpui_kit::{
    component::{ActiveTheme as _, Sizable as _, button::Button, h_flex, v_flex},
    *,
};

use crate::{config::Config, strings, ui};

const PADDING: f32 = 8.;

#[derive(Clone)]
struct Listener(smol::channel::Sender<Event>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.0.try_send(event);
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Shape {
    columns: usize,
    lines: usize,
    cell: Size<Pixels>,
}

impl Dimensions for Shape {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

impl Shape {
    fn window(&self) -> WindowSize {
        WindowSize {
            num_lines: self.lines as u16,
            num_cols: self.columns as u16,
            cell_width: f32::from(self.cell.width) as u16,
            cell_height: f32::from(self.cell.height) as u16,
        }
    }
}

struct Shell {
    term: Arc<FairMutex<Term<Listener>>>,
    sender: EventLoopSender,
    _events: Task<()>,
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Shutdown);
    }
}

pub struct TerminalPanel {
    root: PathBuf,
    shell: Option<Shell>,
    error: Option<SharedString>,
    shape: Shape,
    /// Où le texte a été dessiné, pour traduire la souris en cases.
    origin: Point<Pixels>,
    focus: FocusHandle,
    /// Texte en cours de composition (accents, langues asiatiques).
    marked: Option<String>,
    wheel: f32,
}

impl TerminalPanel {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            root,
            shell: None,
            error: None,
            shape: Shape { columns: 100, lines: 12, cell: size(px(8.), px(17.)) },
            origin: Point::default(),
            focus: cx.focus_handle(),
            marked: None,
            wheel: 0.,
        };
        this.start(cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let env = [
            ("TERM", "xterm-256color"),
            ("COLORTERM", "truecolor"),
            ("TERM_PROGRAM", "Giternium"),
        ];
        let options = tty::Options {
            working_directory: Some(self.root.clone()),
            env: env.into_iter().map(|(name, value)| (name.to_owned(), value.to_owned())).collect::<HashMap<_, _>>(),
            ..Default::default()
        };
        let (sender, events) = smol::channel::unbounded();
        let listener = Listener(sender);
        let term = Arc::new(FairMutex::new(Term::new(TermConfig::default(), &self.shape, listener.clone())));
        let started = tty::new(&options, self.shape.window(), 0)
            .and_then(|pty| EventLoop::new(term.clone(), listener, pty, false, false));
        let event_loop = match started {
            Ok(event_loop) => event_loop,
            Err(error) => {
                self.error = Some(error.to_string().into());
                return;
            }
        };
        let sender = event_loop.channel();
        event_loop.spawn();
        let task = cx.spawn(async move |this, cx| {
            while let Ok(first) = events.recv().await {
                // Une sortie abondante arrive par rafales : un seul rendu par rafale.
                let mut batch = vec![first];
                while let Ok(event) = events.try_recv() {
                    batch.push(event);
                }
                let open = this.update(cx, |this, cx| {
                    for event in batch {
                        this.on_event(event, cx);
                    }
                    cx.notify();
                });
                if open.is_err() {
                    return;
                }
                cx.background_executor().timer(std::time::Duration::from_millis(8)).await;
            }
        });
        self.error = None;
        self.shell = Some(Shell { term, sender, _events: task });
        cx.notify();
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::PtyWrite(text) => self.write(text.into_bytes()),
            // Un programme peut copier, mais jamais lire le presse-papiers.
            Event::ClipboardStore(_, text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Event::ColorRequest(index, reply) => {
                let theme = cx.theme();
                let color = match index {
                    257 => theme.background,
                    _ => theme.foreground,
                };
                let color = color.to_rgb();
                let byte = |value: f32| (value * 255.).round() as u8;
                self.write(reply(Rgb { r: byte(color.r), g: byte(color.g), b: byte(color.b) }).into_bytes());
            }
            Event::TextAreaSizeRequest(reply) => self.write(reply(self.shape.window()).into_bytes()),
            Event::Exit | Event::ChildExit(_) => self.shell = None,
            _ => {}
        }
    }

    fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        if let Some(shell) = &self.shell {
            let _ = shell.sender.send(Msg::Input(bytes.into()));
        }
    }

    /// Une frappe : on revient en bas et la sélection s'efface, comme partout.
    fn typed(&self, bytes: Vec<u8>) {
        if let Some(shell) = &self.shell {
            let mut term = shell.term.lock();
            term.scroll_display(Scroll::Bottom);
            term.selection = None;
        }
        self.write(bytes);
    }

    fn mode(&self) -> TermMode {
        self.shell.as_ref().map_or(TermMode::empty(), |shell| *shell.term.lock().mode())
    }

    fn paste_text(&self, text: &str) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.mode().contains(TermMode::BRACKETED_PASTE) {
            // Sans l'échappement, un texte collé ne peut pas sortir du mode collage.
            self.typed(format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes());
        } else {
            self.typed(text.into_bytes());
        }
    }

    fn resize(&mut self, shape: Shape) {
        if shape == self.shape {
            return;
        }
        self.shape = shape;
        if let Some(shell) = &self.shell {
            shell.term.lock().resize(shape);
            let _ = shell.sender.send(Msg::Resize(shape.window()));
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.platform {
            match key.key.as_str() {
                "c" => {
                    let text = self.shell.as_ref().and_then(|shell| shell.term.lock().selection_to_string());
                    if let Some(text) = text.filter(|text| !text.is_empty()) {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                    }
                }
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        self.paste_text(&text);
                    }
                }
                "k" => {
                    if let Some(shell) = &self.shell {
                        shell.term.lock().grid_mut().clear_history();
                    }
                    self.write(b"\x0c".as_slice());
                }
                _ => return,
            }
            cx.stop_propagation();
            return cx.notify();
        }
        if self.marked.is_some() {
            return;
        }
        if let Some(bytes) = key_bytes(key, self.mode()) {
            self.typed(bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn cell_at(&self, position: Point<Pixels>, offset: usize) -> (Cell, Side) {
        let local = position - self.origin;
        let x = (local.x / self.shape.cell.width).max(0.);
        let column = (x as usize).min(self.shape.columns - 1);
        let line = ((local.y / self.shape.cell.height).max(0.) as usize).min(self.shape.lines - 1);
        let side = if x.fract() < 0.5 { Side::Left } else { Side::Right };
        (viewport_to_point(offset, Cell::new(line, Column(column))), side)
    }

    /// Signale la souris au programme s'il l'a demandé. Maj la garde pour nous.
    fn report_mouse(&self, button: u8, pressed: bool, position: Point<Pixels>, modifiers: Modifiers) -> bool {
        let mode = self.mode();
        if modifiers.shift || !mode.intersects(TermMode::MOUSE_MODE) || !mode.contains(TermMode::SGR_MOUSE) {
            return false;
        }
        let (cell, _) = self.cell_at(position, 0);
        let end = if pressed { 'M' } else { 'm' };
        self.write(format!("\x1b[<{button};{};{}{end}", cell.column.0 + 1, cell.line.0 + 1).into_bytes());
        true
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        if self.report_mouse(0, true, event.position, event.modifiers) {
            return;
        }
        let Some(shell) = &self.shell else { return };
        let mut term = shell.term.lock();
        let (cell, side) = self.cell_at(event.position, term.grid().display_offset());
        let kind = match event.click_count {
            1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        term.selection = Some(Selection::new(kind, cell, side));
        drop(term);
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some(shell) = &self.shell else { return };
        let mut term = shell.term.lock();
        let (cell, side) = self.cell_at(event.position, term.grid().display_offset());
        if let Some(selection) = &mut term.selection {
            selection.update(cell, side);
            cx.notify();
        }
    }

    fn on_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.wheel += event.delta.pixel_delta(self.shape.cell.height).y / self.shape.cell.height;
        let lines = self.wheel.trunc() as i32;
        self.wheel -= lines as f32;
        if lines == 0 {
            return;
        }
        let mode = self.mode();
        let button = if lines > 0 { 64 } else { 65 };
        if mode.intersects(TermMode::MOUSE_MODE) && !event.modifiers.shift {
            for _ in 0..lines.unsigned_abs() {
                self.report_mouse(button, true, event.position, event.modifiers);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let arrow: &[u8] = if lines > 0 { b"\x1bOA" } else { b"\x1bOB" };
            self.write(arrow.repeat(lines.unsigned_abs() as usize));
        } else if let Some(shell) = &self.shell {
            shell.term.lock().scroll_display(Scroll::Delta(lines));
        }
        cx.notify();
    }

    fn cursor_bounds(&self) -> Option<Bounds<Pixels>> {
        let shell = self.shell.as_ref()?;
        let term = shell.term.lock();
        let cursor = term.renderable_content().cursor.point;
        let line = cursor.line.0 + term.grid().display_offset() as i32;
        let cell = self.shape.cell;
        Some(Bounds::new(self.origin + point(cell.width * cursor.column.0 as f32, cell.height * line as f32), cell))
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, font: Font, font_size: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let text = window.text_system().clone();
        let width = text.ch_advance(text.resolve_font(&font), font_size).unwrap_or(px(8.));
        let cell = size(width, (font_size * 1.4).round());
        let inner = bounds.size - size(px(PADDING * 2.), px(PADDING));
        self.origin = bounds.origin + point(px(PADDING), px(PADDING / 2.));
        self.resize(Shape {
            columns: ((inner.width / cell.width) as usize).max(4),
            lines: ((inner.height / cell.height) as usize).max(2),
            cell,
        });
        let Some(shell) = &self.shell else { return };
        let focused = self.focus.is_focused(window);
        let palette = Palette::new(cx);
        let origin = self.origin;
        let at = |line: i32, column: usize| origin + point(cell.width * column as f32, cell.height * line as f32);

        // On copie ce qu'il faut puis on rend le terminal au shell, qui écrit sans cesse.
        let mut runs: Vec<(i32, usize, usize, String, TextRun)> = vec![];
        let mut quads = vec![];
        let cursor;
        {
            let term = shell.term.lock();
            let content = term.renderable_content();
            let offset = content.display_offset as i32;
            let selection = content.selection;
            let shape = content.cursor.shape;
            cursor = (shape != CursorShape::Hidden && content.mode.contains(TermMode::SHOW_CURSOR))
                .then(|| (content.cursor.point.line.0 + offset, content.cursor.point.column.0, shape));
            for item in content.display_iter {
                let (line, column) = (item.point.line.0 + offset, item.point.column.0);
                let flags = item.flags;
                if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                let (mut foreground, mut background) = (item.fg, item.bg);
                if flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut foreground, &mut background);
                }
                let wide = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
                let selected = selection.is_some_and(|range| range.contains(item.point));
                let fill = if selected {
                    Some(palette.selection)
                } else if background == Color::Named(NamedColor::Background) {
                    None
                } else {
                    Some(palette.color(background))
                };
                if let Some(color) = fill {
                    match quads.last_mut() {
                        Some((l, start, count, last)) if *l == line && *start + *count == column && *last == color => {
                            *count += wide
                        }
                        _ => quads.push((line, column, wide, color)),
                    }
                }
                if item.c == ' ' && !flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) || flags.contains(Flags::HIDDEN) {
                    continue;
                }
                let mut color = palette.color(foreground);
                if flags.contains(Flags::DIM) {
                    color.a *= 0.6;
                }
                let mut style = font.clone();
                if flags.contains(Flags::BOLD) {
                    style.weight = FontWeight::BOLD;
                }
                if flags.contains(Flags::ITALIC) {
                    style.style = FontStyle::Italic;
                }
                let run = TextRun {
                    len: item.c.len_utf8(),
                    font: style,
                    color,
                    background_color: None,
                    underline: flags
                        .intersects(Flags::ALL_UNDERLINES)
                        .then(|| UnderlineStyle { thickness: px(1.), color: Some(color), wavy: false }),
                    strikethrough: flags
                        .contains(Flags::STRIKEOUT)
                        .then(|| StrikethroughStyle { thickness: px(1.), color: Some(color) }),
                };
                match runs.last_mut() {
                    // Des caractères voisins du même style se dessinent d'un seul tenant.
                    Some((l, start, count, string, last))
                        if wide == 1
                            && *l == line
                            && *start + *count == column
                            && item.c.is_ascii()
                            && last.font == run.font
                            && last.color == run.color
                            && last.underline == run.underline
                            && last.strikethrough == run.strikethrough
                            && string.is_ascii() =>
                    {
                        string.push(item.c);
                        last.len += run.len;
                        *count += 1;
                    }
                    _ => {
                        let mut string = String::from(item.c);
                        string.extend(item.zerowidth().into_iter().flatten());
                        let run = TextRun { len: string.len(), ..run };
                        runs.push((line, column, wide, string, run));
                    }
                }
            }
        }

        window.with_content_mask(Some(ContentMask { bounds, ..Default::default() }), |window| {
            for (line, column, count, color) in quads {
                let area = Bounds::new(at(line, column), size(cell.width * count as f32, cell.height));
                window.paint_quad(fill(area, color));
            }
            if let Some((line, column, shape)) = cursor {
                let area = Bounds::new(at(line, column), cell);
                let area = match shape {
                    CursorShape::Beam => Bounds::new(area.origin, size(px(2.), cell.height)),
                    CursorShape::Underline => {
                        Bounds::new(area.origin + point(px(0.), cell.height - px(2.)), size(cell.width, px(2.)))
                    }
                    _ => area,
                };
                if focused {
                    window.paint_quad(fill(area, palette.foreground.opacity(0.45)));
                } else {
                    window.paint_quad(outline(area, palette.foreground.opacity(0.45), BorderStyle::Solid));
                }
            }
            for (line, column, _, string, run) in runs {
                let force = string.is_ascii().then_some(cell.width);
                let shaped = text.shape_line(string.into(), font_size, &[run], force);
                let _ = shaped.paint(at(line, column), cell.height, TextAlign::Left, None, window, cx);
            }
            if let (Some(marked), Some((line, column, _))) = (&self.marked, cursor) {
                let run = TextRun {
                    len: marked.len(),
                    font: font.clone(),
                    color: palette.foreground,
                    background_color: None,
                    underline: Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false }),
                    strikethrough: None,
                };
                let shaped = text.shape_line(marked.clone().into(), font_size, &[run], None);
                let _ = shaped.paint(at(line, column), cell.height, TextAlign::Left, None, window, cx);
            }
        });
    }
}

/// Les couleurs du thème, pour que le terminal suive le clair et le sombre.
struct Palette {
    foreground: Hsla,
    background: Hsla,
    selection: Hsla,
    named: [Hsla; 8],
}

impl Palette {
    fn new(cx: &App) -> Self {
        let theme = cx.theme();
        Self {
            foreground: theme.foreground,
            background: theme.background,
            selection: theme.selection,
            named: [
                theme.muted_foreground, theme.red, theme.green, theme.yellow, theme.blue, theme.magenta, theme.cyan,
                theme.foreground,
            ],
        }
    }

    fn color(&self, color: Color) -> Hsla {
        match color {
            Color::Spec(color) => rgb8(color.r, color.g, color.b),
            Color::Indexed(index) => self.indexed(index),
            Color::Named(name) => match name {
                NamedColor::Background => self.background,
                NamedColor::DimForeground => self.foreground.opacity(0.6),
                name if (name as usize) < 16 => self.indexed(name as u8),
                name if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&(name as usize)) => {
                    self.named[name as usize - NamedColor::DimBlack as usize].opacity(0.6)
                }
                _ => self.foreground,
            },
        }
    }

    fn indexed(&self, index: u8) -> Hsla {
        match index {
            0..16 => self.named[index as usize % 8],
            16..232 => {
                let index = index - 16;
                let level = |value: u8| if value == 0 { 0 } else { 55 + value * 40 };
                rgb8(level(index / 36), level(index / 6 % 6), level(index % 6))
            }
            232.. => {
                let level = 8 + (index - 232) * 10;
                rgb8(level, level, level)
            }
        }
    }
}

fn rgb8(r: u8, g: u8, b: u8) -> Hsla {
    rgb(u32::from_be_bytes([0, r, g, b])).into()
}

/// Ce qu'une touche envoie au shell ; `None` : du texte, que macOS compose.
fn key_bytes(key: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let Modifiers { control, alt, shift, .. } = key.modifiers;
    let modifier = 1 + shift as u8 + 2 * alt as u8 + 4 * control as u8;
    let csi = |letter: char| {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{letter}")
        } else if mode.contains(TermMode::APP_CURSOR) {
            format!("\x1bO{letter}")
        } else {
            format!("\x1b[{letter}")
        }
    };
    let tilde = |number: u8| if modifier > 1 { format!("\x1b[{number};{modifier}~") } else { format!("\x1b[{number}~") };
    let text = match key.key.as_str() {
        "enter" if shift || alt => "\x1b\r".into(),
        "enter" => "\r".into(),
        "tab" if shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "escape" => "\x1b".into(),
        "backspace" if alt => "\x1b\x7f".into(),
        "backspace" => "\x7f".into(),
        "left" if alt && !control && !shift => "\x1bb".into(),
        "right" if alt && !control && !shift => "\x1bf".into(),
        "up" => csi('A'),
        "down" => csi('B'),
        "right" => csi('C'),
        "left" => csi('D'),
        "home" => csi('H'),
        "end" => csi('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => "\x1bOP".into(),
        "f2" => "\x1bOQ".into(),
        "f3" => "\x1bOR".into(),
        "f4" => "\x1bOS".into(),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "space" if control => "\0".into(),
        name if control && name.len() == 1 => {
            let byte = name.as_bytes()[0].to_ascii_uppercase();
            if !(b'@'..=b'_').contains(&byte) {
                return None;
            }
            let mut bytes = vec![byte & 0x1f];
            if alt {
                bytes.insert(0, 0x1b);
            }
            return Some(bytes);
        }
        _ => return None,
    };
    Some(text.into_bytes())
}

impl EntityInputHandler for TerminalPanel {
    fn paste(&mut self, item: ClipboardItem, _: &mut Window, _: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.paste_text(&text);
        }
    }

    fn text_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        self.marked.as_ref().map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if !text.is_empty() {
            self.typed(text.as_bytes().to_vec());
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<std::ops::Range<usize>>,
        text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!text.is_empty()).then(|| text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.cursor_bounds()
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Focusable for TerminalPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.shell.is_none() {
            let text = self.error.clone().unwrap_or_else(|| strings::terminal_ended().into());
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_3()
                .text_sm()
                .child(text)
                .child(h_flex().child(
                    Button::new("restart").small().label(strings::restart()).icon(ui::icon("refresh-cw")).on_click(
                        cx.listener(|this, _, window, cx| {
                            this.start(cx);
                            this.focus(window, cx);
                        }),
                    ),
                ))
                .into_any_element();
        }
        let mut family = font(cx.theme().mono_font_family.clone());
        family.features = FontFeatures::disable_ligatures();
        let font_size = px(Config::settings(cx).code_size);
        let (view, focus) = (cx.entity(), self.focus.clone());
        div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .bg(cx.theme().background)
            .cursor_text()
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, _| {
                    this.report_mouse(0, false, event.position, event.modifiers);
                }),
            )
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll(cx.listener(Self::on_wheel))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
                        view.update(cx, |this, cx| this.paint(bounds, family, font_size, window, cx));
                    },
                )
                .size_full(),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::key_bytes;
    use alacritty_terminal::term::TermMode;
    use gpui_kit::Keystroke;

    #[test]
    fn keys_become_terminal_sequences() {
        let bytes = |key: &'static str, mode| key_bytes(&Keystroke::parse(key).unwrap(), mode);
        let plain = TermMode::empty();
        for (key, expected) in [
            ("enter", "\r"),
            ("ctrl-c", "\x03"),
            ("ctrl-space", "\0"),
            ("up", "\x1b[A"),
            ("shift-right", "\x1b[1;2C"),
            ("alt-left", "\x1bb"),
            ("shift-tab", "\x1b[Z"),
            ("backspace", "\x7f"),
            ("delete", "\x1b[3~"),
            ("f5", "\x1b[15~"),
        ] {
            assert_eq!(bytes(key, plain).as_deref(), Some(expected.as_bytes()), "{key}");
        }
        assert_eq!(bytes("up", TermMode::APP_CURSOR).unwrap(), b"\x1bOA");
        // Le texte passe par macOS, qui compose les accents.
        assert_eq!(bytes("a", plain), None);
        assert_eq!(bytes("alt-l", plain), None);
    }
}
