//! bug-1905: `build/` is the output directory every real build empties
//! (`clear_build_dir`, `mfb spec architecture flows`), so no project INPUT may live
//! in it: the build would read the input and then delete it. The manifest is where
//! inputs are named, so this one validation covers every command that reads it
//! (`build`, `test`, `fmt`, `doc`, `pkg`) and runs before anything is cleared.
//! The inputs it covers are the three the manifest names by path: a `sources`
//! root, a `resources` `src`, and the `icon`.

use super::*;

/// The project-relative components of `value` up to its first glob metacharacter
/// (`*`, `?`, `[`, `]`), with `.` and empty components dropped and `..` popping its
/// parent. A literal path keeps every component: it names the file or directory
/// itself, so `build` alone is the build directory.
fn fixed_components(value: &str) -> Vec<&str> {
    let mut stack: Vec<&str> = Vec::new();
    for component in value.split(['/', '\\']) {
        if component.contains(['*', '?', '[', ']']) {
            break;
        }
        match component {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    stack
}

/// Whether the project-relative path or glob `value` resolves inside the project's
/// `build/` directory. Textual first (`build/gen`, `./build/x`, `a/../build/x`); then
/// on disk, so a case-insensitive file system's `Build/gen` and a symlink into
/// `build/` are caught too: the longest existing ancestor of the path is
/// canonicalized and compared with the canonical `build/`.
fn inside_build_dir(project_dir: &Path, value: &str) -> bool {
    let components = fixed_components(value);
    if components.first() == Some(&crate::os::BUILD_DIR) {
        return true;
    }
    let Ok(build) = project_dir.join(crate::os::BUILD_DIR).canonicalize() else {
        return false;
    };
    let candidate = project_dir.join(components.join("/"));
    candidate
        .ancestors()
        .find_map(|ancestor| ancestor.canonicalize().ok())
        .is_some_and(|resolved| resolved.starts_with(&build))
}

/// The line/column of the manifest line that names `field` with `value`, falling
/// back to the first line naming `field` (a second `sources` entry's `root` must
/// not be reported at the first one's).
fn value_position(contents: &str, field: &str, value: &str) -> (usize, usize) {
    let needle = format!("\"{field}\"");
    for (index, line) in contents.lines().enumerate() {
        if line.contains(value) {
            if let Some(column) = line.find(&needle) {
                return (index + 1, column + 1);
            }
        }
    }
    field_position(contents, field)
}

/// Report (`PROJECT_JSON_FIELD_TYPE`, located at the field) an input `value` of
/// `field` that lies inside `build/`; `what` names the entry in the message.
/// Returns whether the input is acceptable.
pub(super) fn validate_input_outside_build(
    project_path: &Path,
    contents: &str,
    what: &str,
    field: &str,
    value: &str,
) -> bool {
    let project_dir = project_path.parent().unwrap_or_else(|| Path::new("."));
    if !inside_build_dir(project_dir, value) {
        return true;
    }
    let (line, column) = value_position(contents, field, value);
    rules::show_diagnostic(
        "PROJECT_JSON_FIELD_TYPE",
        &format!(
            "{what} field `{field}` (`{value}`) is inside the build output directory `{}/`, \
             which every build empties, so the build would delete it. Move it out of `{}/`.",
            crate::os::BUILD_DIR,
            crate::os::BUILD_DIR
        ),
        project_path,
        line,
        column,
        column + field.len() + 2,
    );
    false
}

/// The optional `icon` path (an input read when app mode is active); absent or
/// non-string values are `validate_optional_string`'s to report.
pub(super) fn validate_icon_outside_build(
    manifest: &HashMap<String, JsonValue>,
    project_path: &Path,
    contents: &str,
) -> bool {
    match manifest.get("icon").and_then(|value| value.get::<String>()) {
        Some(icon) => validate_input_outside_build(project_path, contents, "Project", "icon", icon),
        None => true,
    }
}
