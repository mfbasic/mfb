//! Regression test for bug-1622: `process::spawn` / `process::shell` cut an
//! argument, the program name, the shell command, the working directory, or an
//! environment name or value at an embedded NUL, and reported success.
//!
//! A C string cannot hold a NUL, so the host stops at the first one: the child
//! received a shorter string than the program passed (for `shell`, a different
//! command line: `"echo kept\0; echo dropped"` ran only `echo kept`). Every String
//! that becomes a C string for the child is now checked first, and one holding a
//! NUL is `ErrInvalidArgument` (77050002) before anything is spawned. A String
//! without one is passed exactly as before.

#[path = "../common/mod.rs"]
mod common;

#[cfg(unix)]
#[test]
fn an_embedded_nul_in_any_spawned_string_is_an_invalid_argument() {
    let source = r#"IMPORT io
IMPORT process

FUNC viaShell() AS String
  RES p = process::shell("echo kept\0; echo dropped") TRAP(e)
    RETURN "shell " & toString(e.code)
  END TRAP
  RETURN "shell ran " & process::receive(p)
END FUNC

FUNC viaArgv() AS String
  RES p = process::spawn(["printf", "[%s]", "a\0b", "c"]) TRAP(e)
    RETURN "argv " & toString(e.code)
  END TRAP
  RETURN "argv ran " & process::receive(p)
END FUNC

FUNC viaProgram() AS String
  RES p = process::spawn(["echo\0junk", "x"]) TRAP(e)
    RETURN "program " & toString(e.code)
  END TRAP
  RETURN "program ran " & process::receive(p)
END FUNC

FUNC viaCwd() AS String
  LET env AS Map OF String TO String = Map OF String TO String { "A" := "1" }
  RES p = process::spawn(["pwd"], "/tmp\0junk", env, FALSE) TRAP(e)
    RETURN "cwd " & toString(e.code)
  END TRAP
  RETURN "cwd ran " & process::receive(p)
END FUNC

FUNC viaEnvValue() AS String
  LET env AS Map OF String TO String = Map OF String TO String { "Z" := "a\0b" }
  RES p = process::spawn(["/usr/bin/env"], "", env, TRUE) TRAP(e)
    RETURN "env value " & toString(e.code)
  END TRAP
  RETURN "env value ran " & process::receive(p)
END FUNC

FUNC viaEnvName() AS String
  LET env AS Map OF String TO String = Map OF String TO String { "Z\0Y" := "v" }
  RES p = process::spawn(["/usr/bin/env"], "", env, TRUE) TRAP(e)
    RETURN "env name " & toString(e.code)
  END TRAP
  RETURN "env name ran " & process::receive(p)
END FUNC

FUNC viaClean() AS String
  RES p = process::spawn(["printf", "%s", "no nul here"]) TRAP(e)
    RETURN "clean " & toString(e.code)
  END TRAP
  RETURN "clean ran " & process::receive(p)
END FUNC

FUNC main() AS Nothing
  io::print(viaShell())
  io::print(viaArgv())
  io::print(viaProgram())
  io::print(viaCwd())
  io::print(viaEnvValue())
  io::print(viaEnvName())
  io::print(viaClean())
END FUNC
"#;
    let project = common::temp_project("bug1622_spawn_embedded_nul", source);
    let executable = common::build_project(&project);
    let output = std::process::Command::new(&executable)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the program");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().filter(|line| !line.is_empty()).collect();
    assert_eq!(
        lines,
        vec![
            "shell 77050002",
            "argv 77050002",
            "program 77050002",
            "cwd 77050002",
            "env value 77050002",
            "env name 77050002",
            "clean ran no nul here",
        ],
        "every String handed to a child must be refused with ErrInvalidArgument when \
         it holds a NUL, and passed unchanged otherwise; status {:?}",
        output.status
    );
}
