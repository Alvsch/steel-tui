//! `SteelTui` application made using ratatui
#![recursion_limit = "256"]

pub mod lifecycle;
mod logger;
mod logging;
#[cfg(feature = "plugin")]
mod plugin;

use crate::logger::LOGGER;
use anyhow::Context;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event,
    KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::{ExecutableCommand, event};
use ratatui::layout::Constraint;
use ratatui::prelude::*;
use std::mem::DropGuard;
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use steel_core::command::sender::CommandSender;
use steel_core::server::Server;
use tokio::select;
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;
use tui_input::Input;
use tui_input::backend::crossterm::EventHandler;
use tui_scrollview::{ScrollView, ScrollViewState, ScrollbarVisibility};

static REDRAW: Notify = Notify::const_new();
const UI_EVENT_BATCH_SIZE: usize = 64;

pub use crate::logging::init_logger;

fn restore_terminal() {
    let _ = std::io::stdout().execute(DisableBracketedPaste);
    let _ = std::io::stdout().execute(DisableMouseCapture);
    let _ = ratatui::try_restore();
}

#[derive(Debug)]
enum AppEvent {
    UiEvent(Event),
}

/// The main application struct
pub struct SteelApp {
    server: Arc<Server>,
    server_token: CancellationToken,
    event_rx: mpsc::Receiver<AppEvent>,
    input: Input,
    scroll_view_state: ScrollViewState,
    scroll_bottom: bool,
    cursor_position: Position,
    token: CancellationToken,
    redraw: bool,
}

impl SteelApp {
    /// Creates a new steel app and spawns an event thread
    ///
    /// # Panics
    /// Panics if the inner thread fails to poll or read events from the terminal
    #[must_use]
    pub fn new(
        server: Arc<Server>,
        token: CancellationToken,
        server_token: CancellationToken,
    ) -> Self {
        let (tx, rx) = mpsc::channel(UI_EVENT_BATCH_SIZE);
        let event_token = token.child_token();
        thread::spawn(move || {
            while !event_token.is_cancelled() {
                if event::poll(Duration::from_millis(100)).expect("failed to poll event") {
                    let event = event::read().expect("failed to read event");
                    tx.blocking_send(AppEvent::UiEvent(event))
                        .expect("failed to send");
                }
            }
        });

        Self {
            server,
            server_token,
            event_rx: rx,
            input: Input::new(String::new()),
            scroll_view_state: ScrollViewState::new(),
            scroll_bottom: true,
            cursor_position: Position::default(),
            token,
            redraw: true,
        }
    }

    fn draw(&mut self, terminal: &mut DefaultTerminal) -> anyhow::Result<()> {
        if !self.redraw {
            return Ok(());
        }

        terminal.draw(|frame| {
            frame.render_widget(&mut *self, frame.area());
            frame.set_cursor_position(self.cursor_position);
        })?;
        self.redraw = false;
        Ok(())
    }

    fn submit_message(&mut self) {
        let command = self.input.value_and_reset();
        if command.is_empty() || self.server_token.is_cancelled() {
            return;
        }
        LOGGER.lock().push(Text::raw(format!("> {command}")));
        self.server
            .submit_command(CommandSender::Console, command, None)
            .expect("command queue full");
    }

    fn handle_key(&mut self, event: KeyEvent) {
        if !event.is_press() {
            return;
        }

        self.redraw = true;

        if event.code == KeyCode::Char('c') && event.modifiers.contains(KeyModifiers::CONTROL) {
            if self.server_token.is_cancelled() {
                self.token.cancel();
            } else {
                self.server_token.cancel();
            }
        }

        match event.code {
            KeyCode::Enter => self.submit_message(),
            KeyCode::Up => {
                self.scroll_up();
            }
            KeyCode::Down if event.modifiers.contains(KeyModifiers::CONTROL) => {
                self.scroll_bottom = true;
            }
            KeyCode::Down => {
                self.scroll_view_state.scroll_down();
            }
            _ => {
                self.input.handle_event(&Event::Key(event));
            }
        }
    }

    const fn scroll_up(&mut self) {
        self.redraw = true;
        self.scroll_bottom = false;
        self.scroll_view_state.scroll_up();
    }

    const fn handle_mouse(&mut self, event: MouseEvent) {
        match event.kind {
            MouseEventKind::ScrollDown if event.modifiers.contains(KeyModifiers::CONTROL) => {
                self.redraw = true;
                self.scroll_bottom = true;
            }
            MouseEventKind::ScrollDown => {
                self.redraw = true;
                self.scroll_view_state.scroll_down();
            }
            MouseEventKind::ScrollUp => self.scroll_up(),
            _ => (),
        }
    }

    fn handle_app_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::UiEvent(Event::Key(event)) => self.handle_key(event),
            AppEvent::UiEvent(Event::Mouse(event)) => self.handle_mouse(event),
            AppEvent::UiEvent(Event::Paste(paste)) => {
                let mut value = self.input.value_and_reset();
                value.push_str(&paste);

                replace_with::replace_with(
                    &mut self.input,
                    || Input::new(String::new()),
                    |input| input.with_value(value),
                );
                self.redraw = true;
            }
            AppEvent::UiEvent(Event::Resize(_, _)) => self.redraw = true,
            AppEvent::UiEvent(_) => (),
        }
    }

    /// Starts the steel tui application
    pub async fn run(&mut self) -> anyhow::Result<()> {
        let mut terminal = ratatui::try_init()?;
        terminal
            .backend_mut()
            .execute(EnableMouseCapture)
            .context("failed to enable mouse capture")?;
        terminal
            .backend_mut()
            .execute(EnableBracketedPaste)
            .context("failed to enable bracketed paste")?;

        let original_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore_terminal();
            original_hook(info);
        }));

        let mut terminal = DropGuard::new(terminal, |_| restore_terminal());

        while !self.token.is_cancelled() {
            self.draw(&mut terminal)?;

            let event = select! {
                biased;
                event = self.event_rx.recv() => {
                    if let Some(event) = event { Some(event) } else {
                        self.token.cancel();
                        break;
                    }
                }
                () = REDRAW.notified() => {
                    self.redraw = true;
                    None
                }
            };

            let mut processed = 0;
            if let Some(event) = event {
                self.handle_app_event(event);
                processed += 1;
            }
            while processed < UI_EVENT_BATCH_SIZE {
                match self.event_rx.try_recv() {
                    Ok(event) => {
                        self.handle_app_event(event);
                        processed += 1;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        self.token.cancel();
                        break;
                    }
                }
            }
        }
        Ok(())
    }
}

impl Widget for &mut SteelApp {
    fn render(self, area: Rect, buf: &mut Buffer)
    where
        Self: Sized,
    {
        let [text_area, input_area] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);

        let lock = LOGGER.lock();
        let text = &lock.text;

        let content_size = Size::new(text_area.width - 1, text.lines.len() as u16);
        let mut scroll_view = ScrollView::new(content_size)
            .horizontal_scrollbar_visibility(ScrollbarVisibility::Never);

        if self.scroll_view_state.offset().y + text_area.height > content_size.height {
            self.scroll_bottom = true;
        }

        if self.scroll_bottom {
            self.scroll_view_state.scroll_to_bottom();
        }

        self.cursor_position = Position {
            x: self.input.cursor() as u16 + 2,
            y: input_area.y,
        };

        scroll_view.render_widget(text, scroll_view.area());
        scroll_view.render(text_area, buf, &mut self.scroll_view_state);
        Span::raw(format!("> {}", self.input.value())).render(input_area, buf);
    }
}
