//! `thread::transfer` — hand an open resource to the other side.

use crate::codegen::registry::{Body, RegistryPackage};
use crate::types::ParameterType;

use super::{function, lowering, overload_errs, transfer_params};

const INTRO: &str = r#"Hand an open resource across to the other end of a thread."#;

const DESC: &str = r#"`transfer` hands the open handle `res` to the thread's other side, where
`thread::accept` picks it up. This is the resource channel, entirely separate
from the message channel, so a thread can be passing data and resources at the
same time.

**The call takes the handle.** Unlike everything else here, `res` is not copied:
there is one open file or socket, and after a successful transfer the sending
binding is closed and cannot be used again — `thread::accept` produces the same
open handle at the other end. If the transfer fails, the sending binding is
still open, so a `TRAP` handler can close it or try again.

It works from both ends, decided by the handle you pass: your `Thread` handle
sends the resource *to* the worker, the worker's own `ThreadWorker` handle sends
it back *to* the parent.

The thread's type has to declare the resource channel — `Thread OF Msg RES Res
TO Out`, or `Thread OF RES Res TO Out` for a thread that carries only resources.
A thread declared without one has nothing to transfer over.

Only some resource types may cross at all. These may — `fs::File`,
`tcp::Socket`, `tcp::Listener`, `udp::Socket`, `tls::Socket`, `tls::Listener`
and a `Thread` itself — so a server may accept on one thread and hand each
connection to a worker, and a coordinator thread may be handed the threads it
waits for. A `Thread` handed over keeps running; the thread that accepts it now
holds it, waits for it and closes it.

A `ThreadWorker` never crosses: a worker's own handle belongs to that worker for
as long as it runs.

These five may not, each for a reason of its own:

| type | why it stays put |
| --- | --- |
| `process::Process` | it holds the child's pipes and collects the child from the thread that started it |
| `audio::AudioInput` | a capture stream is driven from the thread that opened it |
| `audio::AudioOutput` | a playback stream waits for room from the thread that opened it |
| `canvas::Image` | it belongs to the drawing surface's thread |
| `canvas::Font` | it belongs to the drawing surface's thread |

A resource your own project declares may cross when it is declared
`THREAD_SENDABLE`. Resources are never allowed on the message channel, so this
is the only way one moves between threads.

Like the message queue, the resource queue is bounded, and `transfer` waits up
to `timeoutMs` milliseconds for room in it. If the queue is still full when that
time runs out, `transfer` raises `ErrTimeout` and the handle is still open. A
negative `timeoutMs` raises `ErrInvalidArgument`. `ErrResourceClosed` means the handle behind the thread was already closed, and `ErrResourceMoved` that it was handed to another thread with `thread::transfer`. The same two errors are raised for `res` itself: a handle that was already closed (say, by a function it was passed to) or already handed over by an earlier `transfer` is refused before anything is sent, so `thread::accept` on the other side only ever gets an open handle. If the calling thread is cancelled with `thread::cancel` while waiting, it raises `ErrInterrupted`. `ErrOutOfMemory` means the program ran out of memory.

An `fs::File` with buffering turned on (`fs::setBuffered`) has its pending bytes
written out first, exactly as `fs::close` would, so nothing written before the
transfer is lost; the receiving side gets the handle unbuffered. If that write
fails, `transfer` raises `ErrWriteFailed`, nothing is handed over, and the file is
still open and buffered on the sending side with its bytes kept.

An `fs::File` also arrives at the position you had read it to: after
`fs::readLine` on the sending side, the receiving side's next read returns the
next line, not whatever followed the block `readLine` read ahead. A file that
cannot move its position back — a named pipe, a socket or a terminal opened by
path — cannot be handed over once `readLine` has read ahead on it: `transfer`
raises `ErrReadFailed`, nothing is handed over, and the file stays open on the
sending side with nothing lost, so `fs::readLine` there still returns the next
line."#;

const EX: &str = r#"Open a file and hand it to a worker to write:

```
IMPORT io
IMPORT thread
IMPORT fs
IMPORT workers

FUNC main AS Integer
  RES t AS Thread OF RES fs::File TO Integer = thread::start(workers::fileWriter, 0)
  RES f AS fs::File = fs::open("/tmp/handover.txt", "write")
  thread::transfer(t, f, 2000)
  LET done AS Integer = thread::waitFor(t)
  io::print("worker returned " & toString(done))
  io::print(fs::readText("/tmp/handover.txt"))
  RETURN 0
END FUNC
```"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    // Either-kind resource-plane members → two kind-split, resource-ONLY overloads.
    // The handle's msg/out are wildcards (a resource plane rides any data plane); only
    // `res` is captured, so a data-only handle (`res: Nothing`) is rejected by strict.
    pkg.add_function(function(
        "transfer",
        Some("Thread OF Msg RES Res TO Out or ThreadWorker OF Msg RES Res TO Out, Res, Integer"),
        (INTRO, DESC, EX),
        vec![
            overload_errs(
                transfer_params(false),
                ParameterType::Nothing,
                Body::abi_function_aliased(
                    lowering::lower_transfer,
                    &["transferResource", "emitResource"],
                ),
                vec![
                    "ErrInterrupted",
                    "ErrInvalidArgument",
                    "ErrOutOfMemory",
                    "ErrReadFailed",
                    "ErrResourceClosed",
                    "ErrResourceMoved",
                    "ErrTimeout",
                    "ErrWriteFailed",
                ],
            ),
            overload_errs(
                transfer_params(true),
                ParameterType::Nothing,
                Body::abi_function_aliased(
                    lowering::lower_transfer,
                    &["transferResource", "emitResource"],
                ),
                vec![
                    "ErrInterrupted",
                    "ErrInvalidArgument",
                    "ErrOutOfMemory",
                    "ErrReadFailed",
                    "ErrResourceClosed",
                    "ErrResourceMoved",
                    "ErrTimeout",
                    "ErrWriteFailed",
                ],
            ),
        ],
    ));
}
