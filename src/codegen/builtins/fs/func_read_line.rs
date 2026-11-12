//! `fs::readLine` — descriptor + docs.
//!
//! Native syscall member: it owns its `Body::abi_function` body, which calls its
//! per-member `lower_fs_*_helper` emitter (in the `gen_*` backends) and finalizes.

use super::{Body, DefaultValue, Implementation, Parameter, RegistryFunction, RegistryPackage};
use crate::codegen::engine::builder::{CodeBuilder, ValueResult};
use crate::codegen::registry::AbiCtx;
use crate::types::ParameterType;

/// `abi_function` body for `fs::readLine` — calls its per-member `lower_fs_*_helper` emitter and finalizes
/// (crypto/io's clean-room shape).
pub(crate) fn lower_fs_read_line(
    builder: &mut CodeBuilder,
    _args: &[ValueResult],
    ctx: &AbiCtx,
) -> Result<ValueResult, String> {
    let symbol = builder.current_symbol.clone();
    let (instructions, relocations, stack_size) = super::gen_read_write::lower_fs_read_line_helper(
        &symbol,
        ctx.platform_imports,
        ctx.platform,
        false,
    )?;
    builder.instructions.extend(instructions);
    builder.relocations.extend(relocations);
    builder.stack_size = stack_size;
    Ok(super::gen_shared::void_result(ctx.call))
}

const INTRO: &str = r#"Read one line of UTF-8 text from an open `File`"#;
const DESC: &str = r#"`fs::readLine` reads a single line from `file` starting at its current read
position, advances the position to just past the line's terminator, and returns
the line as a `String` with the terminator removed. `file` must be an open `File`
resource — such as one returned by `fs::openFile` or `fs::open` — opened in a mode
that permits reading.

A line ends at the first line feed (LF, byte `0x0A`) at or after the current
position. Both LF and CRLF terminators are accepted: when the byte immediately
before the LF is a carriage return (CR, byte `0x0D`) it is treated as part of the
terminator and is also stripped from the returned `String`. A bare CR with no
following LF is not a terminator and is returned as an ordinary character. When
the remaining bytes contain no LF, the entire remainder of the file is returned
as the final line and the position is advanced to end of input; the next call
then fails with `ErrEndOfFile`.

The returned `String` never includes the terminating LF or the CR of a CRLF pair.
An empty line (an LF, or a CRLF, with nothing before it) yields an empty `String`
while still passing over the terminator and advancing the position. The bytes making
up the line are validated as UTF-8 before being returned.

On success the position is left immediately after the terminator (or at
end of input when the last line had no terminator), so repeated calls walk the
file one line at a time. Because end of input is reported as an error rather than
an empty result, use `fs::eof` to test for the end before each call. The function
only reads from and repositions `file`; it does not close it and has no other side
effects.

Reads are served from a transparent per-handle block buffer: internally the file
is read in blocks and lines are handed out from that buffer, so a loop over a
large file runs in linear time rather than re-reading the remainder for every
line. This is invisible — the lines, terminators, EOF point, and errors are
identical to an unbuffered read. A whole-file read (`fs::readAll`,
`fs::readAllBytes`) or a write (`fs::writeAll`) on the same handle transparently
reconciles the buffer first, so mixing them with `fs::readLine` sees the exact
logical position.

Thread cancellation is cooperative: a read already waiting on the host is not
interrupted. A worker that must stop promptly should check
`thread::isCancelled` between reads rather than expect a blocked one to be cut
short.

`ErrEndOfFile` means no bytes remain, `ErrEncoding` that the line is not valid
UTF-8, `ErrReadFailed` that the host read failed, `ErrWriteFailed` that output
still buffered on `file` (see `fs::setBuffered`) could not be written out before
the read, `ErrResourceClosed` that
`file` has been closed, and `ErrResourceMoved` that it was handed to another
thread with `thread::transfer`. `ErrOutOfMemory` means the program ran out of
memory."#;
const EX: &str = r#"Read the first line of a file. The file lives in a scratch directory under the
temporary directory, and `fs::close` releases it before it is deleted:

```
IMPORT fs
IMPORT io

FUNC main() AS Nothing
  LET dir AS String = fs::pathJoin([fs::tempDirectory(), "mfb-readLine-1"])
  fs::createDirectories(dir)
  LET data AS String = fs::pathJoin([dir, "data.txt"])
  fs::writeText(data, "first line\nsecond line\n")
  RES f = fs::openFile(data)
  io::print(fs::readLine(f))
  fs::close(f)
  fs::deleteFile(data)
  fs::deleteDirectory(dir)
END FUNC
```

Read every line until end of input:

```
IMPORT fs
IMPORT io

FUNC main() AS Nothing
  LET dir AS String = fs::pathJoin([fs::tempDirectory(), "mfb-readLine-2"])
  fs::createDirectories(dir)
  LET data AS String = fs::pathJoin([dir, "data.txt"])
  fs::writeText(data, "first line\nsecond line\n")
  RES f = fs::openFile(data)
  WHILE NOT fs::eof(f)
    io::print(fs::readLine(f))
  END WHILE
  fs::close(f)
  fs::deleteFile(data)
  fs::deleteDirectory(dir)
END FUNC
```"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_function(RegistryFunction {
        name: "readLine",
        intro: INTRO,
        desc: DESC,
        example: EX,
        expected_arguments: Some("File"),
        internal_only: false,
        implementations: vec![Implementation {
            params: vec![Parameter {
                name: "file",
                desc: "An open `File` resource to read from, positioned at the start of the line \
                       to read. Must not have been closed and must have been opened in a mode that \
                       permits reading.",
                aliases: &[],
                ty: ParameterType::named(super::FILE_TYPE_ID),
                default: DefaultValue::None,
            }],
            return_type: ParameterType::String,
            errors: vec![
                "ErrOutOfMemory",
                "ErrReadFailed",
                "ErrWriteFailed",
                "ErrEndOfFile",
                "ErrEncoding",
                "ErrResourceClosed",
                "ErrResourceMoved",
            ],
            body: Body::abi_function(lower_fs_read_line),
        }],
    });
}
