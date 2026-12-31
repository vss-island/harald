//! Sessions that Harald hosts itself, without tmux.
//!
//! Each session has its own background process (`harald __host <spec>`). It
//! owns the terminal the agent runs in, so the agent keeps running when the
//! Harald screen quits or crashes. The host forwards raw terminal output and
//! each client parses it locally. The host also keeps its own copy of the
//! screen, which it sends to a client when it connects.

pub mod client;
pub mod protocol;
pub mod screen;
pub mod server;
pub mod spec;

#[cfg(test)]
mod tests;

/// Hidden subcommand that turns the `harald` binary into a session host.
pub const HOST_SUBCOMMAND: &str = "__host";
