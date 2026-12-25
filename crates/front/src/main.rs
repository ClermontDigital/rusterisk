//! The program in front. Everything that it does is in the library beside it.

// As in the library: whatever the front says goes through its log.
#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::process::ExitCode;

fn main() -> ExitCode {
    front::main()
}
