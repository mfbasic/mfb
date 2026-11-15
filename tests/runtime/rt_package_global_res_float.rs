//! bug-1844: a package function that floats a freshly produced resource into
//! one of the package's own module-level collections (a `List OF RES`, a list of
//! records holding a `RES`, a list of closures carrying one) must build in the
//! IMPORTER and hand the resource to the merged package's module owner, exactly
//! as the same source does in-project: closed once at teardown, its buffered
//! bytes flushed. Before the fix every importer build died with the internal
//! error "floats to 'cache', which has no owned-list for it": package merging
//! qualified the global (`<id>.<package>.cache`) but not the float target name in
//! the function's `resource_owners`.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::fs;

const PACKAGE_MFB: &str = r#"IMPORT fs
IMPORT collections

TYPE H
  f AS RES fs::File
END TYPE

MUT cache AS List OF RES fs::File = []
EXPORT MUT shared AS List OF RES fs::File = []
MUT holders AS List OF H = []
MUT handlers AS List OF FUNC(String) AS Nothing = []

EXPORT FUNC cacheOpen(path AS String) AS Integer
  RES f AS fs::File = fs::openFile(path, "w")
  fs::setBuffered(f, TRUE)
  fs::writeAll(f, "cached " & path)
  cache = collections::append(cache, f)
  RETURN len(cache)
END FUNC

EXPORT FUNC sharedOpen(path AS String) AS Integer
  RES f AS fs::File = fs::openFile(path, "w")
  fs::setBuffered(f, TRUE)
  fs::writeAll(f, "shared " & path)
  shared = collections::append(shared, f)
  RETURN len(shared)
END FUNC

EXPORT FUNC holderOpen(path AS String) AS Integer
  RES f AS fs::File = fs::openFile(path, "w")
  fs::setBuffered(f, TRUE)
  fs::writeAll(f, "held " & path)
  holders = collections::append(holders, H[f])
  RETURN len(holders)
END FUNC

EXPORT FUNC handlerOpen(path AS String) AS Integer
  RES f AS fs::File = fs::openFile(path, "w")
  fs::setBuffered(f, TRUE)
  handlers = collections::append(handlers, LAMBDA(s AS String) -> fs::writeAll(f, s))
  RETURN len(handlers)
END FUNC

EXPORT FUNC handlerSay(s AS String) AS Nothing
  FOR EACH h IN handlers
    h(s)
  NEXT
END FUNC
"#;

#[test]
fn a_package_function_floating_a_resource_into_a_package_global_builds_in_the_importer() {
    let root = std::env::temp_dir().join(format!("mfb_bug1844_{}", common::unique_nonce()));
    let package = root.join("packages").join("cachepkg");
    fs::create_dir_all(package.join("src")).expect("create package");
    fs::create_dir_all(root.join("src")).expect("create importer");
    let out = root.join("out");
    fs::create_dir_all(&out).expect("create output dir");
    fs::write(
        package.join("project.json"),
        r#"{"name":"cachepkg","version":"0.1.0","mfb":"1.0","kind":"package","description":"bug-1844 probe package: module-level resource collections.","sources":[{"root":"src","role":"lib","include":["**/*.mfb"]}],"targets":["native"]}"#,
    )
    .expect("write package project.json");
    fs::write(package.join("src/lib.mfb"), PACKAGE_MFB).expect("write package source");
    fs::write(
        root.join("project.json"),
        r#"{"name":"cacheapp","version":"0.1.0","mfb":"1.0","kind":"executable","entry":"main","sources":[{"root":"src","role":"main","include":["**/*.mfb"]}],"packages":[{"name":"cachepkg","version":"=0.1.0","source":"file:packages/cachepkg","direct":true,"requiredBy":[]}],"targets":["native"]}"#,
    )
    .expect("write importer project.json");
    let path = |name: &str| common::mfb_path_literal(&out.join(name));
    let main = format!(
        r#"IMPORT io
IMPORT cachepkg

FUNC main() AS Integer
  io::print("cache " & toString(cachepkg::cacheOpen("{c1}")) & " " & toString(cachepkg::cacheOpen("{c2}")))
  io::print("shared " & toString(cachepkg::sharedOpen("{s1}")) & " " & toString(len(cachepkg::shared)))
  io::print("holders " & toString(cachepkg::holderOpen("{h1}")))
  io::print("handlers " & toString(cachepkg::handlerOpen("{l1}")))
  cachepkg::handlerSay("said")
  RETURN 0
END FUNC
"#,
        c1 = path("ca1.txt"),
        c2 = path("ca2.txt"),
        s1 = path("sh1.txt"),
        h1 = path("ho1.txt"),
        l1 = path("la1.txt"),
    );
    fs::write(root.join("src/main.mfb"), main).expect("write importer source");

    let executable = common::build_project(&root);
    let run = std::process::Command::new(&executable)
        .output()
        .expect("run the importer");
    assert!(
        run.status.success(),
        "importer exited {}: stderr {}",
        common::exit_description(&run.status),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stderr), "");
    assert_eq!(
        String::from_utf8_lossy(&run.stdout)
            .lines()
            .collect::<Vec<_>>(),
        vec!["cache 1 2", "shared 1 1", "holders 1", "handlers 1"]
    );
    // Each buffered file was flushed by its one close at the module owner's
    // teardown, after `main` returned.
    let read = |name: &str| fs::read_to_string(out.join(name)).expect("read output file");
    assert_eq!(
        read("ca1.txt"),
        format!("cached {}", out.join("ca1.txt").display())
    );
    assert_eq!(
        read("ca2.txt"),
        format!("cached {}", out.join("ca2.txt").display())
    );
    assert_eq!(
        read("sh1.txt"),
        format!("shared {}", out.join("sh1.txt").display())
    );
    assert_eq!(
        read("ho1.txt"),
        format!("held {}", out.join("ho1.txt").display())
    );
    assert_eq!(read("la1.txt"), "said");
}
