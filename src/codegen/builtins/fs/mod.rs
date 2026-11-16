//! The built-in `fs` package (plan-72 migration).
//!
//! `fs` is filesystem access: whole-file reads/writes, an opaque owned `File`
//! handle for streaming I/O, purely syntactic path-string manipulation, directory
//! creation/listing, and existence tests. It is a **native, plain-syscall**
//! package — the second native package (after `process`) migrated onto the
//! clean-room registry (`crate::codegen::registry`).
//!
//! Every syscall member (39 of them, internal `readLineRaw` included) is `Body::abi_function` (crypto/io's
//! clean-room shape): each `func_*.rs` owns its `lower_<name>` body, which calls its
//! own per-member `lower_fs_*_helper` emitter in the `gen_*` backends (each branching
//! on `platform.family()` internally) and finalizes. The five `path*` string members are
//! `Body::abi_inline` (the self-lowering successor to the former `common` slot),
//! lowering at the call site through the relocated `impl CodeBuilder` path emitters.
//! Unlike `os.appResourcePath`, `fs` needs no build context.
//!
//! The opaque `File` handle is the one owned resource (`add_resource`); its close
//! op is the public `fs.close`. Runtime specs and the resource close op are
//! **derived** by `registry::runtime_specs()` — there is no `fs/specs.rs`.

use crate::codegen::registry::{
    Body, DefaultValue, Implementation, Parameter, Registry, RegistryFunction, RegistryPackage,
    RegistryResource,
};

pub(crate) mod gen_atomic_write;
pub(crate) mod gen_canonical;
pub(crate) mod gen_classify;
pub(crate) mod gen_directory;
pub(crate) mod gen_exists;
pub(crate) mod gen_handle;
pub(crate) mod gen_open;
pub(crate) mod gen_open_data;
pub(crate) mod gen_path_builder;
pub(crate) mod gen_read_write;
pub(crate) mod gen_shared;
pub(crate) mod gen_temp_file;
pub(crate) mod gen_transfer_settle;

mod func_append_bytes;
mod func_append_text;
mod func_canonical_path;
mod func_close;
mod func_create_directories;
mod func_create_directory;
mod func_create_temp_file;
mod func_current_directory;
mod func_delete_directory;
mod func_delete_file;
mod func_directory_exists;
mod func_eof;
mod func_exists;
mod func_file_exists;
mod func_flush;
mod func_is_buffered;
mod func_is_within;
mod func_list_directory;
mod func_open;
pub(crate) mod func_open_data;
mod func_open_file;
mod func_open_file_no_follow;
mod func_open_within;
mod func_path_base_name;
mod func_path_dir_name;
mod func_path_extension;
mod func_path_join;
mod func_path_normalize;
mod func_read_all;
mod func_read_all_bytes;
mod func_read_bytes;
mod func_read_bytes_at;
mod func_read_line;
mod func_read_line_raw;
mod func_read_text;
mod func_seek;
mod func_set_buffered;
mod func_set_current_directory;
mod func_size;
mod func_temp_directory;
mod func_write_all;
mod func_write_all_bytes;
mod func_write_bytes;
mod func_write_bytes_atomic;
mod func_write_text;
mod func_write_text_atomic;

/// The opaque `File` resource handle's bare type name — its identity *within* the
/// `fs` package (the `RegistryResource` name, the `type` half of the qualified id).
pub(crate) const FILE_TYPE: &str = "File";

/// The `File` resource's **package-qualified type identity** (`fs.File`, plan-97 /
/// bug-441): the string every `RES` binding of an open file, every `File`
/// parameter/return, and the `ResourceRegistry` key carry.
pub(crate) const FILE_TYPE_ID: &str = "fs.File";

/// `File`'s registered resource close op — the public `fs.close` (flush-then-close).
/// A `File` is otherwise released automatically by lexical scope drop, which runs
/// this same op.
pub(crate) const CLOSE: &str = "fs.close";

const MODULE_INTRO: &str = r#"Filesystem path, file, and directory operations"#;
const MODULE_DESC: &str = r#"The `fs` package provides filesystem access: one-shot whole-file reads and
writes, an open `File` handle for streaming I/O, purely syntactic path-string
manipulation, directory creation and listing, and existence tests. It has no
rename, move, copy, or file-metadata call: to move a file, write it to the new
path (`fs::writeBytesAtomic` for an all-or-nothing result) and `fs::deleteFile` the
old one; to learn a file's length, open it and call `fs::size`. `fs` is a
built-in package: `IMPORT fs` needs no manifest dependency.

Paths are UTF-8 `String` values, so they may carry Unicode characters where the
host accepts such names. A path may be absolute or relative to the process current working
directory; relative paths resolve against `fs::currentDirectory()`. A path that
names something on disk must be non-empty and contain no NUL character; otherwise
the call raises `ErrInvalidArgument`. Two groups are exempt: the three existence
predicates report `FALSE` for an empty path, and the five path-syntax functions
accept any `String`, including an empty one. The path-syntax functions — `fs::pathJoin`,
`fs::pathNormalize`, `fs::pathDirName`, `fs::pathBaseName`, and
`fs::pathExtension` — are byte-oriented and never touch the filesystem, while
`fs::canonicalPath` and `fs::isWithin` consult the disk to resolve `.`, `..`,
and symlinks. Symbolic links in a path are followed (so reads and writes act on
the target) except in `fs::openFileNoFollow` and `fs::openWithin`, which refuse to
open through a symlink at any component of the path (on an old Linux kernel, only
a symlinked final component), and `fs::deleteFile`, which removes the link
itself.

Whole-file functions operate directly on a path. `fs::readText` and
`fs::readBytes` read the entire file in one call; `fs::writeText` and
`fs::writeBytes` replace its contents; `fs::appendText` and `fs::appendBytes` add
to it; and the `fs::writeTextAtomic` and `fs::writeBytesAtomic` variants stage
the new contents in a temporary file and swap it in with an OS rename, so on a filesystem
with atomic rename readers see either the old file or the complete new one (the
atomic-write pages give the caveats). Text functions require and produce well-formed
UTF-8; byte functions transfer a `List OF Byte` verbatim, with no encoding or
newline translation, and so suit binary data.

Handle functions work through the opaque `File` resource type. `fs::open`,
`fs::openFile`, `fs::openFileNoFollow`, `fs::openWithin`, and `fs::createTempFile`
return a `File` (`fs::openWithin` opens a caller-supplied relative name that must
stay beneath a trusted directory);
`fs::openData` returns a `File` over a copy of a `String` or `List OF Byte`
held in memory, so code written against a `File` can read text the program
already has; `fs::readLine`, `fs::readAll`, `fs::readAllBytes`, `fs::readBytesAt`,
`fs::writeAll`, `fs::writeAllBytes`, `fs::eof`, `fs::seek`, and `fs::size` act on
any of them. The open modes are `"read"`/`"r"`, `"write"`/`"w"`,
`"readWrite"`/`"rw"`, and `"append"`/`"a"`; any other string raises
`ErrInvalidArgument`. A `File` is a handle that closes itself when its binding goes out of scope; call `fs::close` only to release it earlier. A
`File` that has been closed — explicitly or when its binding ends — cannot be
used again, not even by a second `fs::close`. Naming the binding again in the
function that closed it is a build error; reaching the closed `File` another way —
through a copy of a record that holds it, or after a function it was passed to
closed it — raises `ErrResourceClosed` at run time. A `File` may be handed to
another thread with `thread::transfer`; reaching it afterwards through another
copy raises `ErrResourceMoved`.

Each `File` handle can independently opt in to output buffering. It is off by
default, so `fs::writeAll`/`fs::writeAllBytes` reach the OS immediately;
`fs::setBuffered(file, TRUE)` instead holds incremental writes in a per-handle
buffer that is drained on `fs::flush(file)`, when it fills, and — mandatorily — on
close — `fs::close`, or the binding going out of scope — so buffered on-disk
data is never stranded.
`fs::setBuffered(file, FALSE)` drains and disables it, and `fs::isBuffered(file)`
reports the current mode. Only incremental handle writes are buffered; whole-file
and atomic writes already issue one write and ignore the setting. A hard crash may
lose buffered bytes not yet flushed; `fs::flush` and closing a handle hand the bytes
to the operating system without waiting for them to reach storage.

Directory functions create (`fs::createDirectory`, `fs::createDirectories`),
remove (`fs::deleteDirectory`), and inspect (`fs::listDirectory`) directories,
read or change the working directory (`fs::currentDirectory`,
`fs::setCurrentDirectory`), and report the host temporary directory
(`fs::tempDirectory`), which is also the default location `fs::createTempFile`
uses when called without one. `fs::listDirectory` returns entry names only,
excluding `.` and `..`, sorted in ascending byte-wise order for deterministic
results. The existence predicates `fs::exists`, `fs::fileExists`, and
`fs::directoryExists` return a `Boolean` and report a missing or unreadable path
as `FALSE` rather than raising; they raise only `ErrInvalidArgument` for a path
containing a NUL character, or `ErrOutOfMemory`."#;

/// Register the `fs` package on the clean-room registry.
pub(crate) fn register(r: &mut Registry) {
    let mut pkg = RegistryPackage::new("fs", MODULE_INTRO, MODULE_DESC);

    // The one opaque owned resource. Semantic-only (no injectable source): it makes
    // `registry().qualified_builtin_type("fs.File")` and
    // `registry::resource_close_function("File")` answer generically. A `File` is
    // thread-sendable and its `close` op (a real host `close`) may fail.
    pkg.add_resource(RegistryResource {
        name: FILE_TYPE,
        export: true,
        description: "An opaque handle to an open file, closed automatically \
                      when its binding goes out of scope.",
        close_function: CLOSE,
        sendable: true,
        // Deliberately empty even though `File` is the one resource that *does*
        // use its record tail: the plan-14-B write buffer (32/40/48) and the
        // plan-14-C read cache (56/64/72/80) are a buffer and a cache that a
        // move intentionally RESETS -- a moved handle starts unbuffered with an
        // empty cache at the fd's current position. Declaring them live would
        // carry a block that lives in the sender's arena. See the zeroing in
        // `copy_resource_to_current_arena`, which is what an undeclared slot
        // gets.
        live_slots: &[],
        unsendable_reason: None,
        close_may_fail: true,
        kind: crate::codegen::resource::ResourceKind::Builtin,
    });

    func_file_exists::register(&mut pkg);
    func_directory_exists::register(&mut pkg);
    func_exists::register(&mut pkg);
    func_read_bytes::register(&mut pkg);
    func_read_text::register(&mut pkg);
    func_write_bytes::register(&mut pkg);
    func_write_text::register(&mut pkg);
    func_write_bytes_atomic::register(&mut pkg);
    func_write_text_atomic::register(&mut pkg);
    func_append_bytes::register(&mut pkg);
    func_append_text::register(&mut pkg);
    func_open::register(&mut pkg);
    func_open_file::register(&mut pkg);
    func_open_file_no_follow::register(&mut pkg);
    func_open_within::register(&mut pkg);
    func_create_temp_file::register(&mut pkg);
    func_open_data::register(&mut pkg);
    func_temp_directory::register(&mut pkg);
    func_read_line::register(&mut pkg);
    func_read_line_raw::register(&mut pkg);
    func_read_all::register(&mut pkg);
    func_read_all_bytes::register(&mut pkg);
    func_write_all::register(&mut pkg);
    func_write_all_bytes::register(&mut pkg);
    func_set_buffered::register(&mut pkg);
    func_is_buffered::register(&mut pkg);
    func_flush::register(&mut pkg);
    func_close::register(&mut pkg);
    func_eof::register(&mut pkg);
    func_size::register(&mut pkg);
    func_seek::register(&mut pkg);
    func_read_bytes_at::register(&mut pkg);
    func_canonical_path::register(&mut pkg);
    func_is_within::register(&mut pkg);
    func_path_join::register(&mut pkg);
    func_path_dir_name::register(&mut pkg);
    func_path_base_name::register(&mut pkg);
    func_path_extension::register(&mut pkg);
    func_path_normalize::register(&mut pkg);
    func_delete_file::register(&mut pkg);
    func_create_directory::register(&mut pkg);
    func_create_directories::register(&mut pkg);
    func_delete_directory::register(&mut pkg);
    func_list_directory::register(&mut pkg);
    func_current_directory::register(&mut pkg);
    func_set_current_directory::register(&mut pkg);

    r.add_package(pkg);
}
