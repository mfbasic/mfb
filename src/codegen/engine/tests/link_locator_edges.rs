//! The native-library locator's edges (`codegen/link/locator/link_locator.rs`): a
//! binding entry that declares no locator at all, a library listed twice in the
//! link set, and a lookup of a library the build never resolved.

use crate::binary_repr::{NativeLibraryEntry, NativeLibraryLocator, NativeLibraryTable};
use crate::codegen::link::locator::{
    label_conflict, resolve, LibraryTables, LinkLibraries, LinkTarget,
};
use crate::manifest::libraries::{LibType, Libc};

fn linux_x86_64() -> LinkTarget {
    LinkTarget {
        os: "linux".to_string(),
        arch: "x86_64".to_string(),
        libc: Some(Libc::Glibc),
    }
}

fn sqlite(locators: Vec<NativeLibraryLocator>) -> NativeLibraryTable {
    NativeLibraryTable {
        entries: vec![NativeLibraryEntry {
            logical: "sqlite3".to_string(),
            locators,
        }],
    }
}

/// An entry with no locators matches no target, and the refusal says the binding
/// declared nothing rather than printing an empty list.
#[test]
fn an_entry_with_no_locators_is_refused_as_declaring_nothing() {
    let err =
        resolve(&sqlite(Vec::new()), "sqlite3", &linux_x86_64()).expect_err("no locator can match");
    assert_eq!(err.rule(), "NATIVE_LIBRARY_NO_MATCH");
    let message = err.message();
    assert!(
        message.contains("The binding declares: nothing."),
        "the refusal names what was declared: {message}"
    );
}

/// A library named twice in the link set is resolved once, and asking for one the
/// build never resolved is an error naming it, not a default soname.
#[test]
fn a_library_is_resolved_once_and_an_unresolved_one_is_refused() {
    let system = NativeLibraryLocator {
        os: "linux".to_string(),
        arch: None,
        libc: None,
        lib_type: LibType::System,
        source: "libsqlite3.so.0".to_string(),
        hash: None,
    };
    let tables =
        LibraryTables::collect(&[], "app", sqlite(vec![system])).expect("no package to read");
    let linked = ["sqlite3".to_string(), "sqlite3".to_string()];
    let libraries =
        LinkLibraries::resolve_all(&tables, &linked, &linux_x86_64()).expect("resolves");
    let resolved = libraries.get("sqlite3").expect("resolved above");
    assert_eq!(resolved.dlopen_name, "libsqlite3.so.0");
    assert_eq!(resolved.declaring_unit, "app");
    let err = libraries.get("zlib").expect_err("never resolved");
    assert_eq!(
        err,
        "native library `zlib` was not resolved before code emission"
    );
}

fn system(os: &str, source: &str) -> NativeLibraryLocator {
    NativeLibraryLocator {
        os: os.to_string(),
        arch: None,
        libc: None,
        lib_type: LibType::System,
        source: source.to_string(),
        hash: None,
    }
}

/// bug-1711: a logical name two units declare with different locators is refused,
/// and the refusal names the label, both units and both locators; the same
/// declarations (in any order) are one library and pass.
#[test]
fn a_label_two_units_declare_differently_is_refused_and_the_same_one_is_not() {
    let a = sqlite(vec![system("macos", "libz.dylib")]);
    let b = sqlite(vec![system("macos", "libsqlite3.dylib")]);
    let units = vec![("a".to_string(), a.clone()), ("b".to_string(), b)];
    let err = label_conflict(&units).expect("different locators for one label");
    assert_eq!(err.rule(), "NATIVE_LIBRARY_LABEL_CONFLICT");
    let message = err.message();
    for needle in [
        "\"sqlite3\"",
        "`a`",
        "`b`",
        "libz.dylib",
        "libsqlite3.dylib",
    ] {
        assert!(message.contains(needle), "{needle} missing: {message}");
    }
    assert!(LibraryTables::from_units(units).is_err());

    // Order of the locators is not meaningful.
    let two =
        |first: &str, second: &str| sqlite(vec![system("macos", first), system("linux", second)]);
    let same = vec![
        ("a".to_string(), two("m.dylib", "l.so")),
        ("b".to_string(), {
            let mut table = two("m.dylib", "l.so");
            table.entries[0].locators.reverse();
            table
        }),
    ];
    assert!(label_conflict(&same).is_none());
    assert!(LibraryTables::from_units(same).is_ok());

    // One unit alone, and distinct labels in distinct units, never conflict.
    assert!(label_conflict(&[("a".to_string(), a)]).is_none());
    let other = NativeLibraryTable {
        entries: vec![NativeLibraryEntry {
            logical: "zlib".to_string(),
            locators: vec![system("macos", "libz.dylib")],
        }],
    };
    let distinct = vec![
        (
            "a".to_string(),
            sqlite(vec![system("macos", "libsqlite3.dylib")]),
        ),
        ("b".to_string(), other),
    ];
    assert!(label_conflict(&distinct).is_none());
}
