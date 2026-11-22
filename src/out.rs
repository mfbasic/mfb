//! Terminal output that survives a closed reader (bug-787, bug-1645).
//!
//! `println!`/`eprintln!` panic on any write error, so `mfb fmt proj | head -n1`
//! killed the formatter mid-loop with exit 101 and left the project half
//! formatted. A reader that has gone away is a normal way to stop listening, not
//! a failure of the command: every command's output goes through this module,
//! which ends the output quietly on `ErrorKind::BrokenPipe` and lets the work
//! run to completion with its ordinary exit code. Any other write error stays an
//! error: it is reported (stdout failures are reported on stderr) and the
//! process exits 1, as `mfb man` always did. `mfb spec` and `mfb man`, which
//! write through a handle they own, share [`tolerate_closed_pipe`].
//!
//! The macros mirror `println!`/`print!`/`eprintln!`/`eprint!` one for one
//! (`out_println!`, `out_print!`, `err_println!`, `err_print!`); a closed
//! descriptor (`>&-`) is absorbed by std itself and never reaches here.

use std::fmt;
use std::io::{self, Write};

/// A closed reader is the normal way to stop reading output, not an error: map
/// a `BrokenPipe` result to success and pass every other result through.
pub(crate) fn tolerate_closed_pipe(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        other => other,
    }
}

fn write_to(stream: &mut dyn Write, args: fmt::Arguments<'_>, newline: bool) -> io::Result<()> {
    stream.write_fmt(args)?;
    if newline {
        stream.write_all(b"\n")?;
    }
    Ok(())
}

/// Backing function of `out_print!`/`out_println!`.
pub(crate) fn print_stdout(args: fmt::Arguments<'_>, newline: bool) {
    let result = tolerate_closed_pipe(write_to(&mut io::stdout().lock(), args, newline));
    if let Err(err) = result {
        // Best effort: stderr may be the broken one too.
        let _ = writeln!(io::stderr(), "error: failed writing output: {err}");
        std::process::exit(1);
    }
}

/// Backing function of `err_print!`/`err_println!`. A stderr that fails for a
/// reason other than a closed reader has nowhere left to be reported.
pub(crate) fn print_stderr(args: fmt::Arguments<'_>, newline: bool) {
    if tolerate_closed_pipe(write_to(&mut io::stderr().lock(), args, newline)).is_err() {
        std::process::exit(1);
    }
}

macro_rules! out_print {
    ($($arg:tt)*) => { $crate::out::print_stdout(format_args!($($arg)*), false) };
}
macro_rules! out_println {
    () => { $crate::out::print_stdout(format_args!(""), true) };
    ($($arg:tt)*) => { $crate::out::print_stdout(format_args!($($arg)*), true) };
}
macro_rules! err_print {
    ($($arg:tt)*) => { $crate::out::print_stderr(format_args!($($arg)*), false) };
}
macro_rules! err_println {
    () => { $crate::out::print_stderr(format_args!(""), true) };
    ($($arg:tt)*) => { $crate::out::print_stderr(format_args!($($arg)*), true) };
}

#[cfg(test)]
mod tests;
