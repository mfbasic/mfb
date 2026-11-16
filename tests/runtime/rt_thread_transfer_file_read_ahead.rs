//! Regression test for bug-1627: `thread::transfer` of an `fs::File` after
//! `fs::readLine` lost the read-ahead.
//!
//! `fs::readLine` reads a block and hands lines out of it, so after one line the
//! descriptor sits at the end of the block. The transfer handed the descriptor
//! over without giving the unread part of the block back, and the receiver's
//! first read started past bytes nobody had read (here: `ErrEndOfFile` instead of
//! `line2`). The transfer now rewinds the descriptor by the unconsumed read-ahead
//! first — the reconcile `fs::readAll` already runs — so the receiver reads the
//! next line, in both directions and for an `fs::openData` handle too. A file
//! that cannot seek back (a FIFO) cannot be handed over once read ahead: the
//! transfer raises `ErrReadFailed` and the sender keeps the handle with nothing
//! lost.

#[path = "../common/mod.rs"]
mod common;

use std::process::{Command, Stdio};

fn run(project: &std::path::Path) -> (String, std::process::ExitStatus) {
    let executable = common::build_project(project);
    let output = Command::new(&executable)
        .current_dir(project)
        .stdin(Stdio::null())
        .output()
        .expect("run the program");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.status,
    )
}

#[test]
fn a_file_transferred_after_read_line_continues_at_the_next_line() {
    let source = r#"IMPORT io
IMPORT fs
IMPORT thread

ISOLATED FUNC reader(w AS ThreadWorker OF RES fs::File TO String, n AS Integer) AS String
  RES f AS fs::File = thread::accept(w)
  LET a AS String = fs::readLine(f)
  LET b AS String = fs::readLine(f)
  RETURN a & "," & b
END FUNC

ISOLATED FUNC giver(w AS ThreadWorker OF RES fs::File TO String, n AS Integer) AS String
  RES f AS fs::File = fs::open("ra2.txt", "r")
  LET first AS String = fs::readLine(f)
  thread::transfer(w, f)
  RETURN first
END FUNC

FUNC main() AS Nothing
  fs::writeText("ra.txt", "line1\nline2\nline3\n")
  fs::writeText("ra2.txt", "back1\nback2\nback3\n")
  RES t AS Thread OF RES fs::File TO String = thread::start(reader, 1)
  RES f AS fs::File = fs::open("ra.txt", "r")
  io::print("main read " & fs::readLine(f))
  thread::transfer(t, f)
  io::print("worker read " & thread::waitFor(t))
  RES d AS Thread OF RES fs::File TO String = thread::start(reader, 2)
  RES m AS fs::File = fs::openData("data1\ndata2\ndata3\n", "r")
  io::print("main read " & fs::readLine(m))
  thread::transfer(d, m)
  io::print("worker read " & thread::waitFor(d))
  RES g AS Thread OF RES fs::File TO String = thread::start(giver, 3)
  RES h AS fs::File = thread::accept(g)
  io::print("worker read " & thread::waitFor(g))
  io::print("main read " & fs::readLine(h))
END FUNC
"#;
    let project = common::temp_project("bug1627_transfer_read_ahead", source);
    let (stdout, status) = run(&project);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        vec![
            "main read line1",
            "worker read line2,line3",
            "main read data1",
            "worker read data2,data3",
            "worker read back1",
            "main read back2",
        ],
        "a File handed over after fs::readLine must continue at the next line; status {status:?}"
    );
    assert!(status.success(), "status {status:?}");
}

#[cfg(unix)]
#[test]
fn a_read_ahead_fifo_is_refused_and_kept_by_the_sender() {
    let dir = std::env::temp_dir().join(format!("mfb_bug1627_fifo_{}", common::unique_nonce()));
    std::fs::create_dir_all(&dir).expect("create the fifo directory");
    let fifo = dir.join("lines.fifo");
    let c_path = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).expect("fifo path");
    // SAFETY: `mkfifo` on a NUL-terminated path this test owns.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0, "mkfifo");
    let source = format!(
        r#"IMPORT io
IMPORT fs
IMPORT thread

ISOLATED FUNC reader(w AS ThreadWorker OF RES fs::File TO String, n AS Integer) AS String
  RES f AS fs::File = thread::accept(w)
  RETURN fs::readLine(f)
END FUNC

FUNC main() AS Nothing
  RES t AS Thread OF RES fs::File TO String = thread::start(reader, 1)
  RES f AS fs::File = fs::open("{path}", "r")
  io::print("main read " & fs::readLine(f))
  thread::transfer(t, f) TRAP(e)
    io::print("transfer " & toString(e.code))
    io::print("main still reads " & fs::readLine(f))
    RECOVER
  END TRAP
  thread::cancel(t)
END FUNC
"#,
        path = common::mfb_path_literal(&fifo)
    );
    let project = common::temp_project("bug1627_transfer_fifo", &source);
    let executable = common::build_project(&project);
    let writer_path = fifo.clone();
    // The writer blocks in `open` until the program opens the FIFO for reading,
    // then writes both lines in one `write` and closes, so the program's first
    // `readLine` reads the second line ahead.
    let writer = std::thread::spawn(move || {
        std::fs::write(&writer_path, b"fifo1\nfifo2\n").expect("write the fifo");
    });
    let output = Command::new(&executable)
        .stdin(Stdio::null())
        .output()
        .expect("run the program");
    writer.join().expect("fifo writer");
    let stdout = String::from_utf8_lossy(&output.stdout);
    // ErrReadFailed is 77020001.
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        vec![
            "main read fifo1",
            "transfer 77020001",
            "main still reads fifo2"
        ],
        "a read-ahead FIFO must be refused with ErrReadFailed and keep its bytes; status {:?}",
        output.status
    );
}
