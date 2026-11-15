//! bug-1784: under `term::on`, `io::input(prompt)` writes its prompt through the
//! surface at the term cursor and presents it, and after the cooked read the next
//! `term::sync` repaints every cell, so neither the prompt nor the terminal's echo of
//! the typed line outlives the frame that replaced them.
//!
//! The program runs on a pty, and a small screen model (cursor moves, erase, text,
//! CR/LF — what the term presenter and the line discipline's echo emit) replays the
//! bytes it wrote. The screen is read at the moment the program leaves the alternate
//! screen (`ESC [ ? 1049 l`), which is the last frame the program showed.

#[path = "../common/mod.rs"]
mod common;
use common::*;
use std::process::Command;

/// Run `exe` on a 24x80 pty, type `typed` once the prompt is on screen and the
/// terminal is back in line mode, and return the alternate screen's rows as they
/// stood when the program left it, then a `--` line and the text printed after.
#[cfg(unix)]
fn screen_after_input(exe: &std::path::Path, prompt: &str, typed: &[u8]) -> String {
    let script = r#"import fcntl, os, pty, re, select, struct, subprocess, sys, termios, time
prompt = sys.argv[2].encode()
typed = bytes.fromhex(sys.argv[3])
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
probe = os.dup(slave)
proc = subprocess.Popen([sys.argv[1]], stdin=slave, stdout=slave, stderr=slave, close_fds=True)
os.close(slave)
out = b""
def drain(t):
    global out
    end = time.time() + t
    while time.time() < end:
        r, _, _ = select.select([master], [], [], 0.01)
        if r:
            try:
                out += os.read(master, 4096)
            except OSError:
                return
deadline = time.time() + 10
while prompt not in out and time.time() < deadline:
    drain(0.02)
while not (termios.tcgetattr(probe)[3] & termios.ICANON) and time.time() < deadline:
    time.sleep(0.001)
os.write(master, typed)
deadline = time.time() + 10
while proc.poll() is None and time.time() < deadline:
    drain(0.05)
drain(0.1)
if proc.poll() is None:
    proc.kill()
    sys.exit(124)
os.close(probe)
rows = [[" "] * 80 for _ in range(24)]
r = c = 0
shown = None
i = 0
token = re.compile(rb"\x1b\[([?0-9;]*)([A-Za-z])")
while i < len(out):
    m = token.match(out, i)
    if m:
        params, final = m.group(1).decode(), m.group(2).decode()
        if final == "H":
            parts = [p for p in params.split(";") if p]
            r = int(parts[0]) - 1 if parts else 0
            c = int(parts[1]) - 1 if len(parts) > 1 else 0
        elif final == "J" and params == "2":
            rows = [[" "] * 80 for _ in range(24)]
        elif final == "l" and params == "?1049":
            shown = ["".join(row).rstrip() for row in rows]
        i = m.end()
        continue
    b = out[i]
    if b == 0x0D:
        c = 0
    elif b == 0x0A:
        r = min(r + 1, 23)
    elif b >= 0x20 and b != 0x7F:
        if c < 80:
            rows[r][c] = chr(b)
        c += 1
    i += 1
tail = out.split(b"\x1b[?1049l")[-1].decode("utf-8", "replace")
sys.stdout.write("\n".join("%2d|%s" % (n, row) for n, row in enumerate(shown or [])) + "\n--\n" + tail)
sys.exit(proc.wait())"#;
    let hex: String = typed.iter().map(|b| format!("{b:02x}")).collect();
    let output = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(exe)
        .arg(prompt)
        .arg(hex)
        .output()
        .expect("run pty driver");
    assert!(
        output.status.success(),
        "pty run failed ({:?}): {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

/// The doc's first shape: the prompt and the echoed `bob` sat on row 4 through a
/// `term::clear()` + `term::sync()`, because the presenter's baseline never saw them.
#[cfg(unix)]
#[test]
fn the_prompt_and_echo_do_not_survive_clear_and_sync() {
    let exe = build_project(&temp_project(
        "rt_term_input_clear",
        r#"
IMPORT term
IMPORT io

FUNC main() AS Nothing
  term::on()
  term::drawText(0, 0, "title line")
  term::drawText(3, 0, "Enter your name below")
  term::moveTo(4, 0)
  term::sync()
  LET a AS String = io::input("name? ")
  term::drawText(6, 0, "hello " & a)
  term::sync()
  term::clear()
  term::drawText(0, 0, "title line")
  term::drawText(3, 0, "Enter your name below")
  term::sync()
  term::off()
  io::print("a=[" & a & "]")
END FUNC
"#,
    ));
    let out = screen_after_input(&exe, "name? ", b"bob\r");
    assert!(out.contains(" 0|title line\n"), "{out}");
    assert!(out.contains(" 3|Enter your name below\n"), "{out}");
    assert!(
        out.contains(" 4|\n"),
        "row 4 kept the prompt or the echo:\n{out}"
    );
    assert!(out.contains(" 6|\n"), "row 6 kept the greeting:\n{out}");
    assert!(out.contains("a=[bob]"), "{out}");
}

/// The doc's second shape: after `moveTo(3, 0)` with no `sync`, the prompt went to
/// the physical cursor (row 0, over the text there) instead of the term cursor.
#[cfg(unix)]
#[test]
fn the_prompt_lands_at_the_term_cursor() {
    let exe = build_project(&temp_project(
        "rt_term_input_cursor",
        r#"
IMPORT term
IMPORT io

FUNC main() AS Nothing
  term::on()
  term::drawText(0, 0, "AAAAAAAAAA")
  term::sync()
  term::moveTo(3, 0)
  LET a AS String = io::input("name? ")
  term::sync()
  term::off()
  io::print("a=[" & a & "]")
END FUNC
"#,
    ));
    let out = screen_after_input(&exe, "name? ", b"bob\r");
    assert!(
        out.contains(" 0|AAAAAAAAAA\n"),
        "row 0 was written over:\n{out}"
    );
    assert!(
        out.contains(" 3|name?\n"),
        "the prompt is not on row 3, or the echo survived the sync:\n{out}"
    );
    assert!(out.contains("a=[bob]"), "{out}");
}
