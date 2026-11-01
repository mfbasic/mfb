//! bug-1039: a call into an imported package has its declared return type
//! wherever the call appears. `ident(pA::make())`, with `ident OF T(x AS T) AS T`
//! a user template, infers `T = pA.Thing` exactly as a typed binding of the call
//! does; before the fix the monomorphizer typed only the project's own calls and
//! built-in members, so the argument was `Unknown` and the build failed naming
//! the instantiation `ident$Unknown`. Each case builds a real source-directory
//! package and an importer from source.

#[path = "../common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The bug document's package, plus an overload set over two of its types.
const PA_SRC: &str = "EXPORT TYPE Thing
  n AS Integer
END TYPE
EXPORT TYPE Other
  s AS String
END TYPE
EXPORT FUNC make() AS Thing
  RETURN Thing[11]
END FUNC
EXPORT FUNC show(t AS Thing) AS String
  RETURN \"thing\"
END FUNC
EXPORT FUNC show(o AS Other) AS String
  RETURN \"other\"
END FUNC
";

/// A project with the given `src/` files that depends on the source package
/// `pA` (`file:packages/pA`).
fn importer(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = common::temp_project(name, "");
    fs::remove_file(root.join("src").join("main.mfb")).expect("remove placeholder");
    for (file, source) in files {
        fs::write(root.join("src").join(file), source).expect("write source");
    }
    let package = root.join("packages").join("pA");
    fs::create_dir_all(package.join("src")).expect("package src dir");
    fs::write(
        package.join("project.json"),
        "{\"name\":\"pA\",\"version\":\"0.1.0\",\"mfb\":\"1.0\",\"kind\":\"package\",\
         \"description\":\"bug-1039 fixture package\",\
         \"sources\":[{\"root\":\"src\",\"role\":\"lib\",\"include\":[\"**/*.mfb\"]}],\
         \"targets\":[\"native\"]}\n",
    )
    .expect("write package manifest");
    fs::write(package.join("src").join("lib.mfb"), PA_SRC).expect("write package source");
    let manifest = root.join("project.json");
    let text = fs::read_to_string(&manifest).expect("read project.json");
    let text = text.replacen(
        "\"targets\":[\"native\"]",
        "\"targets\":[\"native\"],\"packages\":[{\"name\":\"pA\",\"version\":\"=0.1.0\",\
         \"source\":\"file:packages/pA\",\"direct\":true,\"requiredBy\":[]}]",
        1,
    );
    fs::write(&manifest, text).expect("write project.json");
    root
}

fn run(project: &Path) -> String {
    let exe = common::build_project(project);
    let output = Command::new(&exe).output().expect("run program");
    assert!(output.status.success(), "program failed: {output:?}");
    String::from_utf8(output.stdout).expect("utf8 stdout")
}

const IDENT_SRC: &str = "FUNC ident OF T(x AS T) AS T
  RETURN x
END FUNC
FUNC fromA() AS String
  RETURN \"a\"
END FUNC
";

const MAIN_SRC: &str = "IMPORT io
FUNC main AS Integer
  io::print(fromA() & toString(fromZ()))
  RETURN 0
END FUNC
";

/// The bug document's project: the template is declared in one file and called
/// with a direct imported-package call in another.
#[test]
fn template_infers_type_param_from_direct_imported_call() {
    let project = importer(
        "bug1039_direct",
        &[
            ("a.mfb", IDENT_SRC),
            (
                "z.mfb",
                "IMPORT pA
FUNC fromZ() AS Integer
  LET t AS pA::Thing = ident(pA::make())
  RETURN t.n
END FUNC
",
            ),
            ("main.mfb", MAIN_SRC),
        ],
    );
    assert_eq!(run(&project), "a11\n");
}

/// An un-annotated binding takes the imported call's return type, so passing
/// the binding infers `T` too.
#[test]
fn template_infers_type_param_from_untyped_binding_of_imported_call() {
    let project = importer(
        "bug1039_binding",
        &[
            ("a.mfb", IDENT_SRC),
            (
                "z.mfb",
                "IMPORT pA
FUNC fromZ() AS Integer
  LET m = pA::make()
  LET t AS pA::Thing = ident(m)
  RETURN t.n
END FUNC
",
            ),
            ("main.mfb", MAIN_SRC),
        ],
    );
    assert_eq!(run(&project), "a11\n");
}

/// The same typing selects an imported overload: the argument is a `pA.Thing`,
/// not an `Unknown` that matches every nominal overload.
#[test]
fn imported_overload_selected_by_imported_call_argument() {
    let project = importer(
        "bug1039_overload",
        &[(
            "main.mfb",
            "IMPORT io
IMPORT pA
FUNC main AS Integer
  io::print(pA::show(pA::make()))
  RETURN 0
END FUNC
",
        )],
    );
    assert_eq!(run(&project), "thing\n");
}
