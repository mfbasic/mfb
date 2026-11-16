//! bug-1771: a thread call accepts a handle expression of any shape the checker typed.
//!
//! `thread::waitFor`/`receive`/`accept` take their result type, and `send`/`receive`/
//! `transfer`/`accept` their parent/worker direction, from the handle argument's type.
//! That type came from `static_type_name`, whose call table named only a `List`
//! element and `thread::start`, so a `Map` element read (`collections::get(pool, k)`)
//! or a call returning `RES Thread …` (a project function, an imported package's)
//! died in native lowering with an unlocated internal error ("has no return type" /
//! "handle has unknown type"). Each program runs at `-O0` and `-O2` and must print
//! what the bound-handle spelling prints.

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

const SHAPES: &str = "IMPORT io
IMPORT thread
IMPORT collections

ISOLATED FUNC quick(w AS ThreadWorker OF String TO Integer, n AS Integer) AS Integer
  RETURN n
END FUNC

ISOLATED FUNC echo(w AS ThreadWorker OF String TO Integer, n AS Integer) AS Integer
  LET m AS String = thread::receive(w, 5000)
  thread::send(w, m & \"!\")
  RETURN n
END FUNC

FUNC makeThread AS RES Thread OF String TO Integer
  RES t AS Thread OF String TO Integer = thread::start(quick, 3)
  RETURN t
END FUNC

FUNC pick(pool AS List OF RES Thread OF String TO Integer) AS RES Thread OF String TO Integer
  RETURN collections::get(pool, 1)
END FUNC

FUNC main AS Integer
  MUT pool AS Map OF String TO RES Thread OF String TO Integer = Map OF String TO RES Thread OF String TO Integer { }
  pool = collections::set(pool, \"one\", thread::start(quick, 1))
  pool = collections::set(pool, \"two\", thread::start(echo, 2))
  thread::send(collections::get(pool, \"two\"), \"hi\")
  io::print(\"reply=\" & thread::receive(collections::get(pool, \"two\"), 5000))
  io::print(\"two=\" & toString(thread::waitFor(collections::get(pool, \"two\"))))
  io::print(\"one=\" & toString(thread::waitFor(collections::get(pool, \"one\"))))
  io::print(\"direct=\" & toString(thread::waitFor(makeThread())))
  MUT list AS List OF RES Thread OF String TO Integer = []
  list = collections::append(list, thread::start(quick, 10))
  list = collections::append(list, thread::start(quick, 11))
  io::print(\"picked=\" & toString(thread::waitFor(pick(list))))
  io::print(\"running=\" & toString(thread::isRunning(makeThread())))
  RETURN 0
END FUNC
";

const PACKAGE: &str = "IMPORT thread
EXPORT ISOLATED FUNC quick(w AS ThreadWorker OF String TO Integer, n AS Integer) AS Integer
  RETURN n * 2
END FUNC
EXPORT FUNC make(n AS Integer) AS RES Thread OF String TO Integer
  RES t AS Thread OF String TO Integer = thread::start(quick, n)
  RETURN t
END FUNC
";

const IMPORTER: &str = "IMPORT io
IMPORT thread
IMPORT fs
IMPORT collections
IMPORT thrpkg

ISOLATED FUNC bounce(w AS ThreadWorker OF String RES fs::File TO Integer, n AS Integer) AS Integer
  RES f AS fs::File = thread::accept(w, 5000)
  thread::transfer(w, f)
  RETURN n
END FUNC

FUNC main AS Integer
  io::print(\"package=\" & toString(thread::waitFor(thrpkg::make(21))))
  LET p = fs::tempDirectory() & \"/b1771.txt\"
  fs::writeText(p, \"line one\\n\")
  MUT pool AS Map OF String TO RES Thread OF String RES fs::File TO Integer = Map OF String TO RES Thread OF String RES fs::File TO Integer { }
  pool = collections::set(pool, \"w\", thread::start(bounce, 5))
  RES f AS fs::File = fs::open(p, \"read\")
  thread::transfer(collections::get(pool, \"w\"), f)
  RES g AS fs::File = thread::accept(collections::get(pool, \"w\"), 5000)
  io::print(\"bounced=\" & fs::readLine(g))
  io::print(\"w=\" & toString(thread::waitFor(collections::get(pool, \"w\"))))
  RETURN 0
END FUNC
";

fn run_exe(name: &str, exe: &Path) -> String {
    let out = Command::new(exe).output().expect("run the program");
    assert!(
        out.status.success(),
        "{name}: {}",
        common::exit_description(&out.status)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn a_map_element_or_a_call_result_is_a_thread_handle() {
    let project = common::temp_project("b1771_shapes", SHAPES);
    for level in ["0", "2"] {
        let exe = common::build_project_opt(&project, level);
        assert_eq!(
            run_exe("b1771_shapes", &exe),
            "reply=hi!\ntwo=2\none=1\ndirect=3\npicked=11\nrunning=TRUE\n",
            "-O{level}"
        );
    }
    let _ = fs::remove_dir_all(&project);
}

#[test]
fn an_imported_function_result_and_a_resource_plane_map_element_are_thread_handles() {
    let root = std::env::temp_dir().join(format!("mfb_b1771_pkg_{}", common::unique_nonce()));
    let (pkg, app) = (root.join("pkg"), root.join("app"));
    fs::create_dir_all(pkg.join("src")).expect("create package dir");
    fs::create_dir_all(app.join("src")).expect("create app dir");
    fs::write(
        pkg.join("project.json"),
        r#"{"name":"thrpkg","version":"0.1.0","mfb":"1.0","kind":"package","description":"threads","sources":[{"root":"src","role":"package","include":["**/*.mfb"]}]}"#,
    )
    .expect("write package manifest");
    fs::write(pkg.join("src/lib.mfb"), PACKAGE).expect("write package source");
    fs::write(
        app.join("project.json"),
        r#"{"name":"thrapp","version":"0.1.0","mfb":"1.0","kind":"executable","description":"app","sources":[{"root":"src","role":"main","include":["**/*.mfb"]}],"packages":[{"name":"thrpkg","version":"=0.1.0","source":"file:../pkg","direct":true,"requiredBy":[]}],"entry":"main","targets":["native"]}"#,
    )
    .expect("write app manifest");
    fs::write(app.join("src/main.mfb"), IMPORTER).expect("write app source");
    for level in ["0", "2"] {
        let exe = common::build_project_opt(&app, level);
        assert_eq!(
            run_exe("b1771_pkg", &exe),
            "package=42\nbounced=line one\nw=5\n",
            "-O{level}"
        );
    }
    let _ = fs::remove_dir_all(&root);
}
