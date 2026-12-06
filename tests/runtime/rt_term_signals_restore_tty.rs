//! bug-1786: every signal a terminal user can end or stop a program with gives the
//! terminal back first. `SIGHUP` and `SIGQUIT` run the `term::off` teardown and end
//! the program with status 129 and 131, as `SIGINT` and `SIGTERM` do. `SIGTSTP`
//! restores the terminal before the program stops, and `SIGCONT` puts single-key
//! mode, the alternate screen, the keyboard protocol and mouse reporting back, with
//! the next `term::sync` repainting the whole frame. A signal the program was started
//! with ignored (`nohup`) stays ignored.
//!
//! The driver sets the pty up as a shell does — session leader, controlling
//! terminal, the program in the foreground process group — so a typed Ctrl+Z really
//! signals, and it answers the keyboard-protocol query so the protocol is on.

#[path = "../common/mod.rs"]
mod common;
use common::*;
use std::process::Command;

/// Run `exe` on a pty and play `script`, Python lines that drive the program through
/// these helpers: `drain(seconds)`, `send(bytes)`, `sig(name)`, `stop(name)` (send
/// and wait for the stop; prints the stopping signal), `cont()`, `since()` (output
/// since the last `since()`), `lflag()` and `cooked()`/`raw()` checks, and
/// `finish()`. `ignored` are signals the program starts with ignored. The script's
/// own prints and assertions are the result.
#[cfg(unix)]
fn drive(exe: &std::path::Path, ignored: &[&str], script: &str) -> String {
    let prelude = r#"import fcntl, os, pty, select, signal, subprocess, sys, termios, time
master, slave = pty.openpty()
os.setsid()
fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
signal.signal(signal.SIGTTOU, signal.SIG_IGN)
IGNORED = [getattr(signal, "SIG" + n) for n in sys.argv[2:]]
def prepare():
    os.setpgid(0, 0)
    for s in IGNORED:
        signal.signal(s, signal.SIG_IGN)
proc = subprocess.Popen([sys.argv[1]], stdin=slave, stdout=slave, stderr=slave, close_fds=True, preexec_fn=prepare)
os.tcsetpgrp(slave, proc.pid)
out = b""
mark = 0
answered = False
def drain(t):
    global out, answered
    end = time.time() + t
    while True:
        r, _, _ = select.select([master], [], [], 0.01)
        if r:
            try:
                out += os.read(master, 4096)
            except OSError:
                pass
        if not answered and b"\x1b[?u\x1b[c" in out:
            answered = True
            os.write(master, b"\x1b[?0u\x1b[?62c")
        if time.time() >= end:
            return
def until(what, t=15):
    end = time.time() + t
    while what not in out and time.time() < end:
        drain(0.02)
    assert what in out, "never saw %r in %r" % (what, out[-400:])
def since():
    global mark
    new = out[mark:]
    mark = len(out)
    return new
def send(data):
    os.write(master, data)
def sig(name):
    os.kill(proc.pid, getattr(signal, "SIG" + name))
def stopped(t=15):
    end = time.time() + t
    while time.time() < end:
        drain(0.02)
        pid, status = os.waitpid(proc.pid, os.WUNTRACED | os.WNOHANG)
        if pid and os.WIFSTOPPED(status):
            drain(0.1)
            return signal.Signals(os.WSTOPSIG(status)).name
        assert not pid, "ended instead of stopping: %r %r" % (status, out[-400:])
    raise AssertionError("did not stop: %r" % out[-400:])
def cont():
    sig("CONT")
    drain(0.4)
def mode():
    l = termios.tcgetattr(slave)[3]
    if l & termios.ICANON and l & termios.ECHO:
        return "cooked"
    if not l & termios.ICANON and not l & termios.ECHO:
        return "raw"
    return "mixed %x" % l
def finish(t=15):
    end = time.time() + t
    while proc.poll() is None and time.time() < end:
        drain(0.02)
    drain(0.1)
    if proc.poll() is None:
        proc.kill()
        raise AssertionError("did not end: %r" % out[-400:])
    return proc.returncode
try:
"#;
    let body: String = script.lines().map(|line| format!("    {line}\n")).collect();
    let source = format!(
        "{prelude}{body}finally:\n    if proc.poll() is None:\n        proc.kill()\n        proc.wait()\n"
    );
    let output = Command::new("python3")
        .arg("-c")
        .arg(source)
        .arg(exe)
        .args(ignored)
        .output()
        .expect("run pty driver");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "pty script failed ({:?}):\n{text}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    text
}

/// `term::on` with the mouse on, one frame, then a key read; the key is drawn and
/// printed after `term::off`.
#[cfg(unix)]
fn key_waiter(name: &str) -> std::path::PathBuf {
    build_project(&temp_project(
        name,
        r#"
IMPORT io
IMPORT os
IMPORT term

FUNC main AS Integer
  term::on()
  term::enableMouse(TRUE)
  term::drawText(0, 0, "waiting-frame")
  term::sync()
  LET k AS io::Key = io::readKey(20000)
  term::drawText(1, 0, "after")
  term::sync()
  term::off()
  io::print("read " & k.grapheme)
  RETURN 0
END FUNC
"#,
    ))
}

#[cfg(unix)]
fn sleeper(name: &str) -> std::path::PathBuf {
    build_project(&temp_project(
        name,
        r#"
IMPORT io
IMPORT os
IMPORT term

FUNC main AS Integer
  term::on()
  term::drawText(0, 0, "sleeping")
  term::sync()
  os::sleep(1500)
  term::off()
  io::print("woke")
  RETURN 0
END FUNC
"#,
    ))
}

#[cfg(unix)]
#[test]
fn hang_up_and_quit_restore_the_terminal_and_end_the_program() {
    let exe = sleeper("rt_term_hup_quit");
    for (name, status) in [("HUP", 129), ("QUIT", 131), ("TERM", 143)] {
        drive(
            &exe,
            &[],
            &format!(
                r#"until(b"sleeping")
assert mode() == "raw", mode()
since()
sig("{name}")
assert finish() == {status}, proc.returncode
assert mode() == "cooked", mode()
assert b"\x1b[?1049l" in since()"#
            ),
        );
    }
}

/// `nohup`, and a shell without job control, start a program with these ignored.
#[cfg(unix)]
#[test]
fn a_signal_ignored_at_start_stays_ignored() {
    let exe = sleeper("rt_term_ignored_signals");
    drive(
        &exe,
        &["HUP", "QUIT", "TSTP"],
        r#"until(b"sleeping")
sig("HUP")
sig("QUIT")
sig("TSTP")
drain(0.2)
assert mode() == "raw", mode()
assert finish() == 0, proc.returncode
assert b"woke" in out, out[-200:]"#,
    );
}

#[cfg(unix)]
#[test]
fn a_stop_gives_the_terminal_back_and_a_continue_takes_it_again() {
    let exe = key_waiter("rt_term_tstp");
    drive(
        &exe,
        &[],
        r#"until(b"\x1b[>31u")
until(b"waiting-frame")
drain(0.2)
for turn in range(2):
    since()
    sig("TSTP")
    assert stopped() == "SIGTSTP"
    at_stop = since()
    assert mode() == "cooked", mode()
    for want in (b"\x1b[?1049l", b"\x1b[?25h", b"\x1b[<u", b"\x1b[?1000l"):
        assert want in at_stop, (turn, want, at_stop)
    cont()
    resumed = since()
    assert mode() == "raw", mode()
    for want in (b"\x1b[?1049h", b"\x1b[>31u", b"\x1b[?1000h"):
        assert want in resumed, (turn, want, resumed)
    assert proc.poll() is None, (proc.returncode, out[-300:])
send(b"z")
assert finish() == 0, (proc.returncode, out[-300:])
rest = since()
assert b"read z" in rest, rest[-300:]
assert b"waiting-frame" in rest, "the whole frame is repainted"
assert out.count(b"\x1b[>31u") == out.count(b"\x1b[<u"), "keyboard flags pushed and popped alike"
assert mode() == "cooked", mode()"#,
    );
}

/// `kill -STOP` cannot be caught: the shell takes the terminal back itself, and the
/// continue re-establishes the program's modes.
#[cfg(unix)]
#[test]
fn a_continue_after_an_uncatchable_stop_re_establishes_the_modes() {
    let exe = key_waiter("rt_term_stop_cont");
    drive(
        &exe,
        &[],
        r#"until(b"\x1b[>31u")
until(b"waiting-frame")
drain(0.2)
sig("STOP")
assert stopped() == "SIGSTOP"
shell = termios.tcgetattr(slave)
shell[3] |= termios.ICANON | termios.ECHO
termios.tcsetattr(slave, termios.TCSANOW, shell)
since()
cont()
resumed = since()
assert mode() == "raw", mode()
assert b"\x1b[?1049h" in resumed, resumed
assert b"\x1b[>31u" not in resumed, "the pushed flags were never popped"
send(b"z")
assert finish() == 0, (proc.returncode, out[-300:])
assert b"waiting-frame" in since(), "the whole frame is repainted"
assert out.count(b"\x1b[>31u") == out.count(b"\x1b[<u")"#,
    );
}

/// During `io::input` the terminal is in line mode and Ctrl+Z is the shell's: the
/// stop must not pop the keyboard flags a second time, and the continue goes back to
/// line mode, so the line is still read as a line.
#[cfg(unix)]
#[test]
fn a_stop_during_a_line_read_resumes_the_line_read() {
    let exe = build_project(&temp_project(
        "rt_term_tstp_line",
        r#"
IMPORT io
IMPORT term

FUNC main AS Integer
  term::on()
  LET s AS String = io::input("name? ")
  term::off()
  io::print("got [" & s & "]")
  RETURN 0
END FUNC
"#,
    ));
    drive(
        &exe,
        &[],
        r#"until(b"name? ")
end = time.time() + 15
while mode() != "cooked" and time.time() < end:
    drain(0.02)
drain(0.2)
since()
send(b"\x1a")
assert stopped() == "SIGTSTP"
assert mode() == "cooked", mode()
assert b"\x1b[?1049l" in since()
cont()
assert mode() == "cooked", "the line read is still a line read: " + mode()
assert b"\x1b[?1049h" in since()
send(b"ab\r")
assert finish() == 0, (proc.returncode, out[-300:])
assert b"got [ab]" in out, out[-300:]
assert out.count(b"\x1b[>31u") == out.count(b"\x1b[<u")
assert mode() == "cooked", mode()"#,
    );
}

/// A sleep interrupted by the stop goes on after the continue.
#[cfg(unix)]
#[test]
fn a_sleeping_program_survives_a_stop() {
    let exe = sleeper("rt_term_tstp_sleep");
    drive(
        &exe,
        &[],
        r#"until(b"sleeping")
sig("TSTP")
assert stopped() == "SIGTSTP"
assert mode() == "cooked", mode()
cont()
assert finish() == 0, (proc.returncode, out[-300:])
assert b"woke" in out, out[-300:]"#,
    );
}

/// A program that never uses `term::` only gains the teardown on hang-up and quit.
#[cfg(unix)]
#[test]
fn a_program_without_term_stops_and_hangs_up_as_before() {
    let exe = build_project(&temp_project(
        "rt_plain_signals",
        r#"
IMPORT io
IMPORT os

FUNC main AS Integer
  io::print("ready")
  os::sleep(1500)
  io::print("woke")
  RETURN 0
END FUNC
"#,
    ));
    drive(
        &exe,
        &[],
        r#"until(b"ready")
since()
sig("TSTP")
assert stopped() == "SIGTSTP"
assert since() == b""
cont()
assert finish() == 0, proc.returncode
assert b"woke" in out"#,
    );
    drive(
        &exe,
        &[],
        r#"until(b"ready")
sig("HUP")
assert finish() == 129, proc.returncode"#,
    );
}
