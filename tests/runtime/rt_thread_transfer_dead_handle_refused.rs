//! bug-1770: `thread::transfer` of a handle that is already moved or closed fails the
//! SENDER, before anything is enqueued.
//!
//! A handle an untracked alias (a parameter) already transferred carries `moved|closed`,
//! and one an alias closed carries `closed`. The transfer used to copy that record onto
//! the resource queue anyway, the call returned normally, and the receiver's `accept`
//! returned a dead handle whose first use failed. Now the transfer reports
//! `ErrResourceMoved` (77030009) / `ErrResourceClosed` (77030004), as every other
//! operation on such a handle does, and the receiver only ever accepts live handles:
//! a bare `fs::File` moved or closed through an alias, a `List OF RES` element, a
//! resource union, a nested `Thread`, and a worker transferring to its parent. Each
//! program runs at `-O0` and `-O2`.

#[path = "../common/mod.rs"]
mod common;

use std::process::Command;

const PARENT_SIDE: &str = "IMPORT io
IMPORT thread
IMPORT fs
IMPORT tcp
IMPORT collections

UNION Stream
  fs::File
  tcp::Listener
END UNION

ISOLATED FUNC takeFiles(w AS ThreadWorker OF String RES fs::File TO Integer, n AS String) AS Integer
  MUT got = 0
  WHILE TRUE
    RES f AS fs::File = thread::accept(w, 2000) TRAP(e)
      RETURN got
    END TRAP
    LET line AS String = fs::readLine(f) TRAP(e)
      RETURN 100 + got
    END TRAP
    got = got + 1
  END WHILE
  RETURN got
END FUNC

ISOLATED FUNC takeStreams(w AS ThreadWorker OF String RES Stream TO Integer, n AS String) AS Integer
  MUT got = 0
  WHILE TRUE
    RES s AS Stream = thread::accept(w, 2000) TRAP(e)
      RETURN got
    END TRAP
    MATCH s
      CASE fs::File(f)
        LET line AS String = fs::readLine(f) TRAP(e)
          RETURN 100 + got
        END TRAP
      CASE tcp::Listener(l)
        got = got + 0
    END MATCH
    got = got + 1
  END WHILE
  RETURN got
END FUNC

FUNC xferFile(t AS Thread OF String RES fs::File TO Integer, f AS fs::File) AS Nothing
  thread::transfer(t, f)
END FUNC

FUNC closeFile(f AS fs::File) AS Nothing
  fs::close(f)
END FUNC

FUNC xferStream(t AS Thread OF String RES Stream TO Integer, s AS Stream) AS Nothing
  thread::transfer(t, s)
END FUNC

FUNC main AS Integer
  LET p = fs::tempDirectory() & \"/b1770.txt\"
  fs::writeText(p, \"hello\\n\")
  RES ft AS Thread OF String RES fs::File TO Integer = thread::start(takeFiles, \"x\")
  RES f AS fs::File = fs::open(p, \"read\")
  xferFile(ft, f)
  xferFile(ft, f) TRAP(e)
    io::print(\"moved file: \" & toString(e.code))
    RECOVER
  END TRAP
  RES g AS fs::File = fs::open(p, \"read\")
  closeFile(g)
  thread::transfer(ft, g) TRAP(e)
    io::print(\"closed file: \" & toString(e.code))
    RECOVER
  END TRAP
  MUT pool AS List OF RES fs::File = []
  RES h AS fs::File = fs::open(p, \"read\")
  pool = collections::append(pool, h)
  xferFile(ft, collections::get(pool, 0))
  thread::transfer(ft, collections::get(pool, 0)) TRAP(e)
    io::print(\"moved element: \" & toString(e.code))
    RECOVER
  END TRAP
  io::print(\"file worker accepted \" & toString(thread::waitFor(ft)))
  RES st AS Thread OF String RES Stream TO Integer = thread::start(takeStreams, \"y\")
  RES s AS Stream = fs::open(p, \"read\")
  xferStream(st, s)
  thread::transfer(st, s) TRAP(e)
    io::print(\"moved union: \" & toString(e.code))
    RECOVER
  END TRAP
  io::print(\"stream worker accepted \" & toString(thread::waitFor(st)))
  RETURN 0
END FUNC
";

const NESTED_AND_WORKER_SIDE: &str = "IMPORT io
IMPORT thread
IMPORT fs

ISOLATED FUNC quick(w AS ThreadWorker OF String TO Integer, n AS String) AS Integer
  RETURN 7
END FUNC

ISOLATED FUNC takeThreads(w AS ThreadWorker OF String RES Thread OF String TO Integer TO Integer, n AS String) AS Integer
  MUT got = 0
  WHILE TRUE
    RES t AS Thread OF String TO Integer = thread::accept(w, 2000) TRAP(e)
      RETURN got
    END TRAP
    LET r AS Integer = thread::waitFor(t) TRAP(e)
      RETURN 100 + got
    END TRAP
    got = got + 1
  END WHILE
  RETURN got
END FUNC

FUNC closeFile(f AS fs::File) AS Nothing
  fs::close(f)
END FUNC

ISOLATED FUNC sendBack(w AS ThreadWorker OF String RES fs::File TO Integer, p AS String) AS Integer
  RES f AS fs::File = fs::open(p, \"read\")
  closeFile(f)
  thread::transfer(w, f) TRAP(e)
    RETURN e.code
  END TRAP
  RETURN 0
END FUNC

FUNC xferThread(t AS Thread OF String RES Thread OF String TO Integer TO Integer, x AS Thread OF String TO Integer) AS Nothing
  thread::transfer(t, x)
END FUNC

FUNC main AS Integer
  RES tt AS Thread OF String RES Thread OF String TO Integer TO Integer = thread::start(takeThreads, \"x\")
  RES q AS Thread OF String TO Integer = thread::start(quick, \"q\")
  xferThread(tt, q)
  thread::transfer(tt, q) TRAP(e)
    io::print(\"moved thread: \" & toString(e.code))
    RECOVER
  END TRAP
  io::print(\"thread worker accepted \" & toString(thread::waitFor(tt)))
  LET p = fs::tempDirectory() & \"/b1770q.txt\"
  fs::writeText(p, \"hello\\n\")
  RES back AS Thread OF String RES fs::File TO Integer = thread::start(sendBack, p)
  io::print(\"worker closed file: \" & toString(thread::waitFor(back)))
  RES none AS fs::File = thread::accept(back, 100) TRAP(e)
    io::print(\"parent accept: \" & toString(e.code))
    RETURN 0
  END TRAP
  io::print(\"parent got a handle\")
  RETURN 0
END FUNC
";

fn run(name: &str, source: &str, level: &str) -> String {
    let project = common::temp_project(name, source);
    let exe = common::build_project_opt(&project, level);
    let out = Command::new(&exe).output().expect("run the program");
    let _ = std::fs::remove_dir_all(&project);
    assert!(
        out.status.success(),
        "{name} -O{level}: {}",
        common::exit_description(&out.status)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn a_transfer_of_a_moved_or_closed_handle_fails_the_sender() {
    for level in ["0", "2"] {
        assert_eq!(
            run("b1770_parent_side", PARENT_SIDE, level),
            "moved file: 77030009\n\
             closed file: 77030004\n\
             moved element: 77030009\n\
             file worker accepted 2\n\
             moved union: 77030009\n\
             stream worker accepted 1\n",
            "-O{level}"
        );
        assert_eq!(
            run(
                "b1770_nested_and_worker_side",
                NESTED_AND_WORKER_SIDE,
                level
            ),
            "moved thread: 77030009\n\
             thread worker accepted 1\n\
             worker closed file: 77030004\n\
             parent accept: 77050004\n",
            "-O{level}"
        );
    }
}
