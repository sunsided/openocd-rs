//! The command `rpc`: one Tcl command, as the user wrote it.

use std::io::{self, Write};

use clap::Args;
use serde::Serialize;

use crate::failure::Failure;
use crate::instance::Instance;
use crate::output::{Output, Render};

/// The arguments of `rpc`.
#[derive(Debug, Args)]
pub struct RpcArgs {
    /// The Tcl command for OpenOCD, as one argument
    #[arg(value_name = "TCL")]
    pub tcl: String,

    /// Send the command as a raw command
    ///
    /// OpenOCD then gives no return code. A failed command prints its error text as the
    /// reply, and the exit code is 0.
    #[arg(long)]
    pub raw: bool,
}

/// The reply to one Tcl command.
#[derive(Debug, Serialize)]
struct Reply {
    /// The result text of the command, as OpenOCD sent it.
    reply: String,
}

impl Render for Reply {
    /// Writes the reply. Adds a line end when the reply has text without one.
    fn render(&self, out: &mut dyn Write) -> io::Result<()> {
        out.write_all(self.reply.as_bytes())?;

        if self.reply.ends_with('\n') || self.reply.is_empty() {
            return Ok(());
        }

        writeln!(out)
    }
}

/// Runs the Tcl command and prints the reply.
///
/// # Errors
///
/// A [`Failure`] when the connection fails. Without `--raw`, also when the command fails.
pub async fn run(instance: &Instance, output: &Output, arguments: &RpcArgs) -> Result<(), Failure> {
    let mut client = instance.client().await?;
    let tcl = client.tcl();

    let reply = if arguments.raw {
        tcl.execute_raw(&arguments.tcl).await?
    } else {
        tcl.execute(&arguments.tcl).await?
    };

    output.emit(&Reply { reply })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Renders a reply as text.
    fn text(reply: &str) -> String {
        let mut out = Vec::new();
        let reply = Reply {
            reply: reply.to_owned(),
        };
        reply.render(&mut out).unwrap();

        String::from_utf8(out).unwrap()
    }

    /// The text form ends with one line end, and an empty reply prints nothing.
    #[test]
    fn reply_ends_with_one_line_end() {
        assert_eq!(text("0.12.0"), "0.12.0\n");
        assert_eq!(text("line\n"), "line\n");
        assert_eq!(text(""), "");
    }
}
