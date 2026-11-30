//! Typed notifications.

use futures_lite::io::{AsyncRead, AsyncWrite};

use super::{Error, ResetMode, TargetState};
use crate::tcl::{Notification, Notifications};

/// A target event, as OpenOCD names it.
///
/// The names are the table `nvp_target_event` in `src/target/target.c` of OpenOCD
/// 0.12.0. From the source, not observed: the dummy adapter gives no target events.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TargetEvent {
    /// `gdb-halt`: the target halted and GDB gets the news.
    GdbHalt,
    /// `halted`: the target halted.
    Halted,
    /// `resumed`: the target resumed.
    Resumed,
    /// `resume-start`: OpenOCD starts to resume the target.
    ResumeStart,
    /// `resume-end`: OpenOCD completed the resume.
    ResumeEnd,
    /// `step-start`: OpenOCD starts a single step.
    StepStart,
    /// `step-end`: OpenOCD completed a single step.
    StepEnd,
    /// `gdb-start`: GDB starts to run the target.
    GdbStart,
    /// `gdb-end`: GDB stopped the target.
    GdbEnd,
    /// `reset-start`: a reset sequence starts.
    ResetStart,
    /// `reset-assert-pre`: OpenOCD will assert the reset.
    ResetAssertPre,
    /// `reset-assert`: OpenOCD asserts the reset.
    ResetAssert,
    /// `reset-assert-post`: OpenOCD asserted the reset.
    ResetAssertPost,
    /// `reset-deassert-pre`: OpenOCD will release the reset.
    ResetDeassertPre,
    /// `reset-deassert-post`: OpenOCD released the reset.
    ResetDeassertPost,
    /// `reset-init`: the target is halted after a reset and the board setup runs.
    ResetInit,
    /// `reset-end`: the reset sequence is complete.
    ResetEnd,
    /// `examine-start`: OpenOCD starts to examine the target.
    ExamineStart,
    /// `examine-fail`: the examination failed.
    ExamineFail,
    /// `examine-end`: the examination is complete.
    ExamineEnd,
    /// `debug-halted`: the target halted for debugger work, for example a flash algorithm.
    DebugHalted,
    /// `debug-resumed`: the target resumed for debugger work.
    DebugResumed,
    /// `gdb-attach`: GDB connected.
    GdbAttach,
    /// `gdb-detach`: GDB disconnected.
    GdbDetach,
    /// `gdb-flash-write-start`: GDB starts a flash write.
    GdbFlashWriteStart,
    /// `gdb-flash-write-end`: GDB completed a flash write.
    GdbFlashWriteEnd,
    /// `gdb-flash-erase-start`: GDB starts a flash erase.
    GdbFlashEraseStart,
    /// `gdb-flash-erase-end`: GDB completed a flash erase.
    GdbFlashEraseEnd,
    /// `trace-config`: the trace configuration changed.
    TraceConfig,
    /// `semihosting-user-cmd-0x100` to `semihosting-user-cmd-0x107`: the target made a
    /// semihosting call with a user command. The value is the command number, `0x100` to
    /// `0x107`.
    SemihostingUserCommand(u16),
    /// An event name that this version of the crate does not know. The value is the name.
    Other(String),
}

/// The event names of OpenOCD 0.12.0 and their variants.
static EVENT_NAMES: [(&str, TargetEvent); 37] = [
    ("gdb-halt", TargetEvent::GdbHalt),
    ("halted", TargetEvent::Halted),
    ("resumed", TargetEvent::Resumed),
    ("resume-start", TargetEvent::ResumeStart),
    ("resume-end", TargetEvent::ResumeEnd),
    ("step-start", TargetEvent::StepStart),
    ("step-end", TargetEvent::StepEnd),
    ("gdb-start", TargetEvent::GdbStart),
    ("gdb-end", TargetEvent::GdbEnd),
    ("reset-start", TargetEvent::ResetStart),
    ("reset-assert-pre", TargetEvent::ResetAssertPre),
    ("reset-assert", TargetEvent::ResetAssert),
    ("reset-assert-post", TargetEvent::ResetAssertPost),
    ("reset-deassert-pre", TargetEvent::ResetDeassertPre),
    ("reset-deassert-post", TargetEvent::ResetDeassertPost),
    ("reset-init", TargetEvent::ResetInit),
    ("reset-end", TargetEvent::ResetEnd),
    ("examine-start", TargetEvent::ExamineStart),
    ("examine-fail", TargetEvent::ExamineFail),
    ("examine-end", TargetEvent::ExamineEnd),
    ("debug-halted", TargetEvent::DebugHalted),
    ("debug-resumed", TargetEvent::DebugResumed),
    ("gdb-attach", TargetEvent::GdbAttach),
    ("gdb-detach", TargetEvent::GdbDetach),
    ("gdb-flash-write-start", TargetEvent::GdbFlashWriteStart),
    ("gdb-flash-write-end", TargetEvent::GdbFlashWriteEnd),
    ("gdb-flash-erase-start", TargetEvent::GdbFlashEraseStart),
    ("gdb-flash-erase-end", TargetEvent::GdbFlashEraseEnd),
    ("trace-config", TargetEvent::TraceConfig),
    (
        "semihosting-user-cmd-0x100",
        TargetEvent::SemihostingUserCommand(0x100),
    ),
    (
        "semihosting-user-cmd-0x101",
        TargetEvent::SemihostingUserCommand(0x101),
    ),
    (
        "semihosting-user-cmd-0x102",
        TargetEvent::SemihostingUserCommand(0x102),
    ),
    (
        "semihosting-user-cmd-0x103",
        TargetEvent::SemihostingUserCommand(0x103),
    ),
    (
        "semihosting-user-cmd-0x104",
        TargetEvent::SemihostingUserCommand(0x104),
    ),
    (
        "semihosting-user-cmd-0x105",
        TargetEvent::SemihostingUserCommand(0x105),
    ),
    (
        "semihosting-user-cmd-0x106",
        TargetEvent::SemihostingUserCommand(0x106),
    ),
    (
        "semihosting-user-cmd-0x107",
        TargetEvent::SemihostingUserCommand(0x107),
    ),
];

impl TargetEvent {
    /// Converts an event name of OpenOCD. An unknown name gives [`TargetEvent::Other`].
    #[must_use]
    pub fn from_name(name: &str) -> Self {
        EVENT_NAMES
            .iter()
            .find(|(known, _)| *known == name)
            .map_or_else(|| Self::Other(name.to_owned()), |(_, event)| event.clone())
    }

    /// Returns the name that OpenOCD uses for the event.
    ///
    /// A [`TargetEvent::SemihostingUserCommand`] with a number that OpenOCD 0.12.0 does
    /// not have gives `semihosting-user-cmd`, without the number.
    #[must_use]
    pub fn name(&self) -> &str {
        if let Self::Other(name) = self {
            return name;
        }

        EVENT_NAMES
            .iter()
            .find(|(_, event)| event == self)
            .map_or("semihosting-user-cmd", |(name, _)| name)
    }
}

/// One typed notification.
///
/// A notification of OpenOCD 0.12.0 has no target name: the frames are
/// `type target_event event <name>`, `type target_state state <name>` and
/// `type target_reset mode <name>` (`src/server/tcl_server.c`). With more than one
/// target, a notification does not show which target it is about. Thus this type has no
/// target field and no filter for a target. Ask with
/// [`Client::target_state`](super::Client::target_state) on a command connection.
///
/// OpenOCD keeps one "last state" for each notification connection and compares it with
/// the target of each event. With more than one target, a state notification comes each
/// time the event target has another state than the target of the event before.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TypedNotification {
    /// A target event occurred.
    TargetEvent(TargetEvent),

    /// The target state changed to this state.
    TargetState(TargetState),

    /// A reset of the targets starts, with this reset mode.
    TargetReset(ResetMode),

    /// A reset starts with a reset mode name that is not `run`, `halt` or `init`. The
    /// value is the name. OpenOCD has the name `unknown`.
    TargetResetOther(String),

    /// Trace data from the target.
    Trace(Vec<u8>),

    /// A notification that this version of the crate does not know. The value is the raw
    /// text.
    Unknown(String),
}

impl From<Notification> for TypedNotification {
    fn from(notification: Notification) -> Self {
        match notification {
            Notification::TargetEvent(name) => Self::TargetEvent(TargetEvent::from_name(&name)),
            Notification::TargetState(name) => Self::TargetState(TargetState::from_name(&name)),
            Notification::TargetReset(name) => match ResetMode::from_name(&name) {
                Some(mode) => Self::TargetReset(mode),
                None => Self::TargetResetOther(name),
            },
            Notification::Trace(data) => Self::Trace(data),
            Notification::Unknown(text) => Self::Unknown(text),
        }
    }
}

/// A notification connection that gives typed values.
///
/// This is a wrapper for [`Notifications`]. It changes each [`Notification`] into an
/// [`TypedNotification`] and adds nothing to the connection.
///
/// ```
/// # use openocd::client::{Error, TypedNotification, TypedNotifications, TargetState};
/// # use openocd::tcl::Notifications;
/// # use futures_lite::io::{AsyncRead, AsyncWrite};
/// # async fn example<S: AsyncRead + AsyncWrite + Unpin>(stream: S) -> Result<(), Error> {
/// // `stream` is a second connection to the Tcl port of OpenOCD.
/// let mut typed = TypedNotifications::new(Notifications::subscribe(stream).await?);
///
/// while let Some(notification) = typed.next().await? {
///     if notification == TypedNotification::TargetState(TargetState::Halted) {
///         println!("a target halted");
///     }
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct TypedNotifications<S> {
    /// The notification connection.
    notifications: Notifications<S>,
}

impl<S> TypedNotifications<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Makes a typed stream from a notification connection. Sends nothing.
    #[must_use]
    pub fn new(notifications: Notifications<S>) -> Self {
        Self { notifications }
    }

    /// Waits for the next notification.
    ///
    /// Returns `None` when OpenOCD closes the connection. This method is cancel-safe, as
    /// [`Notifications::next`] is.
    ///
    /// # Errors
    ///
    /// [`Error::Tcl`] with the errors of [`Notifications::next`].
    pub async fn next(&mut self) -> Result<Option<TypedNotification>, Error> {
        let notification = self.notifications.next().await?;

        Ok(notification.map(TypedNotification::from))
    }

    /// Returns the notification connection.
    #[must_use]
    pub fn into_inner(self) -> Notifications<S> {
        self.notifications
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::block_on;
    use super::*;
    use crate::tcl::script::ScriptedStream;

    /// Each name of the table converts to a known variant and back.
    #[test]
    fn event_names_round_trip() {
        for (name, event) in &EVENT_NAMES {
            assert_eq!(&TargetEvent::from_name(name), event);
            assert_eq!(event.name(), *name);
        }
    }

    /// No name is in the table two times, and the table has each name of OpenOCD 0.12.0.
    #[test]
    fn event_table_is_complete() {
        let mut names: Vec<&str> = EVENT_NAMES.iter().map(|(name, _)| *name).collect();
        names.sort_unstable();
        names.dedup();

        assert_eq!(names.len(), 37);
    }

    /// An unknown name keeps its text, and an unknown semihosting number has a name.
    #[test]
    fn unknown_event_names() {
        let other = TargetEvent::from_name("new-event");

        assert_eq!(other, TargetEvent::Other("new-event".to_owned()));
        assert_eq!(other.name(), "new-event");
        assert_eq!(
            TargetEvent::SemihostingUserCommand(0x200).name(),
            "semihosting-user-cmd"
        );
    }

    /// Each kind of notification converts to its typed value.
    #[test]
    fn notifications_convert() {
        let cases = [
            (
                Notification::TargetEvent("gdb-halt".to_owned()),
                TypedNotification::TargetEvent(TargetEvent::GdbHalt),
            ),
            (
                Notification::TargetEvent("vendor-event".to_owned()),
                TypedNotification::TargetEvent(TargetEvent::Other("vendor-event".to_owned())),
            ),
            (
                Notification::TargetState("debug-running".to_owned()),
                TypedNotification::TargetState(TargetState::DebugRunning),
            ),
            (
                Notification::TargetState("sleeping".to_owned()),
                TypedNotification::TargetState(TargetState::Other("sleeping".to_owned())),
            ),
            (
                Notification::TargetReset("init".to_owned()),
                TypedNotification::TargetReset(ResetMode::Init),
            ),
            (
                Notification::TargetReset("unknown".to_owned()),
                TypedNotification::TargetResetOther("unknown".to_owned()),
            ),
            (
                Notification::Trace(vec![1, 2]),
                TypedNotification::Trace(vec![1, 2]),
            ),
            (
                Notification::Unknown("type new_kind a b\r\n".to_owned()),
                TypedNotification::Unknown("type new_kind a b\r\n".to_owned()),
            ),
        ];

        for (notification, event) in cases {
            assert_eq!(TypedNotification::from(notification), event);
        }
    }

    /// The frames of `tcl_server.c` come out as typed values, then the stream ends.
    #[test]
    fn stream_gives_typed_values() {
        let mut stream = ScriptedStream::default();
        stream.push_data(b"\x1a");
        stream.push_data(
            b"type target_event event reset-start\r\n\x1a\
              type target_reset mode halt\r\n\x1a\
              type target_state state halted\r\n\x1a",
        );
        let notifications = block_on(Notifications::subscribe(stream)).unwrap();
        let mut typed = TypedNotifications::new(notifications);

        assert_eq!(
            block_on(typed.next()).unwrap(),
            Some(TypedNotification::TargetEvent(TargetEvent::ResetStart))
        );
        assert_eq!(
            block_on(typed.next()).unwrap(),
            Some(TypedNotification::TargetReset(ResetMode::Halt))
        );
        assert_eq!(
            block_on(typed.next()).unwrap(),
            Some(TypedNotification::TargetState(TargetState::Halted))
        );
        assert_eq!(block_on(typed.next()).unwrap(), None);

        drop(typed.into_inner());
    }

    /// A failure of the connection is wrapped in the typed error.
    #[test]
    fn stream_failure_is_wrapped() {
        let mut stream = ScriptedStream::default();
        stream.push_data(b"\x1a");
        stream.push_data(b"type target_st");
        let notifications = block_on(Notifications::subscribe(stream)).unwrap();
        let mut typed = TypedNotifications::new(notifications);

        assert!(matches!(
            block_on(typed.next()),
            Err(Error::Tcl(crate::tcl::Error::Disconnected))
        ));
    }
}
