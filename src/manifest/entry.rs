use std::collections::HashMap;
use std::path::Path;
use tinyjson::JsonValue;

use crate::hir::{HirItem, HirProject};
use crate::ir;
use crate::rules;
use crate::types::ParameterType;

use super::{entry_point, project_kind};

/// Validate the executable entry point against the manifest, on the concrete
/// [`HirProject`] (plan-106-D).
///
/// Both type facts it needs — the return type and the lone `args` parameter's
/// type — are read as [`ParameterType`] values, so the two literal spellings
/// this used to compare against (`"Integer"`, `"List OF String"`) are gone.
///
/// A function is the entry candidate by the name its source declared
/// ([`crate::hir::HirFunction::declared_name`], bug-924), never by its concrete
/// name: the monomorphizer renames every overload of `main` (`main$…`) and
/// `scope_privates` file-scopes a `PRIVATE main`, so matching `name` saw neither
/// and reported a declared `main` as missing. The resolved [`ir::EntryPoint`]
/// names the concrete function, which for the one accepted declaration is the
/// symbol the runtime entry calls.
pub(crate) fn validate_entry_point(
    project_dir: &Path,
    manifest: &HashMap<String, JsonValue>,
    hir: &HirProject,
) -> Result<Option<ir::EntryPoint>, ()> {
    let kind = project_kind(manifest);
    if kind == "package" {
        return Ok(None);
    }

    let entry = entry_point(manifest);
    let mut matches = Vec::new();

    for file in &hir.files {
        for item in &file.items {
            let HirItem::Function(function) = item else {
                continue;
            };
            if function.declared_name != entry {
                continue;
            }

            // The runtime calls the entry from outside every source file, and
            // `PRIVATE` means nothing outside its file does.
            if function.visibility == crate::ast::Visibility::Private {
                rules::show_diagnostic(
                    "PROJECT_ENTRY_INVALID",
                    &format!("Executable entry `{entry}` must not be PRIVATE."),
                    &project_dir.join(&file.path),
                    function.line,
                    1,
                    1,
                );
                return Err(());
            }

            // An unannotated `FUNC` elaborates to `Unknown`, which is neither
            // `Integer` nor `Nothing` and so is rejected by the guard below.
            // A `FUNC … AS Nothing` entry is a value-less entry (plan-159-A):
            // the runtime entry wrapper keys off `returns`, not the kind.
            let returns = function.returns.clone();

            if returns != ParameterType::Integer && returns != ParameterType::Nothing {
                rules::show_diagnostic(
                    "PROJECT_ENTRY_INVALID",
                    &format!("Executable FUNC entry `{entry}` must return Integer or Nothing."),
                    &project_dir.join(&file.path),
                    function.line,
                    1,
                    1,
                );
                return Err(());
            }

            let args_type = ParameterType::list_of(ParameterType::String);
            let accepts_args = match function.params.as_slice() {
                [] => false,
                [param] if param.type_ == args_type => true,
                [param] => {
                    rules::show_diagnostic(
                        "PROJECT_ENTRY_INVALID",
                        &format!(
                            "Executable entry `{entry}` parameter `{}` must have type List OF String.",
                            param.name
                        ),
                        &project_dir.join(&file.path),
                        param.line,
                        1,
                        1,
                    );
                    return Err(());
                }
                _ => {
                    rules::show_diagnostic(
                        "PROJECT_ENTRY_INVALID",
                        &format!(
                            "Executable entry `{entry}` must declare zero parameters or one `args AS List OF String` parameter."
                        ),
                        &project_dir.join(&file.path),
                        function.line,
                        1,
                        1,
                    );
                    return Err(());
                }
            };

            if function.params.len() == 1 && function.params[0].default.is_some() {
                rules::show_diagnostic(
                    "PROJECT_ENTRY_INVALID",
                    &format!("Executable entry `{entry}` args parameter must not declare a default value."),
                    &project_dir.join(&file.path),
                    function.params[0].line,
                    1,
                    1,
                );
                return Err(());
            }

            matches.push((
                file.path.clone(),
                function.line,
                function.name.clone(),
                returns,
                accepts_args,
            ));
        }
    }

    if matches.len() > 1 {
        let (path, line, _, _, _) = &matches[1];
        rules::show_diagnostic(
            "PROJECT_ENTRY_INVALID",
            &format!(
                "Executable project must declare exactly one entry point named `{entry}`; found multiple matching declarations."
            ),
            &project_dir.join(path),
            *line,
            1,
            1,
        );
        return Err(());
    }

    if let Some((_, _, name, returns, accepts_args)) = matches.pop() {
        return Ok(Some(ir::EntryPoint {
            name,
            returns,
            accepts_args,
        }));
    }

    rules::show_diagnostic(
        "PROJECT_ENTRY_INVALID",
        &format!("Executable project must declare an entry point named `{entry}`."),
        &project_dir.join("project.json"),
        1,
        1,
        1,
    );
    Err(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(kind: &str, entry: Option<&str>) -> HashMap<String, JsonValue> {
        let mut map = HashMap::new();
        map.insert("kind".to_string(), JsonValue::String(kind.to_string()));
        if let Some(entry) = entry {
            map.insert("entry".to_string(), JsonValue::String(entry.to_string()));
        }
        map
    }

    fn project(src: &str) -> HirProject {
        let path = std::path::Path::new("main.mfb");
        let file = crate::ast::parse_source(path, "main.mfb", src).expect("parse source");
        crate::hir::elaborate(&crate::ast::AstProject {
            name: "demo".to_string(),
            files: vec![file],
        })
    }

    #[test]
    fn package_kind_returns_none() {
        let hir = project("FUNC helper() AS Integer\n  RETURN 0\nEND FUNC\n");
        let result =
            validate_entry_point(std::path::Path::new("."), &manifest("package", None), &hir);
        assert!(matches!(result, Ok(None)));
    }

    #[test]
    fn func_entry_returning_integer_accepts_no_args() {
        let hir = project("FUNC main() AS Integer\n  RETURN 0\nEND FUNC\n");
        let entry = validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", None),
            &hir,
        )
        .expect("ok")
        .expect("entry");
        assert_eq!(entry.name, "main");
        assert_eq!(entry.returns.name(), "Integer");
        assert!(!entry.accepts_args);
    }

    #[test]
    fn sub_entry_accepts_args_parameter() {
        let hir = project(
            "FUNC main(args AS List OF String) AS Nothing\n  LET n AS Integer = 0\nEND FUNC\n",
        );
        let entry = validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", None),
            &hir,
        )
        .expect("ok")
        .expect("entry");
        assert_eq!(entry.returns.name(), "Nothing");
        assert!(entry.accepts_args);
    }

    #[test]
    fn func_entry_returning_nothing_is_accepted() {
        let hir = project("FUNC main() AS Nothing\n  LET n AS Integer = 0\nEND FUNC\n");
        let entry = validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", None),
            &hir,
        )
        .expect("ok")
        .expect("entry");
        assert_eq!(entry.returns.name(), "Nothing");
        assert!(!entry.accepts_args);
    }

    #[test]
    fn func_entry_not_returning_integer_is_error() {
        let hir = project("FUNC main() AS String\n  RETURN \"x\"\nEND FUNC\n");
        assert!(validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", None),
            &hir
        )
        .is_err());
    }

    #[test]
    fn wrong_arg_type_is_error() {
        let hir = project("FUNC main(n AS Integer) AS Integer\n  RETURN n\nEND FUNC\n");
        assert!(validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", None),
            &hir
        )
        .is_err());
    }

    #[test]
    fn too_many_params_is_error() {
        let hir = project(
            "FUNC main(a AS List OF String, b AS Integer) AS Integer\n  RETURN 0\nEND FUNC\n",
        );
        assert!(validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", None),
            &hir
        )
        .is_err());
    }

    #[test]
    fn args_default_value_is_error() {
        let hir =
            project("FUNC main(args AS List OF String = []) AS Integer\n  RETURN 0\nEND FUNC\n");
        assert!(validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", None),
            &hir
        )
        .is_err());
    }

    #[test]
    fn multiple_entries_is_error() {
        let hir = project(
            "FUNC main() AS Integer\n  RETURN 0\nEND FUNC\nFUNC main() AS Integer\n  RETURN 1\nEND FUNC\n",
        );
        assert!(validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", None),
            &hir
        )
        .is_err());
    }

    /// bug-924: production validates the concrete HIR, where the monomorphizer has
    /// renamed each overload of `main`. Renaming here models that: the two
    /// declarations are still two matching declarations.
    #[test]
    fn renamed_overloads_of_the_entry_are_multiple_declarations() {
        let mut hir = project(
            "FUNC main() AS Integer\n  RETURN 0\nEND FUNC\nFUNC main(args AS List OF String) AS Integer\n  RETURN 1\nEND FUNC\n",
        );
        for (index, item) in hir.files[0].items.iter_mut().enumerate() {
            if let HirItem::Function(function) = item {
                function.name = format!("main$overload{index}");
            }
        }
        assert!(validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", None),
            &hir
        )
        .is_err());
    }

    /// bug-924: the accepted entry names the concrete function, which is the one
    /// the runtime entry calls.
    #[test]
    fn entry_point_names_the_concrete_function() {
        let mut hir = project("FUNC main() AS Integer\n  RETURN 0\nEND FUNC\n");
        if let HirItem::Function(function) = &mut hir.files[0].items[0] {
            function.name = "main$concrete".to_string();
        }
        let entry = validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", None),
            &hir,
        )
        .expect("ok")
        .expect("entry");
        assert_eq!(entry.name, "main$concrete");
    }

    #[test]
    fn private_entry_is_error() {
        let hir = project("PRIVATE FUNC main() AS Integer\n  RETURN 0\nEND FUNC\n");
        assert!(validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", None),
            &hir
        )
        .is_err());
    }

    #[test]
    fn missing_entry_is_error() {
        let hir = project("FUNC other() AS Integer\n  RETURN 0\nEND FUNC\n");
        assert!(validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", None),
            &hir
        )
        .is_err());
    }

    #[test]
    fn custom_entry_name_is_honored() {
        let hir = project("FUNC run() AS Integer\n  RETURN 0\nEND FUNC\n");
        let entry = validate_entry_point(
            std::path::Path::new("."),
            &manifest("executable", Some("run")),
            &hir,
        )
        .expect("ok")
        .expect("entry");
        assert_eq!(entry.name, "run");
    }
}
