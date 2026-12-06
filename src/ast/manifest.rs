use super::*;

/// Synthetic path for the compiler-owned prelude file injected into every
/// project. It is excluded from `-ast` serialization so it does not perturb
/// golden AST output, but the resolver, monomorphizer, and type checker all see
/// its declarations as ordinary always-in-scope types.
pub const BUILTIN_PRELUDE_PATH: &str = "<builtin prelude>";

/// Builds the compiler-owned prelude: the always-in-scope generic record
/// templates `Pair OF (A, B)` and `Partition OF T` (plan-01-functions.md §4). They
/// are ordinary generic records — constructible, field-accessible, copyable, and
/// thread-sendable when their members are — handled by the existing template
/// machinery rather than special-cased like `MapEntry`.
fn builtin_prelude_file() -> AstFile {
    fn field(name: &str, type_name: &str) -> TypeField {
        TypeField {
            visibility: None,
            name: name.to_string(),
            type_name: type_name.to_string(),
            line: 0,
        }
    }
    fn template(name: &str, params: &[&str], fields: Vec<TypeField>) -> Item {
        Item::Type(TypeDecl {
            kind: TypeDeclKind::Type,
            visibility: Visibility::Export,
            name: name.to_string(),
            template_params: params.iter().map(|param| param.to_string()).collect(),
            fields,
            includes: Vec::new(),
            variants: Vec::new(),
            members: Vec::new(),
            line: 0,
        })
    }

    AstFile {
        path: BUILTIN_PRELUDE_PATH.to_string(),
        imports: Vec::new(),
        // Public prelude types (`Pair`, `Partition`) — not internal-name material.
        internal: false,
        items: vec![
            template(
                "Pair",
                &["A", "B"],
                vec![field("first", "A"), field("second", "B")],
            ),
            template(
                "Partition",
                &["T"],
                vec![
                    field("matched", "List OF T"),
                    field("unmatched", "List OF T"),
                ],
            ),
        ],
    }
}

pub fn parse_project(
    project_name: &str,
    project_dir: &Path,
    manifest: &HashMap<String, JsonValue>,
) -> Result<AstProject, ()> {
    let mut files = Vec::new();
    let canonical_project_dir = fs::canonicalize(project_dir).map_err(|err| {
        rules::show_diagnostic(
            "MFB_SOURCE_READ_FAILED",
            &format!(
                "Could not resolve project directory `{}`: {err}",
                project_dir.display()
            ),
            &project_dir.join("project.json"),
            1,
            1,
            1,
        );
    })?;

    // The dependency `.mfp`s are already resolved by the time `build` parses (a
    // source-directory dependency was compiled into the package cache before
    // this), so the parser can ask what a package really exports before it
    // rewrites a `pkg::Leaf` written in a type position.
    let package_type_names = crate::manifest::package::imported_type_names(project_dir, manifest);
    // bug-1549: every selected file is parsed, even after an earlier one failed: a file's
    // diagnostics are printed as it is parsed (so they come out in file order) and the
    // project fails once, after the last file, before anything resolves.
    let mut failed = false;
    for source_file in collect_selected_source_files(project_dir, &canonical_project_dir, manifest)?
    {
        match parse_file(
            project_dir,
            &source_file.actual_path,
            &source_file.display_path,
            &package_type_names,
        ) {
            Ok(file) => files.push(file),
            Err(()) => failed = true,
        }
    }
    if failed {
        return Err(());
    }

    // bug-1568: a member a project union INCLUDES from an imported union is
    // addressable bare in the project (spec language types 4.3); rewrite those
    // bare names to the member's package-qualified identity, as the parser does
    // for `pkg::Leaf`, before anything resolves them.
    crate::ast::included_members::alias_included_members(
        &mut files,
        &crate::manifest::package::imported_type_defs(project_dir, manifest),
    );

    // Append the compiler-owned prelude last so the user's first source file
    // stays `files[0]` — the monomorphizer emits the instantiations of
    // toolchain-declared templates (the prelude's, a built-in package's) into
    // the first file. The prelude is still globally in scope and is filtered out
    // of `-ast` output by `AstProject::to_json`.
    files.push(builtin_prelude_file());

    let project = AstProject {
        name: project_name.to_string(),
        files,
    };
    // Inject the built-in `collections` package source when the project imports
    // it; its sentinel file is likewise filtered out of `-ast` output.
    crate::codegen::builtins::collections::augmented_project(project)
}

/// Enumerate the `.mfb` source files selected by the project manifest, for tools
/// that operate on raw source text (such as `mfb fmt`) rather than the parsed
/// AST. Returns the on-disk paths in a stable, sorted order.
/// Append the compiler-owned prelude to an already-parsed project and run the
/// built-in `collections` augmentation, mirroring the tail of [`parse_project`].
/// Test-only: lets `crate::testutil` build a project directly from source text
/// without touching the filesystem.
#[cfg(test)]
pub fn augment_with_prelude(mut project: AstProject) -> AstProject {
    project.files.push(builtin_prelude_file());
    crate::codegen::builtins::collections::augmented_project(project)
        .expect("collections augmentation should not fail for test sources")
}

pub fn selected_source_paths(
    project_dir: &Path,
    manifest: &HashMap<String, JsonValue>,
) -> Result<Vec<PathBuf>, ()> {
    let canonical_project_dir = fs::canonicalize(project_dir).map_err(|err| {
        rules::show_diagnostic(
            "MFB_SOURCE_READ_FAILED",
            &format!(
                "Could not resolve project directory `{}`: {err}",
                project_dir.display()
            ),
            &project_dir.join("project.json"),
            1,
            1,
            1,
        );
    })?;
    let files = collect_selected_source_files(project_dir, &canonical_project_dir, manifest)?;
    Ok(files.into_iter().map(|file| file.actual_path).collect())
}

pub fn write_ast(project_dir: &Path, ast: &AstProject) -> Result<PathBuf, String> {
    let ast_path = project_dir.join(format!("{}.ast", ast.name));
    fs::write(&ast_path, ast.to_json())
        .map_err(|err| format!("failed to write '{}': {err}", ast_path.display()))?;
    Ok(ast_path)
}

pub fn parse_source(path: &Path, relative_path: &str, contents: &str) -> Result<AstFile, ()> {
    parse_source_with(path, relative_path, contents, false, None, &HashMap::new())
}

/// Parse a compiler-injected built-in package file. Lexed in internal mode so
/// its `__`-prefixed private names become untypeable internal symbols, and
/// tagged `internal` for downstream provenance.
pub fn parse_source_internal(
    path: &Path,
    relative_path: &str,
    contents: &str,
) -> Result<AstFile, ()> {
    parse_source_with(path, relative_path, contents, true, None, &HashMap::new())
}

/// Parse an injected built-in file whose owning package cannot be read off its
/// path label (bug-480 Phase 4b).
///
/// A package's own companion is labelled `<builtin-net>`, so the parser recovers
/// `net` from the label and qualifies that package's value-type declarations and
/// references. A gated HELPER chunk is labelled by the HELPER's name instead
/// (`<builtin-astrings-spans>`), which names no package — so its declarations
/// were left bare while the signatures referring to them were qualified, and the
/// two stopped matching (`expects a List OF AttrSpan, got List OF
/// astrings.AttrSpan`). The owning package is passed explicitly here rather than
/// re-labelling the file, because the label is what parse diagnostics report and
/// re-labelling would move them.
pub fn parse_source_builtin(
    path: &Path,
    relative_path: &str,
    contents: &str,
    package: &str,
) -> Result<AstFile, ()> {
    parse_source_with(
        path,
        relative_path,
        contents,
        true,
        Some(package),
        &HashMap::new(),
    )
}

fn parse_source_with(
    path: &Path,
    relative_path: &str,
    contents: &str,
    internal: bool,
    builtin_package: Option<&str>,
    package_type_names: &HashMap<String, HashSet<String>>,
) -> Result<AstFile, ()> {
    let tokens = if internal {
        lexer::lex_with(path, contents, true)?
    } else {
        lexer::lex(path, contents)?
    };
    let mut parser = FileParser::new(path, tokens);
    parser.source = contents;
    if let Some(package) = builtin_package {
        parser.builtin_package = Some(package.to_string());
    }
    if !package_type_names.is_empty() {
        parser.package_type_names = package_type_names.clone();
    }
    let ast_file = parser.parse()?;
    Ok(AstFile {
        path: relative_path.replace('\\', "/"),
        imports: ast_file.imports,
        items: ast_file.items,
        internal,
    })
}

fn parse_file(
    project_dir: &Path,
    actual_path: &Path,
    display_path: &Path,
    package_type_names: &HashMap<String, HashSet<String>>,
) -> Result<AstFile, ()> {
    let contents = super::read_source_file(actual_path).map_err(|err| {
        rules::show_diagnostic(
            "MFB_SOURCE_READ_FAILED",
            &err.to_string(),
            display_path,
            1,
            1,
            1,
        );
    })?;
    let relative_path = display_path
        .strip_prefix(project_dir)
        .unwrap_or(display_path)
        .to_string_lossy()
        .replace('\\', "/");
    parse_source_with(
        display_path,
        &relative_path,
        &contents,
        false,
        None,
        package_type_names,
    )
}

#[derive(Clone, Debug)]
struct SourceEntry {
    root: String,
    include: Vec<String>,
    exclude: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SelectedSource {
    pub(super) actual_path: PathBuf,
    pub(super) display_path: PathBuf,
}

fn source_entries(manifest: &HashMap<String, JsonValue>) -> Vec<SourceEntry> {
    manifest
        .get("sources")
        .and_then(|value| value.get::<Vec<JsonValue>>())
        .into_iter()
        .flatten()
        .filter_map(|source| source.get::<HashMap<String, JsonValue>>())
        .filter_map(|source| {
            let root = source.get("root")?.get::<String>()?.clone();
            let include = source
                .get("include")
                .and_then(|value| value.get::<Vec<JsonValue>>())
                .map(|patterns| {
                    patterns
                        .iter()
                        .filter_map(|pattern| pattern.get::<String>().cloned())
                        .collect()
                })
                .unwrap_or_else(|| vec!["**/*.mfb".to_string()]);
            let exclude = source
                .get("exclude")
                .and_then(|value| value.get::<Vec<JsonValue>>())
                .map(|patterns| {
                    patterns
                        .iter()
                        .filter_map(|pattern| pattern.get::<String>().cloned())
                        .collect()
                })
                .unwrap_or_default();
            Some(SourceEntry {
                root,
                include,
                exclude,
            })
        })
        .collect()
}

pub(super) fn collect_selected_source_files(
    project_dir: &Path,
    canonical_project_dir: &Path,
    manifest: &HashMap<String, JsonValue>,
) -> Result<Vec<SelectedSource>, ()> {
    let mut selected = Vec::new();
    let mut selected_roots = HashMap::new();

    for source_entry in source_entries(manifest) {
        let root = project_dir.join(&source_entry.root);
        if !root.exists() {
            rules::show_diagnostic(
                "MFB_SOURCE_ROOT_MISSING",
                &format!("Source root `{}` does not exist.", root.display()),
                &root,
                1,
                1,
                1,
            );
            return Err(());
        }

        let canonical_root = fs::canonicalize(&root).map_err(|err| {
            rules::show_diagnostic(
                "MFB_SOURCE_READ_FAILED",
                &format!("Could not resolve source root `{}`: {err}", root.display()),
                &root,
                1,
                1,
                1,
            );
        })?;
        if !path_within_project(&canonical_root, canonical_project_dir) {
            rules::show_diagnostic(
                "MFB_SOURCE_OUTSIDE_PROJECT",
                &format!(
                    "Source root `{}` resolves outside project directory `{}`.",
                    root.display(),
                    project_dir.display()
                ),
                &root,
                1,
                1,
                1,
            );
            return Err(());
        }

        let mut source_files = Vec::new();
        if root.is_file() {
            if root.extension().and_then(|ext| ext.to_str()) == Some("mfb") {
                source_files.push(SelectedSource {
                    actual_path: canonical_root,
                    display_path: root.clone(),
                });
            }
        } else {
            let mut visited_dirs = HashSet::new();
            // `build/` is the output directory every build empties: never a source
            // (bug-2370), so a root that contains it does not select its files.
            let canonical_build_dir =
                fs::canonicalize(canonical_project_dir.join(crate::os::BUILD_DIR)).ok();
            let walk = SourceWalk {
                logical_root: &root,
                canonical_root: &canonical_root,
                canonical_project_dir,
                canonical_build_dir: canonical_build_dir.as_deref(),
                source_entry: &source_entry,
            };
            collect_mfb_files(&walk, &root, &mut visited_dirs, &mut source_files).map_err(
                |err| match err {
                    // The outside-project path already showed its own diagnostic.
                    CollectError::Reported => {}
                    // A genuine filesystem error (e.g. EACCES) must be surfaced, not
                    // silently swallowed as an already-reported sentinel (bug-92).
                    CollectError::Io(err) => rules::show_diagnostic(
                        "MFB_SOURCE_READ_FAILED",
                        &format!("Could not read source root `{}`: {err}", root.display()),
                        &root,
                        1,
                        1,
                        1,
                    ),
                },
            )?;
        }

        source_files.sort_by(|left, right| left.display_path.cmp(&right.display_path));

        if source_files.is_empty() {
            rules::show_diagnostic(
                "MFB_SOURCE_EMPTY",
                &format!(
                    "Source root `{}` contains no selected .mfb files.",
                    root.display()
                ),
                &root,
                1,
                1,
                1,
            );
            return Err(());
        }

        for source_file in source_files {
            if let Some(previous_root) = selected_roots.get(&source_file.actual_path) {
                rules::show_diagnostic(
                    "MFB_SOURCE_OVERLAP",
                    &format!(
                        "Source file `{}` is selected by both `{}` and `{}`.",
                        normalized_relative_path(project_dir, &source_file.display_path),
                        previous_root,
                        source_entry.root
                    ),
                    &source_file.display_path,
                    1,
                    1,
                    1,
                );
                return Err(());
            }
            selected_roots.insert(source_file.actual_path.clone(), source_entry.root.clone());
            selected.push(source_file);
        }
    }

    selected.sort_by(|left, right| left.display_path.cmp(&right.display_path));
    Ok(selected)
}

/// Failure of the source-tree walk. `Reported` means a diagnostic was already
/// shown (an outside-project path); `Io` is a genuine filesystem error the caller
/// must surface. These were previously conflated into `ErrorKind::PermissionDenied`,
/// so a real EACCES was silently swallowed as an already-reported sentinel (bug-92).
enum CollectError {
    Reported,
    Io(std::io::Error),
}

impl From<std::io::Error> for CollectError {
    fn from(err: std::io::Error) -> Self {
        CollectError::Io(err)
    }
}

/// The fixed facts of one directory-root walk, shared by every recursion level.
struct SourceWalk<'a> {
    /// The root as written (project-relative spelling); file paths are made
    /// relative to it for pattern matching and kept under it for display.
    logical_root: &'a Path,
    /// The root's canonical path: a directory symlink resolving inside it is an
    /// alias of a directory the walk already reaches under its real name.
    canonical_root: &'a Path,
    canonical_project_dir: &'a Path,
    /// The project's own output directory, canonicalized; `None` when it does not
    /// exist. The walk never descends into it.
    canonical_build_dir: Option<&'a Path>,
    source_entry: &'a SourceEntry,
}

fn collect_mfb_files(
    walk: &SourceWalk<'_>,
    current: &Path,
    visited_dirs: &mut HashSet<PathBuf>,
    files: &mut Vec<SelectedSource>,
) -> Result<(), CollectError> {
    // `current` is inside the project: the source root was checked against the
    // boundary before the first call, and every subdirectory is checked by
    // `ensure_within_project` below before it is recursed into.
    let canonical_current = fs::canonicalize(current)?;
    if !visited_dirs.insert(canonical_current) {
        return Ok(());
    }

    // Entries are walked in name order, never `read_dir` order: when several
    // directory symlinks outside the root reach one directory, the visited-set
    // walks it once, under the lexicographically first link name (bug-1220).
    let mut entries = fs::read_dir(current)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();

        if path.is_dir() {
            // A directory must be canonicalized to enforce the project boundary and
            // to recurse; a canonicalize error here is a genuine walk failure.
            let canonical_path = fs::canonicalize(&path)?;
            // A directory symlink that resolves inside the walked root is an alias:
            // the real directory is walked under its own name, so every file has
            // one root-relative path whatever order `read_dir` lists the two names
            // in (bug-920). Symlinks resolving outside the root are still followed.
            if entry.file_type()?.is_symlink() && canonical_path.starts_with(walk.canonical_root) {
                continue;
            }
            // Including a directory symlink that resolves into it.
            if walk
                .canonical_build_dir
                .is_some_and(|build| canonical_path.starts_with(build))
            {
                continue;
            }
            ensure_within_project(&path, &canonical_path, walk.canonical_project_dir)?;
            collect_mfb_files(walk, &path, visited_dirs, files)?;
            continue;
        }

        // Filter by extension and include/exclude patterns *before* canonicalizing
        // (bug-171 finding F). A broken symlink / EACCES entry that we never select
        // must not abort the whole build via a canonicalize error.
        if path.extension().and_then(|ext| ext.to_str()) != Some("mfb") {
            continue;
        }
        let relative_path = normalized_relative_path(walk.logical_root, &path);
        let source_entry = walk.source_entry;
        if !matches_source_patterns(&relative_path, &source_entry.include, &source_entry.exclude) {
            continue;
        }

        let canonical_path = fs::canonicalize(&path)?;
        ensure_within_project(&path, &canonical_path, walk.canonical_project_dir)?;
        files.push(SelectedSource {
            actual_path: canonical_path,
            display_path: path,
        });
    }

    Ok(())
}

/// Reject a path whose canonical form escapes the project boundary, emitting the
/// `MFB_SOURCE_OUTSIDE_PROJECT` diagnostic. Shared by the directory-recursion and
/// selected-file arms of the source walk.
fn ensure_within_project(
    path: &Path,
    canonical_path: &Path,
    canonical_project_dir: &Path,
) -> Result<(), CollectError> {
    if !path_within_project(canonical_path, canonical_project_dir) {
        rules::show_diagnostic(
            "MFB_SOURCE_OUTSIDE_PROJECT",
            &format!(
                "Source path `{}` resolves outside project directory `{}`.",
                path.display(),
                canonical_project_dir.display()
            ),
            path,
            1,
            1,
            1,
        );
        return Err(CollectError::Reported);
    }
    Ok(())
}

fn path_within_project(path: &Path, canonical_project_dir: &Path) -> bool {
    path == canonical_project_dir || path.starts_with(canonical_project_dir)
}

fn normalized_relative_path(base: &Path, path: &Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn matches_source_patterns(path: &str, include: &[String], exclude: &[String]) -> bool {
    include.iter().any(|pattern| glob_matches(pattern, path))
        && !exclude.iter().any(|pattern| glob_matches(pattern, path))
}

pub(crate) fn glob_matches(pattern: &str, path: &str) -> bool {
    let normalized_pattern = pattern.replace('\\', "/");
    let normalized_path = path.replace('\\', "/");
    let pattern_segments: Vec<&str> = normalized_pattern.split('/').collect();
    let path_segments: Vec<&str> = normalized_path.split('/').collect();
    glob_match_segments(&pattern_segments, &path_segments)
}

fn glob_match_segments(pattern: &[&str], path: &[&str]) -> bool {
    // Memoize on `(pattern_index, path_index)`. The naive recursion branches twice
    // per `**` segment (`match(remaining, path) || match(pattern, path[1..])`),
    // which is super-linear — exponential in the number of `**` segments — on
    // adversarial patterns/paths (bug-171 finding F). Each `(pi, xi)` state is now
    // computed at most once, giving `O(pattern.len * path.len)`.
    let width = path.len() + 1;
    let mut memo = vec![None; (pattern.len() + 1) * width];
    glob_match_from(pattern, path, 0, 0, width, &mut memo)
}

fn glob_match_from(
    pattern: &[&str],
    path: &[&str],
    pi: usize,
    xi: usize,
    width: usize,
    memo: &mut [Option<bool>],
) -> bool {
    if let Some(cached) = memo[pi * width + xi] {
        return cached;
    }
    let result = match pattern.get(pi) {
        None => xi == path.len(),
        // `**` matches zero segments (advance the pattern) or one more segment
        // (advance the path, keeping `**`).
        Some(&"**") => {
            glob_match_from(pattern, path, pi + 1, xi, width, memo)
                || (xi < path.len() && glob_match_from(pattern, path, pi, xi + 1, width, memo))
        }
        Some(segment) => {
            xi < path.len()
                && glob_match_component(segment, path[xi])
                && glob_match_from(pattern, path, pi + 1, xi + 1, width, memo)
        }
    };
    memo[pi * width + xi] = Some(result);
    result
}

fn glob_match_component(pattern: &str, value: &str) -> bool {
    let pattern = pattern.as_bytes();
    let value = value.as_bytes();
    let mut pattern_index = 0;
    let mut value_index = 0;
    let mut star_index = None;
    let mut retry_value = 0;

    while value_index < value.len() {
        if pattern_index < pattern.len()
            && (pattern[pattern_index] == b'?' || pattern[pattern_index] == value[value_index])
        {
            pattern_index += 1;
            value_index += 1;
        } else if pattern_index < pattern.len() && pattern[pattern_index] == b'*' {
            star_index = Some(pattern_index);
            pattern_index += 1;
            retry_value = value_index;
        } else if let Some(star) = star_index {
            pattern_index = star + 1;
            retry_value += 1;
            value_index = retry_value;
        } else {
            return false;
        }
    }

    while pattern_index < pattern.len() && pattern[pattern_index] == b'*' {
        pattern_index += 1;
    }

    pattern_index == pattern.len()
}
