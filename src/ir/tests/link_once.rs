//! bug-1094: the link-once decision (`ir::link_once`). A package's builtin entry is
//! linked to the definition already merged under its name only when the two are the
//! same after the merge's renaming, and an entry that reaches one that is not linked
//! is not linked either.
//!
//! The builtin code is the real `color` companion, injected by the build's own
//! front end, so the program and the "package" here carry exactly the copies a real
//! composition does.

use crate::ir::{
    link_once, merge_package, prefix_package_symbols, IrProject, LinkOnce, LinkOnceIndex,
};
use crate::testutil::lower_src_concrete;
use std::collections::{HashMap, HashSet};

const SOURCE: &str = r#"IMPORT color

FUNC lum(name AS String) AS Float
  RETURN color::luminance(color::fromName(name))
END FUNC
"#;

const ID: &str = "pkgid1094";

fn program() -> IrProject {
    let mut ir = lower_src_concrete(SOURCE, None);
    ir.name = "app".to_string();
    ir
}

fn package() -> IrProject {
    let mut ir = lower_src_concrete(SOURCE, None);
    ir.name = "esc".to_string();
    ir
}

fn builtin_functions(ir: &IrProject) -> Vec<String> {
    ir.functions
        .iter()
        .map(|f| f.name.clone())
        .filter(|name| crate::internal_name::is_builtin_internal(name))
        .collect()
}

fn decide(program: &IrProject, package: &IrProject) -> LinkOnce {
    link_once(
        &LinkOnceIndex::of_program(program),
        program,
        package,
        ID,
        &Default::default(),
    )
}

/// Every builtin function, binding and type of an identical copy is linked to the
/// program's own, and the merge then holds one of each and no package copy.
#[test]
fn an_identical_copy_links_every_builtin_entry_and_merges_to_one() {
    let program = program();
    let mut package = package();
    let builtins = builtin_functions(&package);
    assert!(!builtins.is_empty(), "the color companion was injected");
    let links = decide(&program, &package);
    for name in &builtins {
        assert_eq!(
            links.functions.get(name),
            Some(name),
            "{name} is linked to the program's copy"
        );
    }
    let mut merged = program.clone();
    prefix_package_symbols(&mut package, ID, &Default::default(), &links);
    merge_package(&mut merged, package);
    for name in &builtins {
        assert_eq!(
            merged.functions.iter().filter(|f| &f.name == name).count(),
            1,
            "{name} is defined once"
        );
    }
    let prefixed: Vec<&String> = merged
        .functions
        .iter()
        .map(|f| &f.name)
        .filter(|name| name.starts_with(&format!("{ID}.esc.#")))
        .collect();
    assert!(prefixed.is_empty(), "package copies survived: {prefixed:?}");
    assert!(
        merged
            .functions
            .iter()
            .any(|f| f.name == format!("{ID}.esc.lum")),
        "the package's own function keeps its identity prefix"
    );
}

/// A copy whose body differs is not linked, nor is anything that reaches it — the
/// fixed point — while the entries that do not reach it still are.
#[test]
fn a_differing_entry_and_everything_reaching_it_keep_the_package_copy() {
    let program = program();
    let mut package = package();
    let builtins = builtin_functions(&package);
    // Change one builtin the others call into, whichever it is: the leaf with the
    // most callers.
    // A whole name in the caller's encoding: the wire writes a string as its
    // little-endian u32 length and then its bytes, so `#color_brighten` does not
    // match inside `#color_brightenChannel`.
    let mentions = |caller: &str, callee: &str| {
        let f = package.functions.iter().find(|f| f.name == caller).unwrap();
        let bytes = crate::ir::binary::function_encoding(f);
        let mut needle = (callee.len() as u32).to_le_bytes().to_vec();
        needle.extend_from_slice(callee.as_bytes());
        caller != callee && bytes.windows(needle.len()).any(|window| window == needle)
    };
    let changed = builtins
        .iter()
        .max_by_key(|callee| {
            builtins
                .iter()
                .filter(|caller| mentions(caller, callee))
                .count()
        })
        .unwrap()
        .clone();
    // Everything that reaches `changed`, transitively.
    let mut reaching: HashSet<String> = HashSet::from([changed.clone()]);
    loop {
        let more: Vec<String> = builtins
            .iter()
            .filter(|caller| !reaching.contains(*caller))
            .filter(|caller| reaching.iter().any(|callee| mentions(caller, callee)))
            .cloned()
            .collect();
        if more.is_empty() {
            break;
        }
        reaching.extend(more);
    }
    assert!(reaching.len() > 1, "{changed} has a caller to propagate to");
    package
        .functions
        .iter_mut()
        .find(|f| f.name == changed)
        .unwrap()
        .body
        .clear();

    let links = decide(&program, &package);
    let linked: HashMap<&String, &String> = links.functions.iter().collect();
    for name in &builtins {
        assert_eq!(
            linked.contains_key(name),
            !reaching.contains(name),
            "{name}: linked only when it does not reach the changed {changed}"
        );
    }
}

/// With no copy in the program there is nothing to link to: the package keeps
/// every entry under its identity, as before.
#[test]
fn a_builtin_the_program_lacks_is_not_linked() {
    let mut program = lower_src_concrete("FUNC f() AS Integer\n  RETURN 1\nEND FUNC\n", None);
    program.name = "app".to_string();
    let links = decide(&program, &package());
    assert!(links.functions.is_empty() && links.bindings.is_empty() && links.types.is_empty());
}

/// A builtin's MUTABLE global, shared by identical copies, is linked too: the
/// merge keeps one binding, so one storage slot and one initializer serve both
/// units (`regex`'s pattern cache).
#[test]
fn an_identical_copy_links_its_mutable_globals_to_one_slot() {
    const REGEX: &str = r#"IMPORT regex

FUNC hit(s AS String) AS Boolean
  RETURN regex::match(s, "a+")
END FUNC
"#;
    let mut program = lower_src_concrete(REGEX, None);
    program.name = "app".to_string();
    let mut package = lower_src_concrete(REGEX, None);
    package.name = "esc".to_string();
    let mutable: Vec<String> = package
        .bindings
        .iter()
        .filter(|b| b.mutable && crate::internal_name::is_builtin_internal(&b.name))
        .map(|b| b.name.clone())
        .collect();
    assert!(!mutable.is_empty(), "regex carries mutable globals");
    let links = decide(&program, &package);
    let mut merged = program.clone();
    prefix_package_symbols(&mut package, ID, &Default::default(), &links);
    merge_package(&mut merged, package);
    for name in &mutable {
        assert_eq!(links.bindings.get(name), Some(name), "{name} is linked");
        assert_eq!(
            merged.bindings.iter().filter(|b| &b.name == name).count(),
            1,
            "{name} has one slot"
        );
        assert!(
            !merged
                .bindings
                .iter()
                .any(|b| b.name == format!("{ID}.esc.{name}")),
            "{name} has no package slot"
        );
    }
}

/// The `examples/browser` case: the package's lowering of a builtin numbers its
/// generated locals (`$matchN`) after the package's own code, so its copy differs
/// from the program's only in those names. It still links, every function of it.
#[test]
fn a_copy_that_differs_only_in_generated_local_numbers_links() {
    const PROGRAM: &str = r#"IMPORT astrings

FUNC md(s AS String) AS String
  RETURN astrings::toMarkdown(astrings::addAttribute(astrings::fromString(s), 0, 1, astrings::bold()))
END FUNC
"#;
    // The same, after code of the package's own whose MATCHes take generated
    // locals first.
    const PACKAGE: &str = r#"IMPORT astrings

UNION Shape
  Integer
  String
END UNION

FUNC kind(s AS Shape) AS Integer
  MATCH s
    CASE Integer(i)
      RETURN i
    CASE String(t)
      RETURN len(t)
  END MATCH
END FUNC

FUNC again(s AS Shape) AS Integer
  MATCH s
    CASE Integer(i)
      RETURN i + 1
    CASE String(t)
      RETURN len(t) + 1
  END MATCH
END FUNC

FUNC md(s AS String) AS String
  RETURN astrings::toMarkdown(astrings::addAttribute(astrings::fromString(s), 0, 1, astrings::bold()))
END FUNC
"#;
    let mut program = lower_src_concrete(PROGRAM, None);
    program.name = "app".to_string();
    let mut package = lower_src_concrete(PACKAGE, None);
    package.name = "esc".to_string();
    let builtins = builtin_functions(&package);
    let renumbered: Vec<&String> = builtins
        .iter()
        .filter(|name| {
            let encoding = |ir: &IrProject| {
                ir.functions
                    .iter()
                    .find(|f| &&f.name == name)
                    .map(crate::ir::binary::function_encoding)
            };
            encoding(&program) != encoding(&package)
        })
        .collect();
    assert!(
        !renumbered.is_empty(),
        "the package's own MATCHes renumber some builtin's locals, or this proves nothing"
    );
    let links = decide(&program, &package);
    for name in &builtins {
        assert_eq!(links.functions.get(name), Some(name), "{name} is linked");
    }
}
