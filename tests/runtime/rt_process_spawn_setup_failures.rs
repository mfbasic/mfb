//! bug-1621: `process::spawn(args, cwd, env, envReplace)` must not run a child
//! it could not set up. A `cwd` the child cannot enter (missing, a regular file,
//! not searchable) is `ErrSpawnFailed`, reported over the exec-failure
//! self-pipe, and no child program runs — the child used to ignore `chdir`'s
//! result and exec in the PARENT's directory. An environment name the host
//! cannot represent (empty, or containing `=`) is `ErrInvalidArgument`, refused
//! before the fork — the child used to drop it silently. An empty `cwd` still
//! inherits the parent's directory, and a valid `cwd`/env still apply.

#![cfg(unix)]

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

const ERR_SPAWN_FAILED: &str = "77080001";
const ERR_INVALID_ARGUMENT: &str = "77050002";

#[test]
fn spawn_refuses_an_unusable_cwd_and_an_unrepresentable_env_name() {
    let scratch = std::env::temp_dir().join(format!("b1621_{}", common::unique_nonce()));
    let good = scratch.join("good");
    let file = scratch.join("plain-file");
    let noperm = scratch.join("noperm");
    fs::create_dir_all(&good).expect("make good dir");
    fs::create_dir_all(&noperm).expect("make noperm dir");
    fs::write(&file, "x").expect("make plain file");
    fs::set_permissions(&noperm, fs::Permissions::from_mode(0o000)).expect("chmod 000");
    let marker = scratch.join("ran-marker");

    let lit = |p: &std::path::Path| common::mfb_path_literal(p);
    let source = format!(
        r#"IMPORT io
IMPORT process
IMPORT strings

FUNC trySpawn(args AS List OF String, dir AS String, env AS Map OF String TO String, replace AS Boolean) AS String
  RES p = process::spawn(args, dir, env, replace)
  RETURN "ran [" & strings::trim(process::receive(p)) & "]"
  TRAP(e)
    RETURN "raised " & toString(e.code)
  END TRAP
END FUNC

FUNC main() AS Nothing
  LET none AS Map OF String TO String = Map OF String TO String {{}}
  LET touch AS List OF String = ["/bin/sh", "-c", "pwd; : > {marker}"]
  io::print("missing " & trySpawn(touch, "/no/such/dir-b1621", none, FALSE))
  io::print("file " & trySpawn(touch, "{file}", none, FALSE))
  io::print("noperm " & trySpawn(touch, "{noperm}", none, FALSE))
  io::print("good " & trySpawn(["/bin/pwd"], "{good}", none, FALSE))
  io::print("inherit " & trySpawn(["/bin/sh", "-c", "echo inherit-ok"], "", none, FALSE))
  io::print("eqname " & trySpawn(["/usr/bin/env"], "", Map OF String TO String {{ "A=B" := "1" }}, TRUE))
  io::print("emptyname " & trySpawn(["/usr/bin/env"], "", Map OF String TO String {{ "" := "2" }}, TRUE))
  io::print("goodname " & trySpawn(["/usr/bin/env"], "", Map OF String TO String {{ "Y" := "2" }}, TRUE))
END FUNC
"#,
        marker = marker.display(),
        file = lit(&file),
        noperm = lit(&noperm),
        good = lit(&good),
    );
    let project = common::temp_project("process_spawn_setup_failures", &source);
    let executable = common::build_project(&project);
    let (status, stdout, stderr) = common::run_capture_with_env(&executable, &[]);
    let _ = fs::set_permissions(&noperm, fs::Permissions::from_mode(0o755));
    let marker_exists = marker.exists();
    let good_canon = fs::canonicalize(&good).expect("canonicalize good");
    let _ = fs::remove_dir_all(&scratch);
    let _ = fs::remove_dir_all(&project);
    assert_eq!(
        status, 0,
        "program failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    let line = |tag: &str| -> String {
        stdout
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{tag} ")))
            .unwrap_or_else(|| panic!("no `{tag}` line:\n{stdout}"))
            .to_string()
    };
    for tag in ["missing", "file", "noperm"] {
        assert_eq!(
            line(tag),
            format!("raised {ERR_SPAWN_FAILED}"),
            "cwd `{tag}`: a directory the child cannot enter is ErrSpawnFailed\n{stdout}"
        );
    }
    assert!(
        !marker_exists,
        "no child program may run when its cwd cannot be entered\n{stdout}"
    );
    let good_line = line("good");
    assert!(
        good_line == format!("ran [{}]", good_canon.display())
            || good_line == format!("ran [{}]", good.display()),
        "a valid cwd applies: {good_line:?}"
    );
    assert_eq!(line("inherit"), "ran [inherit-ok]");
    for tag in ["eqname", "emptyname"] {
        assert_eq!(
            line(tag),
            format!("raised {ERR_INVALID_ARGUMENT}"),
            "env `{tag}`: an unrepresentable name is ErrInvalidArgument\n{stdout}"
        );
    }
    assert_eq!(line("goodname"), "ran [Y=2]");
}
