//! Tests of the Claude Code CLI runner: the parsers and the command line (pure), a fake CLI for
//! timeouts, cancellation and process-tree kills, and `#[ignore]`d live calls to the real CLI
//! (`cargo test -p superimage-claude -- --ignored --nocapture`, costs well under a cent).

mod fake;
mod invocation;
mod live;
mod output;
