//! Terminal lifecycle: raw mode, alternate screen, cursor and panic safety.

use std::io::{self, Stdout};
use std::panic;

use crossterm::cursor;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event,
};
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::backend::CrosstermBackend;
use ratatui::{Frame, Terminal};

use crate::input::{action_for_key, Action};

/// Restore the terminal after normal exit, panic or interrupt. Safe to call
/// more than once.
pub fn restore_terminal() {
    let _ = terminal::disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = execute!(
        stdout,
        LeaveAlternateScreen,
        DisableBracketedPaste,
        DisableMouseCapture,
        cursor::Show
    );
}

/// RAII guard for the alternate screen, raw mode and hidden cursor.
pub struct TerminalGuard;

impl TerminalGuard {
    /// Enter the interactive terminal, installing a panic hook that restores it.
    pub fn enter() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        if let Err(error) = execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture,
            cursor::Hide
        ) {
            restore_terminal();
            return Err(error);
        }

        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            restore_terminal();
            previous(info);
        }));
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// A ratatui terminal paired with the guard that restores it on drop.
pub struct Tui {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    _guard: TerminalGuard,
}

impl Tui {
    pub fn new() -> io::Result<Self> {
        let guard = TerminalGuard::enter()?;
        let terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
        Ok(Self {
            terminal,
            _guard: guard,
        })
    }

    pub fn draw<F>(&mut self, render: F) -> io::Result<()>
    where
        F: FnOnce(&mut Frame<'_>),
    {
        self.terminal.draw(render)?;
        Ok(())
    }

    pub fn terminal(&mut self) -> &mut Terminal<CrosstermBackend<Stdout>> {
        &mut self.terminal
    }
}

/// Block until a mapped key arrives. Resizes and unmapped keys return `None`
/// so the caller redraws; terminal restoration never depends on this function.
pub fn read_action() -> io::Result<Option<Action>> {
    loop {
        match event::read()? {
            Event::Key(key) => return Ok(action_for_key(key)),
            Event::Resize(_, _) => return Ok(None),
            _ => {}
        }
    }
}

/// Block until any terminal event arrives.
///
/// Use this while the picker's path prompt is open: unlike [`read_action`] it
/// preserves character keys and bracketed-paste payloads for the editor.
pub fn read_event() -> io::Result<Event> {
    event::read()
}
