// SPDX-License-Identifier: MIT OR Apache-2.0

//! `topos_terminal::Terminal`을 `iced`로 그리고 마우스와 조합 입력을 연결합니다.

use std::cell::Cell;

use iced::advanced::{
    input_method::{InputMethod, Purpose},
    layout, mouse, renderer,
    widget::{tree, Tree, Widget},
    Clipboard, Layout, Shell,
};
use iced::widget::canvas::{Cache, Frame, Text};
use iced::{keyboard, Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, Vector};
use topos_terminal::input::{Modifiers, MouseAction, MouseButton};
use topos_terminal::{Cursor, CursorShape, Rgb, Terminal};

pub const D2CODING: iced::Font = iced::Font {
    family: iced::font::Family::Name("D2Coding"),
    ..iced::Font::DEFAULT
};

const ROW_HEIGHT: f32 = 20.0;
const CHAR_WIDTH: f32 = 10.0;
const TEXT_SIZE: f32 = ROW_HEIGHT * 0.95;

fn color(rgb: Rgb) -> Color {
    Color::from_rgb8(rgb.r, rgb.g, rgb.b)
}

pub fn modifiers(m: keyboard::Modifiers) -> Modifiers {
    Modifiers { shift: m.shift(), ctrl: m.control(), alt: m.alt() }
}

/// 세션마다 두는 화면 쪽 상태입니다.
#[derive(Default)]
pub struct TerminalUi {
    /// 조합 중인 글자입니다.
    preedit: String,
    cache: Cache,
    drawn_revision: Cell<Option<u64>>,
}

impl TerminalUi {
    pub fn set_preedit(&mut self, text: String) {
        self.preedit = text;
        self.cache.clear();
    }
}

/// 위젯에서 일어난 일입니다. 행과 열은 보이는 화면을 기준으로 합니다.
#[derive(Debug, Clone)]
pub enum TerminalAction {
    Resize { rows: usize, cols: usize },
    Wheel { up: bool, row: usize, col: usize, mods: Modifiers },
    /// 프로그램이 마우스를 직접 처리할 때 보냅니다.
    Mouse { action: MouseAction, row: usize, col: usize, mods: Modifiers },
    SelectStart { row: usize, col: usize, right_half: bool },
    SelectUpdate { row: usize, col: usize, right_half: bool },
    CopySelection,
}

pub struct TerminalView<'a, Message> {
    terminal: &'a Terminal,
    ui: &'a TerminalUi,
    on_action: fn(TerminalAction) -> Message,
}

impl<'a, Message> TerminalView<'a, Message> {
    pub fn new(terminal: &'a Terminal, ui: &'a TerminalUi, on_action: fn(TerminalAction) -> Message) -> Self {
        Self { terminal, ui, on_action }
    }

    fn draw_content(&self, frame: &mut Frame) {
        let background = self.terminal.palette().background;
        frame.fill_rectangle(Point::ORIGIN, frame.size(), color(background));

        for cell in self.terminal.cells() {
            let pos = Point::new(cell.col as f32 * CHAR_WIDTH, cell.row as f32 * ROW_HEIGHT);
            let width = cell.width as f32 * CHAR_WIDTH;
            let fg = if cell.selected { Color::WHITE } else { color(cell.fg) };
            if cell.selected {
                frame.fill_rectangle(pos, Size::new(width, ROW_HEIGHT), Color::from_rgb(0.3, 0.3, 0.6));
            } else if cell.bg != background {
                frame.fill_rectangle(pos, Size::new(width, ROW_HEIGHT), color(cell.bg));
            }
            if cell.c != ' ' {
                let mut font = D2CODING;
                if cell.bold {
                    font.weight = iced::font::Weight::Bold;
                }
                if cell.italic {
                    font.style = iced::font::Style::Italic;
                }
                let content = std::iter::once(cell.c).chain(cell.zerowidth.iter().copied()).collect();
                frame.fill_text(text(content, pos, fg, font));
            }
            if cell.underline {
                frame.fill_rectangle(Point::new(pos.x, pos.y + ROW_HEIGHT - 2.0), Size::new(width, 1.0), fg);
            }
            if cell.strikeout {
                frame.fill_rectangle(Point::new(pos.x, pos.y + ROW_HEIGHT / 2.0), Size::new(width, 1.0), fg);
            }
        }

        let Some(cursor) = self.terminal.cursor() else { return };
        let at = Point::new(cursor.col as f32 * CHAR_WIDTH, cursor.row as f32 * ROW_HEIGHT);
        if !self.ui.preedit.is_empty() {
            // 한글은 두 칸을 차지합니다.
            let cols: usize = self.ui.preedit.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum();
            frame.fill_rectangle(at, Size::new(cols as f32 * CHAR_WIDTH, ROW_HEIGHT), color(background));
            let fg = color(self.terminal.palette().foreground);
            frame.fill_text(text(self.ui.preedit.clone(), at, fg, D2CODING));
            return;
        }
        self.draw_cursor(frame, cursor, at);
    }

    fn draw_cursor(&self, frame: &mut Frame, cursor: Cursor, at: Point) {
        let base = color(self.terminal.palette().cursor);
        let (at, size, alpha) = match cursor.shape {
            CursorShape::Hidden => return,
            CursorShape::Beam => (at, Size::new(2.0, ROW_HEIGHT), 1.0),
            CursorShape::Underline => {
                (Point::new(at.x, at.y + ROW_HEIGHT - 2.0), Size::new(CHAR_WIDTH, 2.0), 1.0)
            }
            CursorShape::Block | CursorShape::HollowBlock => (at, Size::new(CHAR_WIDTH, ROW_HEIGHT), 0.5),
        };
        frame.fill_rectangle(at, size, Color { a: alpha, ..base });
    }

    /// 마우스가 가리키는 행, 열, 셀의 오른쪽 절반인지입니다. 끄는 중에는 화면 밖의 위치도 가장자리로 맞춥니다.
    fn cell_at(&self, position: Point, bounds: Rectangle) -> (usize, usize, bool) {
        let x = (position.x - bounds.x).clamp(0.0, bounds.width) / CHAR_WIDTH;
        let y = (position.y - bounds.y).clamp(0.0, bounds.height) / ROW_HEIGHT;
        let last = self.terminal.cols() - 1;
        let row = (y as usize).min(self.terminal.rows() - 1);
        if x as usize > last { (row, last, true) } else { (row, x as usize, x.fract() >= 0.5) }
    }
}

fn text(content: String, position: Point, color: Color, font: iced::Font) -> Text {
    Text { content, position, color, font, size: iced::Pixels(TEXT_SIZE), ..Text::default() }
}

#[derive(Default)]
struct LocalState {
    pressed: Option<MouseButton>,
    /// 누를 때 정한 처리입니다. 참이면 놓을 때까지 프로그램에 보냅니다.
    to_program: bool,
    last_cell: (usize, usize),
    modifiers: keyboard::Modifiers,
}

fn button(button: mouse::Button) -> Option<MouseButton> {
    match button {
        mouse::Button::Left => Some(MouseButton::Left),
        mouse::Button::Middle => Some(MouseButton::Middle),
        mouse::Button::Right => Some(MouseButton::Right),
        _ => None,
    }
}

impl<Message: Clone> Widget<Message, Theme, Renderer> for TerminalView<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<LocalState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(LocalState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        use iced::advanced::graphics::geometry::Renderer as _;
        use iced::advanced::Renderer as _;

        let bounds = layout.bounds();
        if bounds.width < 1.0 || bounds.height < 1.0 {
            return;
        }
        let revision = Some(self.terminal.revision());
        if self.ui.drawn_revision.replace(revision) != revision {
            self.ui.cache.clear();
        }
        let geometry = self.ui.cache.draw(renderer, bounds.size(), |frame| self.draw_content(frame));
        renderer.with_translation(Vector::new(bounds.x, bounds.y), |renderer| renderer.draw_geometry(geometry));
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<LocalState>();
        let bounds = layout.bounds();
        let mods = modifiers(state.modifiers);
        let mut publish = |action| shell.publish((self.on_action)(action));

        match event {
            iced::Event::Window(iced::window::Event::RedrawRequested(_)) => {
                let rows = (bounds.height / ROW_HEIGHT) as usize;
                let cols = (bounds.width / CHAR_WIDTH) as usize;
                // 터미널은 최소 2열이므로 그보다 좁으면 크기를 바꾸지 않습니다.
                if rows > 0 && cols > 1 && (rows, cols) != (self.terminal.rows(), self.terminal.cols()) {
                    publish(TerminalAction::Resize { rows, cols });
                }
                // 한글 후보 창이 커서 옆에 뜨도록 위치를 알립니다. 조합 중인 글자는 직접 그립니다.
                let (row, col) = self.terminal.cursor().map_or((0, 0), |c| (c.row, c.col));
                shell.request_input_method::<String>(&InputMethod::Enabled {
                    cursor: Rectangle {
                        x: bounds.x + col as f32 * CHAR_WIDTH,
                        y: bounds.y + row as f32 * ROW_HEIGHT,
                        width: CHAR_WIDTH,
                        height: ROW_HEIGHT,
                    },
                    purpose: Purpose::Terminal,
                    preedit: None,
                });
            }
            iced::Event::Keyboard(keyboard::Event::ModifiersChanged(new)) => state.modifiers = *new,
            iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let Some(position) = cursor.position_over(bounds) else { return };
                let (mouse::ScrollDelta::Lines { y, .. } | mouse::ScrollDelta::Pixels { y, .. }) = delta;
                if *y != 0.0 {
                    let (row, col, _) = self.cell_at(position, bounds);
                    publish(TerminalAction::Wheel { up: *y > 0.0, row, col, mods });
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonPressed(pressed)) => {
                let (Some(position), Some(pressed)) = (cursor.position_over(bounds), button(*pressed)) else { return };
                let (row, col, right_half) = self.cell_at(position, bounds);
                state.pressed = Some(pressed);
                state.last_cell = (row, col);
                // Shift를 누르면 프로그램이 마우스를 쓰는 중에도 글을 선택할 수 있습니다.
                state.to_program = self.terminal.wants_mouse() && !mods.shift;
                if state.to_program {
                    publish(TerminalAction::Mouse { action: MouseAction::Press(pressed), row, col, mods });
                } else if pressed == MouseButton::Left {
                    publish(TerminalAction::SelectStart { row, col, right_half });
                } else if pressed == MouseButton::Right {
                    publish(TerminalAction::CopySelection);
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(released)) => {
                let Some(released) = button(*released).filter(|b| state.pressed == Some(*b)) else { return };
                state.pressed = None;
                if state.to_program {
                    let (row, col) = state.last_cell;
                    publish(TerminalAction::Mouse { action: MouseAction::Release(released), row, col, mods });
                }
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let (row, col, right_half) = self.cell_at(*position, bounds);
                match state.pressed {
                    Some(MouseButton::Left) if !state.to_program => {
                        publish(TerminalAction::SelectUpdate { row, col, right_half });
                    }
                    pressed if self.terminal.wants_mouse()
                        && (state.to_program || pressed.is_none())
                        && (pressed.is_some() || bounds.contains(*position))
                        && state.last_cell != (row, col) =>
                    {
                        publish(TerminalAction::Mouse { action: MouseAction::Move(pressed), row, col, mods });
                    }
                    _ => {}
                }
                state.last_cell = (row, col);
            }
            _ => {}
        }
    }
}

impl<'a, Message: Clone + 'a> From<TerminalView<'a, Message>> for Element<'a, Message> {
    fn from(view: TerminalView<'a, Message>) -> Self {
        Element::new(view)
    }
}
