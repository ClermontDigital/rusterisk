//! The program that orders certificates. Everything that it does is in the library beside it.

// As in the library: whatever it says goes through its log.
#![deny(clippy::print_stdout, clippy::print_stderr)]

use std::process::ExitCode;

fn main() -> ExitCode {
    certificates::main()
}
