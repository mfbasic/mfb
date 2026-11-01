//! Regression test for bug-1121: `thread::transfer` of a buffered `fs::File` keeps
//! the bytes still in its buffer.
//!
//! The moved handle starts unbuffered on the other side (its buffer lives in the
//! sender's arena), and the transfer used to drop what the sender had written but
//! not yet flushed: `fs::setBuffered(f, TRUE)`, `fs::writeAll(f,
//! "pending-before-transfer\n")`, transfer, the receiver writes `"worker\n"` and
//! closes — the file held only `"worker\n"`. The transfer now drains the buffer
//! first, with the drain `fs::close` uses, in both directions (parent → worker and
//! worker → parent).

#[path = "../common/mod.rs"]
mod common;

use std::fs;

#[test]
fn a_transferred_buffered_file_keeps_its_pending_bytes() {
    let dir = std::env::temp_dir().join(format!("mfb_bug1121_{}", common::unique_nonce()));
    fs::create_dir_all(&dir).expect("create fixture dir");
    let root = common::mfb_path_literal(&dir);
    let source = format!(
        r#"IMPORT io
IMPORT fs
IMPORT thread

ISOLATED FUNC sink(w AS ThreadWorker OF Nothing RES fs::File TO Integer, n AS Integer) AS Integer
  RES f AS fs::File = thread::accept(w)
  fs::writeAll(f, "worker\n")
  fs::close(f)
  RETURN n
END FUNC

ISOLATED FUNC source(w AS ThreadWorker OF Nothing RES fs::File TO Integer, p AS String) AS Integer
  RES f AS fs::File = fs::openFile(p, "w")
  fs::setBuffered(f, TRUE)
  fs::writeAll(f, "pending-before-transfer\n")
  thread::transfer(w, f)
  RETURN 1
END FUNC

FUNC toWorker(p AS String) AS String
  RES f AS fs::File = fs::openFile(p, "w")
  fs::setBuffered(f, TRUE)
  fs::writeAll(f, "pending-before-transfer\n")
  RES t AS Thread OF Nothing RES fs::File TO Integer = thread::start(sink, 1)
  thread::transfer(t, f)
  LET r AS Integer = thread::waitFor(t)
  RETURN fs::readText(p)
END FUNC

FUNC toParent(p AS String) AS String
  RES t AS Thread OF Nothing RES fs::File TO Integer = thread::start(source, p)
  RES f AS fs::File = thread::accept(t)
  fs::writeAll(f, "worker\n")
  fs::close(f)
  LET r AS Integer = thread::waitFor(t)
  RETURN fs::readText(p)
END FUNC

FUNC main() AS Nothing
  io::print("to worker: [" & toWorker("{root}/a.txt") & "]")
  io::print("to parent: [" & toParent("{root}/b.txt") & "]")
END FUNC
"#
    );
    let project = common::temp_project("bug1121_transfer_buffered_file", &source);
    let executable = common::build_project(&project);
    let output = common::run_with_stdin(&executable, b"");
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&project);
    assert_eq!(
        output,
        "to worker: [pending-before-transfer\nworker\n]\nto parent: [pending-before-transfer\nworker\n]\n",
        "the sender's pending bytes must reach the file before the receiver's"
    );
}
