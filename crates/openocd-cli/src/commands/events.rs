//! The command `events`: the notifications of OpenOCD, one on each line.

use std::io::{self, Write};

use clap::Args;
use openocd::tcl::Notification;
use serde::Serialize;

use crate::failure::Failure;
use crate::instance::Instance;
use crate::output::{Output, Render, hex};

/// The arguments of `events`.
#[derive(Debug, Args)]
pub struct EventsArgs {
    /// Stop after this number of notifications
    #[arg(long, value_name = "N")]
    pub count: Option<u64>,

    /// Also print the trace data that a target emits, as hexadecimal text
    #[arg(long)]
    pub trace: bool,
}

/// One notification in the output. The names are the names that OpenOCD sends.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Notice {
    /// A target event occurred.
    TargetEvent {
        /// The name of the event, for example `halted`.
        event: String,
    },
    /// The target state changed.
    TargetState {
        /// The new state, for example `running`.
        state: String,
    },
    /// A reset of the targets starts.
    TargetReset {
        /// The reset mode, for example `halt`.
        mode: String,
    },
    /// Trace data from a target.
    TargetTrace {
        /// The bytes as hexadecimal text, two digits for each byte.
        data: String,
    },
    /// A notification that this tool does not know.
    Unknown {
        /// The text of the notification.
        text: String,
    },
}

impl From<Notification> for Notice {
    fn from(notification: Notification) -> Self {
        match notification {
            Notification::TargetEvent(event) => Self::TargetEvent { event },
            Notification::TargetState(state) => Self::TargetState { state },
            Notification::TargetReset(mode) => Self::TargetReset { mode },
            Notification::Trace(data) => Self::TargetTrace { data: hex(&data) },
            Notification::Unknown(text) => Self::Unknown {
                text: text.trim().to_owned(),
            },
            other => Self::Unknown {
                text: format!("{other:?}"),
            },
        }
    }
}

impl Render for Notice {
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        match self {
            Self::TargetEvent { event } => writeln!(out, "target_event {event}"),
            Self::TargetState { state } => writeln!(out, "target_state {state}"),
            Self::TargetReset { mode } => writeln!(out, "target_reset {mode}"),
            Self::TargetTrace { data } => writeln!(out, "target_trace {data}"),
            Self::Unknown { text } => writeln!(out, "unknown {text}"),
        }
    }
}

/// Prints each notification until the count is reached or OpenOCD closes the connection.
///
/// A signal ends the command from the outside. With JSON, each notification is one
/// document on its own line.
///
/// # Errors
///
/// The [`Failure`] of the connection, and of the standard output.
pub async fn run(
    instance: &Instance,
    output: &Output,
    arguments: &EventsArgs,
) -> Result<(), Failure> {
    let mut notifications = instance.notifications(arguments.trace).await?;
    let mut remaining = arguments.count;

    while remaining != Some(0) {
        let Some(notification) = notifications.next().await? else {
            break;
        };

        output.emit(&Notice::from(notification))?;
        remaining = remaining.map(|count| count.saturating_sub(1));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Renders a notification as text and as JSON.
    fn forms(notification: Notification) -> (String, String) {
        let event = Notice::from(notification);
        let mut text = Vec::new();
        event.render(&mut text).unwrap();

        (
            String::from_utf8(text).unwrap(),
            serde_json::to_string(&event).unwrap(),
        )
    }

    /// Each kind of notification has a text line and a JSON object with a `type`.
    #[test]
    fn each_kind_has_two_forms() {
        assert_eq!(
            forms(Notification::TargetEvent("halted".to_owned())),
            (
                "target_event halted\n".to_owned(),
                r#"{"type":"target_event","event":"halted"}"#.to_owned()
            )
        );
        assert_eq!(
            forms(Notification::TargetState("running".to_owned())),
            (
                "target_state running\n".to_owned(),
                r#"{"type":"target_state","state":"running"}"#.to_owned()
            )
        );
        assert_eq!(
            forms(Notification::TargetReset("halt".to_owned())),
            (
                "target_reset halt\n".to_owned(),
                r#"{"type":"target_reset","mode":"halt"}"#.to_owned()
            )
        );
        assert_eq!(
            forms(Notification::Trace(vec![0x0a, 0xff])),
            (
                "target_trace 0aff\n".to_owned(),
                r#"{"type":"target_trace","data":"0aff"}"#.to_owned()
            )
        );
        assert_eq!(
            forms(Notification::Unknown("type new thing\n".to_owned())),
            (
                "unknown type new thing\n".to_owned(),
                r#"{"type":"unknown","text":"type new thing"}"#.to_owned()
            )
        );
    }
}
