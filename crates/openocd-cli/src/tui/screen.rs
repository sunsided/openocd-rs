//! The terminal of the UI and its keys, or the test screen with scripted keys.
//!
//! [`Screen::open`] switches the terminal to raw mode and to the alternate screen.
//! ratatui installs a panic hook that restores the terminal before the panic message.
//! [`Screen::close`] restores it on each other path; the caller calls it before the
//! session stops, before an error report and before the exit code.
//!
//! The test mode (`--keys`) draws on the `TestBackend` of ratatui. It takes the keys
//! from the text, each one when the worker has finished all commands, and prints the
//! last screen at the end. It needs no terminal, thus it runs in CI.

use std::collections::VecDeque;
use std::future;
use std::io::{self, IsTerminal, Write};

use crossterm::event::{Event, EventStream, KeyCode, KeyEvent, KeyEventKind};
use futures_lite::StreamExt;
use ratatui::backend::TestBackend;
use ratatui::{DefaultTerminal, Terminal};

use super::state::Message;
use super::view;
use crate::failure::{Failure, Kind};

/// The width of the test screen in cells.
const TEST_WIDTH: u16 = 120;

/// The height of the test screen in cells.
const TEST_HEIGHT: u16 = 40;

/// Where the UI draws and where it gets its keys.
#[derive(Debug)]
pub enum Screen {
    /// The terminal, in raw mode on the alternate screen.
    Terminal(DefaultTerminal),
    /// The test screen.
    Test(Terminal<TestBackend>),
}

/// The source of the keys.
#[derive(Debug)]
pub enum Input {
    /// The key events of the terminal.
    Terminal(EventStream),
    /// The keys of the test mode, the first one first.
    Script(VecDeque<KeyEvent>),
}

impl Screen {
    /// Opens the terminal, or the test screen when `keys` is given.
    ///
    /// # Errors
    ///
    /// A usage [`Failure`] when the standard input or output is not a terminal, and the
    /// failure of the terminal setup.
    pub fn open(keys: Option<&str>) -> Result<(Self, Input), Failure> {
        if let Some(keys) = keys {
            let Ok(terminal) = Terminal::new(TestBackend::new(TEST_WIDTH, TEST_HEIGHT));

            return Ok((Self::Test(terminal), Input::Script(script(keys))));
        }

        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err(Failure::new(
                Kind::Usage,
                "ocdctl tui needs a terminal on the standard input and output",
            ));
        }

        match ratatui::try_init() {
            Ok(terminal) => Ok((
                Self::Terminal(terminal),
                Input::Terminal(EventStream::new()),
            )),
            Err(error) => {
                // A part of the setup can be done. The error of the setup is the news.
                drop(ratatui::try_restore());
                Err(Failure::from(error))
            }
        }
    }

    /// Restores the terminal. The test mode prints its last screen on the standard output.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of the terminal or of the standard output.
    pub fn close(self) -> Result<(), Failure> {
        match self {
            Self::Terminal(_) => Ok(ratatui::try_restore()?),
            Self::Test(terminal) => {
                let mut out = io::stdout().lock();
                out.write_all(view::text(terminal.backend().buffer()).as_bytes())?;
                Ok(out.flush()?)
            }
        }
    }
}

impl Input {
    /// Waits for the next key. `idle` is `true` when the worker has no command.
    ///
    /// Returns `None` for an event that is not a key press, for example a resize: the
    /// caller then draws again.
    ///
    /// # Errors
    ///
    /// The [`Failure`] of the terminal, and the end of its events.
    pub async fn next(&mut self, idle: bool) -> Result<Option<Message>, Failure> {
        match self {
            Self::Terminal(events) => match events.next().await {
                Some(Ok(Event::Key(key))) if key.kind == KeyEventKind::Press => {
                    Ok(Some(Message::Key(key)))
                }
                Some(Ok(_)) => Ok(None),
                Some(Err(error)) => Err(Failure::from(error)),
                None => Err(Failure::new(Kind::Other, "the terminal has no more events")),
            },
            Self::Script(_) if !idle => future::pending().await,
            Self::Script(keys) => Ok(Some(keys.pop_front().map_or(Message::Quit, Message::Key))),
        }
    }
}

/// Changes the text of `--keys` into key events. A tab is Tab, a line end is Enter and
/// U+001B is Escape.
fn script(keys: &str) -> VecDeque<KeyEvent> {
    keys.chars()
        .map(|character| {
            KeyEvent::from(match character {
                '\t' => KeyCode::Tab,
                '\n' => KeyCode::Enter,
                '\u{1b}' => KeyCode::Esc,
                other => KeyCode::Char(other),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The control characters of the script are keys.
    #[test]
    fn script_has_special_keys() {
        let keys: Vec<KeyCode> = script("a\t\n\u{1b}").iter().map(|key| key.code).collect();

        assert_eq!(
            keys,
            [
                KeyCode::Char('a'),
                KeyCode::Tab,
                KeyCode::Enter,
                KeyCode::Esc
            ]
        );
    }

    /// The script waits while the worker is busy, and its end is the end of the UI.
    #[test]
    fn script_waits_for_the_worker() {
        let mut input = Input::Script(script("q"));

        let busy = async_io::block_on(futures_lite::future::poll_once(input.next(false)));
        assert!(busy.is_none(), "a busy worker gets no key");

        let first = async_io::block_on(input.next(true)).unwrap();
        let last = async_io::block_on(input.next(true)).unwrap();

        assert!(matches!(first, Some(Message::Key(_))), "{first:?}");
        assert!(matches!(last, Some(Message::Quit)), "{last:?}");
    }
}
