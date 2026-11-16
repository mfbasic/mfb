//! `fs::readBytes` — descriptor + docs.
//!
//! Native syscall member: it owns its `Body::abi_function` body, which calls its
//! per-member emitter in the `gen_*` backends and finalizes.

use super::{Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage};
use crate::codegen::engine::builder::{CodeBuilder, ValueResult};
use crate::codegen::registry::AbiCtx;
use crate::types::ParameterType;

/// `abi_function` body for `fs::readBytes` — calls its per-member `lower_fs_*_helper` emitter and finalizes
/// (crypto/io's clean-room shape).
pub(crate) fn lower_fs_read_bytes(
    builder: &mut CodeBuilder,
    _args: &[ValueResult],
    ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    let symbol = builder.current_symbol.clone();
    let (instructions, relocations, stack_size) =
        super::gen_atomic_write::lower_fs_read_bytes_path_helper(
            &symbol,
            ctx.platform_imports,
            ctx.platform,
        )?;
    builder.instructions.extend(instructions);
    builder.relocations.extend(relocations);
    builder.stack_size = stack_size;
    Ok(super::gen_shared::void_result(ctx.call))
}

const INTRO: &str = r#"Read an entire file into a `List OF Byte`"#;
const DESC: &str = r#"`fs::readBytes` opens the file named by `path` for reading, reads its complete
contents into a single `List OF Byte`, closes the file, and returns the byte
list. The whole file is read in one call — there is no streaming and no partial
result. Bytes are returned exactly as stored on disk, with no encoding, decoding,
or newline translation, so the function is suitable for binary data as well as
text.

The file is always closed before the function returns, whether the read
succeeded or failed. `fs::readAllBytes` does the same thing for a file you have
already opened. The returned list's length equals the byte length of the file
at the moment it is read, so an empty file yields an empty `List OF Byte`. On
Linux a `/proc` or `/sys` file, which does not report its length the way a stored
file does, is read up to its end, so `fs::readBytes("/proc/self/cmdline")` returns
the program's NUL-separated arguments.

The final path component is followed when it is a symlink, so reading through a
symlink reads the target file. `path` is interpreted as UTF-8 bytes and passed to
the host filesystem; it may be absolute or relative to the current working
directory, and may contain Unicode characters when the host filesystem accepts
those names. The string must not be empty and must not contain an embedded NUL
byte, because the host `open` call requires a NUL-terminated path. Apart from
opening and closing the file, the call has no side effects.

An empty `path`, or one containing a NUL byte, raises `ErrInvalidArgument`. When
the file cannot be read the error says why: `ErrPathNotFound` if it does not
exist, `ErrAccessDenied` if permission is refused, and `ErrInvalidPath` if
`path` cannot name a file — it names a directory, a name in it is too long, a
file is used as a directory, or it is a loop of symbolic links. Any other
refusal to open, and a failure while reading, raises `ErrReadFailed`.
`ErrOutOfMemory` means the program ran out of memory."#;
const EX: &str = r#"Read a binary file into a byte list. The file lives in a scratch directory
under the temporary directory and is removed afterwards:

```
IMPORT collections
IMPORT fs
IMPORT io

FUNC main() AS Nothing
  LET dir AS String = fs::pathJoin([fs::tempDirectory(), "mfb-readBytes-1"])
  fs::createDirectories(dir)
  LET data AS String = fs::pathJoin([dir, "data.bin"])
  LET written AS List OF Byte = [0b, 1b, 2b, 255b]
  fs::writeBytes(data, written)
  LET bytes AS List OF Byte = fs::readBytes(data)
  io::print(toString(len(bytes)) & " bytes, last " & toString(toInteger(collections::get(bytes, 3))))
  fs::deleteFile(data)
  fs::deleteDirectory(dir)
END FUNC
```

Report the size of a file in bytes:

```
IMPORT fs
IMPORT io

FUNC main() AS Nothing
  LET dir AS String = fs::pathJoin([fs::tempDirectory(), "mfb-readBytes-2"])
  fs::createDirectories(dir)
  LET data AS String = fs::pathJoin([dir, "notes.txt"])
  fs::writeText(data, "first line\nsecond line\n")
  LET bytes AS List OF Byte = fs::readBytes(data)
  io::print("size: " & toString(len(bytes)))
  fs::deleteFile(data)
  fs::deleteDirectory(dir)
END FUNC
```"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "readBytes",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: Some("String"),
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![Parameter {
                name: "path",
                desc: "The filesystem path of the file to read, as UTF-8 bytes; absolute or \
                       relative to the current working directory. Must be non-empty and free of \
                       embedded NUL bytes.",
                aliases: &[],
                ty: ParameterType::String,
                default: DefaultValue::None,
            }],
            return_type: ParameterType::list_of(ParameterType::Byte),
            errors: vec![
                "ErrOutOfMemory",
                "ErrReadFailed",
                "ErrPathNotFound",
                "ErrInvalidPath",
                "ErrAccessDenied",
                "ErrInvalidArgument",
            ],
            body: Body::abi_function(lower_fs_read_bytes),
        }],
    });
}
