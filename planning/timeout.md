# Built-ins that wait and have no timeout (2026-11-09)

Owner request (bug-1470): "make a list of all the functions that wait and dont have a timeout".

## The rule

Spec `language builtin-functions` §18.4 "Timeout convention": every built-in that can wait takes an optional
trailing `timeoutMs AS Integer`. Omitted means unbounded, `0` is one attempt, `> 0` waits up to that long (clamped to
`2147483647` where the host takes a C `int`), and `< 0` raises `ErrInvalidArgument`. A **readiness query** returns
its not-ready value on the deadline; a **producing call** raises `ErrTimeout`. Owner ruling (2026-11-09): "follow
the standard timeout rules and names for all timeouts everywhere and always."

## What "waits" means here

A call is listed when it can block for an unbounded time on something outside the program's own computation. That
includes a child process, another thread, a queue, a peer, the resolver, a pipe/FIFO/terminal/device, the UI or
graphics thread, an audio device, or the OS entropy pool. It must also have no `timeoutMs` parameter at all. A wait
is listed even when it only happens in one situation (a FIFO path, a full stdout pipe, `MFB_CANVAS_SYNC`). The
"Waits on" column names that situation.

Not listed:

- Members that take `timeoutMs`. Their omitted form is unbounded by design, which is the convention.
- Short internal lock sections.
- Regular-file I/O that ends on its own.
- `os::sleep(ms)`. It is a duration, not a wait bound (owner, bug-1127), so it is outside the convention.

## How this was found

From the lowerings, not from names:

- Every registry implementation's parameters were dumped by a throwaway registry test (`/tmp/bs41b-registry-dump.txt`).
- Every blocking host call and wait loop in the runtime helpers was then followed back to the member that reaches it.

Each citation below was checked to exist with `grep -E "fn <symbol>\b" <file>` (or `FUNC <name>` for package
source).

Commands, from the repository root:

```
git grep -l -E '"(waitpid|WaitForSingleObject|GetExitCodeProcess|pthread_cond_wait|pthread_join|SleepConditionVariableSRW|ReadFile|WriteFile|recv|recvfrom|accept|connect|getaddrinfo|nanosleep|usleep|Sleep|SSL_read|SSL_write|SSL_connect|SSL_accept|dispatch_semaphore_wait|fcntl|sem_wait|read|write|WSAPoll|poll|snd_pcm_readi|snd_pcm_writei|AudioQueueStart|GetMessageW)"' -- src/codegen src/target
grep -rnoE '"(_?)(waitpid|wait4|pthread_join|pthread_cond_wait|pthread_cond_timedwait|pthread_mutex_lock|poll|ppoll|select|nanosleep|usleep|flock|fcntl|read|write|writev|open|openat|WaitForSingleObject|WaitForMultipleObjects|Sleep|SleepEx|ReadFile|WriteFile|WriteConsoleW|ReadConsoleW|ReadConsoleInputW|CreateFileW|PeekNamedPipe|GetExitCodeProcess|SleepConditionVariableSRW|AcquireSRWLockExclusive|EnterCriticalSection|LockFileEx|tcdrain|fsync|FlushFileBuffers|ioctl)"' src/codegen/builtins/{process,thread,fs,io,term,os} src/codegen/runtime/thread
grep -rlE 'pthread_cond_wait|pthread_cond_timedwait|pthread_mutex_lock|dispatch_semaphore_wait|WaitForSingleObject|SleepConditionVariable|snd_pcm_(writei|readi|drain|wait)|AudioQueue(Stop|Dispose|Start)|nanosleep|"Sleep"|usleep|getentropy|getrandom|BCryptGenRandom|pthread_join' src/codegen/builtins src/codegen/runtime
grep -rlE 'waitUntilDone|SendMessageW|dispatch_sync|g_main_context_invoke|sem_wait|waitUntilCompleted|vkQueueWaitIdle|vkAcquireNextImageKHR' src
grep -rn 'getaddrinfo\|GetAddrInfo\|NetSymbol::GetAddrInfo' src/codegen
grep -rn 'emit_wait_bounded(\|DISPATCH_TIME_FOREVER\|emit_cancel_drain(\|dispatch_semaphore_wait' src/codegen/builtins/tls/gen_macos
grep -rn 'SO_LINGER\|"shutdown"' src/codegen
grep -n 'SO_SNDTIMEO\|setWriteTimeout' src/codegen/builtins/http/*.rs
```

All paths below are relative to `src/`. The http and canvas package bodies are MFBASIC source held as `r#"…"#`
strings in `.rs` files, so they are cited as `file:FUNC name`.

**Count: 57 public members**, listed in the main table:

| Package | Members |
| --- | --- |
| process | 3 |
| thread | 1 |
| fs | 16 |
| io | 6 |
| term | 4 |
| csv | 2 |
| net | 1 |
| tcp | 1 |
| udp | 2 |
| tls | 1 |
| http | 7 |
| audio | 5 |
| canvas | 4 |
| app | 3 |
| crypto | 1 |

Two further groups are listed separately and not counted: 6 members bounded only by a socket-option setter, and the
internal or indirect waits.

## Public members with no `timeoutMs`

Columns: member and every form · what it waits on · how it ends today without a deadline · evidence (lowering →
blocking host call) · §18.4 class if it gained a timeout.

### process, thread

| Member | Waits on | Ends today | Evidence | If timed |
| --- | --- | --- | --- | --- |
| `process::waitFor(p)` | child exit | **Ends:** the child exits; `ErrResourceClosed` if detached or closed. A child that never exits waits forever. | **Unix:** `codegen/builtins/process/func_wait_for.rs:lower_process_waitfor_helper_posix`, a `waitpid(WNOHANG)` + `poll` drain loop, then a blocking `waitpid(pid, &st, 0)` once both pipes hit EOF. **Windows:** `:lower_process_waitfor_helper_win`, a `PeekNamedPipe`/`ReadFile`/`Sleep(1)` loop, then `WaitForSingleObject(h, INFINITE)`. | producing (exit code; `ErrTimeout`) |
| `process::receive(p)`, `receive(p, from)` | a full line on the child's stdout/stderr pipe | newline, or EOF (`ErrResourceClosed` with nothing buffered) | `codegen/builtins/process/func_receive.rs:lower_process_receive_helper_posix` (blocking `read`); `:lower_process_receive_helper_win` (`ReadFile`) | producing |
| `process::receiveBytes(p)`, `receiveBytes(p, from)` | at least one byte on the pipe | data, or EOF (`ErrResourceClosed`) | `codegen/builtins/process/func_receive_bytes.rs:lower_process_receivebytes_helper_posix` (`read`); `:lower_process_receivebytes_helper_win` (`ReadFile`) | producing |
| `thread::waitFor(t)` | the worker reaching `COMPLETED` | **Ends:** the worker returns or fails. `thread::cancel` only sets a flag, so a worker that never checks it never completes. | `codegen/runtime/thread/runtime_helpers_thread/handle.rs:simple_thread_handle_helper` (`ThreadSimpleOp::WaitFor`): **Unix:** `pthread_cond_wait`. **Windows:** `SleepConditionVariableSRW(INFINITE)`. Then `pthread_join` / `WaitForSingleObject(INFINITE)`. | producing (the result; `ErrTimeout`) |

### fs

fs never opens with `O_NONBLOCK` and does not refuse a FIFO or device path. Every path-based call on a FIFO
therefore goes through a blocking `open` (`codegen/builtins/fs/gen_open.rs:open_flag_set`). On Windows,
`CreateFileW` on a busy pipe fails at once, so the open waits are a Unix concern. The write and read waits apply on
both hosts.

| Member | Waits on | Ends today | Evidence | If timed |
| --- | --- | --- | --- | --- |
| `fs::open(path, mode)`; `fs::openFile(path[, mode])`; `fs::openFileNoFollow(path[, mode])`; `fs::openWithin(root, relPath[, mode])` | **Unix:** `open` on a FIFO until a peer opens the other end | a peer opens it | `codegen/builtins/fs/gen_open.rs:lower_fs_open_helper`, `:lower_fs_open_within_helper` → `platform.emit_open_file` (`open`; Windows `CreateFileW`) | producing |
| `fs::readText(path)`, `fs::readBytes(path)` | **Unix:** `open` on a FIFO | a writer opens it; the following `lseek` then fails (`ErrReadFailed`) | `codegen/builtins/fs/gen_atomic_write/read_path.rs:lower_fs_read_text_path_helper`, `:lower_fs_read_bytes_path_helper` → `open` | producing |
| `fs::writeText(path, value)`, `fs::writeBytes(path, bytes)`, `fs::appendText(path, value)`, `fs::appendBytes(path, bytes)` | **Unix:** `open(O_WRONLY)` on a FIFO until a reader opens. **Both hosts:** `write` while the pipe is full. | the reader drains, or closes (EPIPE → `ErrWriteFailed`) | `codegen/builtins/fs/gen_atomic_write/mod.rs:lower_fs_write_path_helper` → `open`, `write` loop (Windows `WriteFile`) | producing |
| `fs::readLine(file)` | `read` on a FIFO, tty or device handle | LF, or EOF (`ErrEndOfFile`) | `codegen/builtins/fs/gen_read_write/line.rs:lower_fs_read_line_helper` → `platform.emit_read_file` (`read` / `ReadFile`) | producing |
| `fs::writeAll(file, value)`, `fs::writeAllBytes(file, bytes)` | `write` to a full pipe/FIFO | the reader drains or closes (`ErrWriteFailed`) | `codegen/builtins/fs/gen_read_write/mod.rs:lower_fs_write_all_helper`, `:lower_fs_write_all_bytes_helper` → `write` / `WriteFile` loop | producing |
| `fs::flush(file)`, `fs::setBuffered(file, enabled)`, `fs::close(file)` | draining the handle's write buffer into a full pipe/FIFO | as `writeAll` | `codegen/builtins/fs/gen_handle.rs:lower_fs_flush_helper`, `:lower_fs_set_buffered_helper`, `:lower_fs_close_helper` → `:lower_fs_file_drain` → `write` | producing |

### io, term, csv

| Member | Waits on | Ends today | Evidence | If timed |
| --- | --- | --- | --- | --- |
| `io::print(String)`, `print(AttributedString)`, `io::write(String)`, `write(AttributedString)`, `io::printError(value)`, `io::writeError(value)`, `io::flush()`, `io::setBuffered(enabled)` | **Unix:** `write(1\|2)` while stdout/stderr is a full pipe or a tty paused by XOFF. **Windows:** console `WriteFile`. | the consumer drains; a closed reader raises SIGPIPE | `codegen/builtins/io/gen_write_family.rs:lower_write_family`, `:emit_fd_write_all`; `codegen/io/stdout/io_stdout.rs:lower_stdout_drain` (reached from flush, setBuffered and the buffered writers) | producing |
| `term::on()`, `term::off()`, `term::sync()`, `term::enableMouse(enabled)` | the stdout `write`, as `io::print` | as `io::print`; `on`'s kitty probe is bounded by `KITTY_PROBE_MS` | `codegen/term/core/term/screen_mode.rs:emit_on`, `:emit_off`; `codegen/term/grid/term_grid/present.rs:emit_grid_present`; `codegen/term/core/term/mouse.rs:emit_enable_mouse` | producing |
| `csv::readRow(file[, delimiter, quote])`, `csv::parse(file AS fs.File[, delimiter, quote])` | `read` on a FIFO/tty file, through `fs::readLineRaw` | LF or EOF | `codegen/builtins/csv/func_read_row.rs:FUNC __csv_readRow`, `codegen/builtins/csv/helper_scan.rs:FUNC __csv_scan` → `fs::readLineRaw` → `codegen/builtins/fs/gen_read_write/line.rs:lower_fs_read_line_helper` (`read` / `ReadFile`) | producing |

### net, tcp, udp, tls

DNS is never bounded by MFBASIC. `getaddrinfo` runs before any deadline, and it runs on every host, including inside
`tcp::connect`, `tls::connect` (OpenSSL, Schannel) and `net::ping`, even when those get a `timeoutMs` (bug-1472).

| Member | Waits on | Ends today | Evidence | If timed |
| --- | --- | --- | --- | --- |
| `net::lookup(host[, port])` | DNS (`port` is only copied into the results, never a bound) | the OS resolver's own timeout/retry | `codegen/builtins/net/gen_io.rs:lower_net_lookup_helper` → `getaddrinfo` (`codegen/os/socket/shared/mod.rs:net_symbol`) | producing |
| `tcp::listen(host, port[, backlog])` | DNS when `host` is a name | resolver limit; `bind`/`listen` do not block | `codegen/os/socket/shared/endpoint.rs:lower_net_listen_tcp_helper` → `:lower_net_endpoint_helper` → `getaddrinfo` | producing |
| `udp::bind(host, port)` | DNS when `host` is a name | resolver limit | `codegen/builtins/udp/gen_io.rs:lower_net_bind_udp_helper` → `getaddrinfo` | producing |
| `udp::send(sock, to, bytes)`, `send(sock, to, text)` | DNS on `to.host` before every `sendto`. The `sendto` itself is bounded by `setWriteTimeout`; the DNS is not. | resolver limit | `codegen/builtins/udp/gen_io.rs:lower_net_send_to_helper` → `getaddrinfo`, `sendto` | producing |
| `tls::listen(host, port, certPath, keyPath[, backlog])` | **Linux/Windows:** DNS on a host name. **macOS:** Network.framework listener start. | **Linux/Windows:** resolver limit. **macOS:** `ready` or `failed`. A listener stuck in `waiting` loops forever. | **Linux:** `codegen/builtins/tls/gen_openssl/listen.rs:lower_tls_listen_openssl` → `getaddrinfo`. **Windows:** `codegen/builtins/tls/gen_schannel_server.rs:lower_tls_listen` → `getaddrinfo`. **macOS:** `codegen/builtins/tls/gen_macos/server/listen/start.rs:emit_listen_start` → `dispatch_semaphore_wait(DISPATCH_TIME_FOREVER)` loop. | producing |

### http

The http package holds internal constants in `codegen/builtins/http/helper_limits.rs`:

| Constant | Value |
| --- | --- |
| `__HTTP_CONNECT_TIMEOUT_MS` | 30000 |
| `__HTTP_READ_TIMEOUT_MS` | 30000 |
| `__HTTP_SERVER_IDLE_TIMEOUT_MS` | 10000 |
| `__HTTP_SERVER_REQUEST_TIMEOUT_MS` | 60000 |

The user cannot set them. The waits listed below are the ones they do not cover.

| Member | Waits on | Ends today | Evidence | If timed |
| --- | --- | --- | --- | --- |
| `http::server(port[, host, backlog])` | as `tcp::listen` (DNS on a host name) | resolver limit | `codegen/builtins/http/func_server.rs:FUNC __http_server` → `tcp::listen` | producing |
| `http::serverSSL(port, certPath, keyPath[, host, backlog])` | as `tls::listen` | as `tls::listen` | `codegen/builtins/http/func_server_ssl.rs:FUNC __http_serverSSL` → `tls::listen` | producing |
| `http::handleRequest(listener AS tcp.Listener, routes)`, `handleRequest(listener AS tls.Listener, routes)` | **Accept:** `tcp::accept`/`tls::accept` with no timeout; for TLS this includes the handshake. **Response:** the `tcp::write`/`tls::write`; http never sets a write timeout. | **Accept:** a client connects (and completes the handshake). **Response:** the client reads, or resets. Reading the request is bounded by the 10 s idle / 60 s request constants. | `codegen/builtins/http/func_handle_request.rs:FUNC __http_handleRequest`, `:FUNC __http_handleRequestSSL`. TCP accept: `codegen/builtins/tcp/gen_io.rs:lower_net_accept_helper` (blocking `accept`). TLS accept: `codegen/builtins/tls/gen_openssl/accept.rs:lower_tls_accept_openssl` (blocking `SSL_accept`). Write: `codegen/builtins/tcp/gen_io.rs:lower_net_write_helper` (`send`). | producing |
| `http::read(url[, headers, method])`, `http::write(url, body[, headers, method])`, `http::startRead(url[, headers, method])` | **DNS** inside the connect. The 30 s connect deadline does not cover `getaddrinfo` on Linux/Windows. **Request:** writing the request; no write timeout. | **DNS:** resolver limit. **Request:** the server reads, or resets. The response wait is bounded per wait by `__HTTP_READ_TIMEOUT_MS`. | `codegen/builtins/http/helper_start_exchange.rs:FUNC __http_startExchange` → `tcp::connect`/`tls::connect(…, __HTTP_CONNECT_TIMEOUT_MS)`. DNS: `codegen/os/socket/shared/endpoint.rs:lower_net_endpoint_helper` (`getaddrinfo` before the poll deadline). Request write: `tcp::write`/`tls::write`. | producing |
| `http::pump(stream)` (https) | `SSL_read` on a blocking socket after a readable poll; a partial TLS record holds it | **Ends:** the rest of the record arrives, or the peer closes. Plain-TCP pump does not block. **Checked:** OpenSSL. **Not checked:** macOS. | `codegen/builtins/http/func_pump.rs:FUNC __http_pump` → `codegen/builtins/http/helper_read_tls.rs:FUNC __http_readTls`. Poll: `codegen/builtins/tls/gen_openssl/io.rs:lower_tls_poll_openssl` (`SSL_pending` or `poll`). Read: `:lower_tls_read_openssl` (`SSL_read`). | producing |

### audio, canvas, app, crypto

| Member | Waits on | Ends today | Evidence | If timed |
| --- | --- | --- | --- | --- |
| `audio::write(output, bytes)` | **macOS:** a free AudioQueue buffer. **Linux:** room in the ALSA ring. **Windows:** bounded (`max(200 ms, 2 × buffer)`, then `ErrAudioDevice`). | **macOS:** the output callback returns a buffer. **Linux:** `snd_pcm_writei` returns, or recover fails (`ErrAudioDevice`). A device that stops calling back or stalls without an error waits forever. | **macOS:** `codegen/builtins/audio/gen_macos_io.rs:lower_write` → untimed `pthread_cond_wait`. **Linux:** `codegen/builtins/audio/gen_alsa_io.rs:lower_write` → `snd_pcm_writei` on a blocking PCM. | producing |
| `audio::play(output, tracks)`, `play(output, mml)` | as `audio::write` | as `audio::write` | `codegen/builtins/audio/helper_play_samples.rs:FUNC __audio_playSamples` → `audio::write` | producing |
| `audio::close(stream AS AudioOutput)` (the `AudioInput` form does not wait) | playback drain (**macOS, Linux**; **Windows:** stops without draining) | the queue plays out; a stalled stream never does | **macOS:** `codegen/builtins/audio/gen_macos_stream/mod.rs:lower_close_output` → `pthread_cond_wait` drain loop. **Linux:** `codegen/builtins/audio/gen_alsa_stream.rs:lower_close` → `snd_pcm_drain`. | producing |
| `audio::openOutput([device,] sampleRate, channels, bufferFrames)`, `audio::openInput([device,] sampleRate, channels, bufferFrames)` | **Linux only:** a blocking-mode `snd_pcm_open` on a busy device | the device is freed (inferred from the blocking open mode, not measured) | `codegen/builtins/audio/gen_alsa_stream.rs:lower_open` → `snd_pcm_open(&pcm, name, stream, 0)` | producing |
| `canvas::waitFrame()` | the graphics thread picking up the owed redraw, then the display-interval floor (that part is timed) | the pickup, or `STOPPING`. A graphics thread stuck mid-frame never picks up. | `codegen/builtins/canvas/func_wait_frame.rs:FUNC __canvas_waitFrame` → `canvas::awaitPickup` → `codegen/builtins/canvas/func_graphics.rs:lower_await_pickup` → `codegen/runtime/canvas/frame_sync.rs:emit_await_pickup` (untimed `pthread_cond_wait`; Windows `SleepConditionVariableSRW(INFINITE)`) | producing |
| `canvas::present(items)`, `canvas::presentLayers(layers)`, `canvas::setBytes(image, pixels)`: only when `MFB_CANVAS_SYNC` is set (and for `setBytes`, only when a live scene names the image) | the frame counter reaching the wanted frame | a `frameDone` broadcast; the loop has no `STOPPING` check | `codegen/builtins/canvas/func_present.rs:FUNC __canvas_present`, `func_present_layers.rs`, `func_set_bytes.rs` → `canvas::syncFrame` → `codegen/builtins/canvas/func_graphics.rs:lower_sync_frame` → `codegen/runtime/canvas/frame_sync.rs:emit_sync_frame` (untimed `pthread_cond_wait`) | producing |
| `app::setMode(mode)` | the UI thread running the surface reconcile (headless: skipped) | the UI thread services it. **GTK:** a window closed mid-wait can leave it waiting. | **macOS:** `target/macos_aarch64/app/mod.rs:emit_reconcile_seam` → `target/macos_aarch64/app/bootstrap.rs:emit_reconcile_marshal_helper` (`performSelectorOnMainThread:…waitUntilDone:YES`). **GTK:** `target/linux_gtk/bootstrap.rs:emit_reconcile_seam` (`g_idle_add` + `sem_wait`). **Windows:** `target/win_x86_64/app/mod.rs:emit_reconcile_seam` (`SendMessageW`). | producing |
| `app::setTitle(title)`, `app::setFullscreen(on)` | the UI-thread window sync (macOS, Windows; GTK is fire-and-forget) | the main thread / message pump services it | **macOS:** `target/macos_aarch64/app/window.rs:emit_window_sync_seam` (`waitUntilDone:YES`). **Windows:** `target/win_x86_64/app/window.rs:emit_window_sync_seam` (`SendMessageW`). | producing |
| `crypto::randomBytes(count)`, reached also by `randomInt`, `uuid4`, `uuid7`, `ulid`, and key `generate`/`encrypt` | OS entropy | **Ends:** returns, or a nonzero status raises. Blocks only until the kernel pool is initialised (early boot; inferred, not measured). | `codegen/builtins/crypto/func_random_bytes.rs:lower_random_bytes` → `getentropy` (Unix) / `BCryptGenRandom` (Windows) | producing |

## Bounded only by a socket-option setter (not counted)

§18.4 already treats these as bounded by `setReadTimeout`/`setWriteTimeout`. A fresh socket is unbounded, and the
bound applies to each recv/send call, not to the whole operation.

| Member | Evidence |
| --- | --- |
| `tcp::read` | `codegen/builtins/tcp/gen_io.rs:lower_net_read_helper` → `recv` |
| `tcp::write` (bytes, text) | `codegen/builtins/tcp/gen_io.rs:lower_net_write_helper` → `send` loop |
| `udp::receive` | `codegen/builtins/udp/gen_io.rs:lower_net_receive_from_helper` → `recvfrom` |
| `tls::read` | **Linux:** OpenSSL `SSL_read`. **Windows:** `codegen/builtins/tls/gen_schannel_read_close.rs:lower_tls_read` → `recv`. **macOS:** `codegen/builtins/tls/gen_macos/client/read.rs:lower_tls_read_macos`, which waits forever when no timeout is set. |
| `tls::write` (bytes, text) | **Linux:** OpenSSL `SSL_write`. **Windows:** `codegen/builtins/tls/gen_schannel_io.rs:lower_tls_write`. **macOS:** `codegen/builtins/tls/gen_macos/client/write.rs:lower_tls_write_macos`. |
| `tls::close(sock)`, `close(listener)` | **Linux:** `codegen/builtins/tls/gen_openssl/close.rs:lower_tls_close_openssl` (one `SSL_shutdown` send). **macOS:** `codegen/builtins/tls/gen_macos/client/close.rs:lower_tls_close_macos` and `codegen/builtins/tls/gen_macos/server/close_listener.rs:lower_tls_close_listener_macos` → `codegen/builtins/tls/gen_macos/server/mod.rs:emit_cancel_drain`, a `DISPATCH_TIME_FOREVER` wait on the local cancel. |

## Internal or indirect waits that user code reaches

| Reached by | Waits on | Evidence |
| --- | --- | --- |
| scope-exit close of a `RES fs.File` (op `fs.close`) | buffer drain into a full pipe, as `fs::close` | `codegen/builtins/fs/gen_handle.rs:lower_fs_close_helper` → `:lower_fs_file_drain` |
| `fs::readLineRaw` (internal; via `csv::readRow`, `csv::parse(File)`) | as `fs::readLine` | `codegen/builtins/fs/gen_read_write/line.rs:lower_fs_read_line_helper` |
| scope-exit close of a `RES AudioOutput` (op `audio.closeOutput`) | as `audio::close(AudioOutput)` | `codegen/builtins/audio/gen_macos_stream/mod.rs:lower_close_output`; `codegen/builtins/audio/gen_alsa_stream.rs:lower_close` |
| `canvas::awaitPickup(intervalNanos)` (via `canvas::waitFrame`) | as `canvas::waitFrame` | `codegen/runtime/canvas/frame_sync.rs:emit_await_pickup` |
| `canvas::syncFrame()` (via present/presentLayers/setBytes under `MFB_CANVAS_SYNC`) | as `canvas::present` | `codegen/runtime/canvas/frame_sync.rs:emit_sync_frame` |
| `canvas::waitForRedraw(timeoutNanos)` (graphics thread; `0` = untimed) | `PENDING`, `AUTO_WAKE` or `STOPPING`: the idle wait by design | `codegen/runtime/canvas/thread_lifecycle.rs:emit_wait_for_redraw` |
| the macOS canvas blit (graphics thread → main thread) | main thread servicing `waitUntilDone:YES`; stalls `waitFrame` and SYNC presents | `target/macos_aarch64/app/mod.rs` (`CANVAS_BLIT_SYMBOL`) |
| GPU waits on the graphics thread | Metal `waitUntilCompleted`, Vulkan `vkQueueWaitIdle` (untimed; `vkAcquireNextImageKHR` is bounded) | `target/macos_aarch64/app/metal.rs` (`SEL_WAIT_UNTIL_COMPLETED`); `codegen/runtime/canvas/vulkan/present/submit.rs`, `codegen/runtime/canvas/vulkan/draw_scene/finish.rs` |
| program end of a `Mode.Canvas` app (not a built-in) | joining the graphics thread after its current frame | `codegen/runtime/canvas/thread_lifecycle.rs:emit_stop_graphics` → `pthread_join` / `WaitForSingleObject(INFINITE)` |
| http's internal helpers (`__http_waitReadable`, `__http_readRequestNet`/`Tls`, `__http_lingerNet`/`Tls`) | bounded by the constants above, per wait rather than in total | `codegen/builtins/http/helper_wait_readable.rs`, `helper_read_request_net.rs`, `helper_read_request_tls.rs`, `helper_linger_net.rs`, `helper_linger_tls.rs` |

## Checked and excluded

- **`os::sleep(ms)`:** a duration, not a wait bound (owner, bug-1127).
- **Take `timeoutMs`; the omitted form waits unbounded, which is the convention:**
  - io readers: `input`, `readLine`, `readRaw`, `readScalar`, `readGrapheme`, `readKey`.
  - `thread::send`, `receive`, `transfer`, `accept`, `poll`.
  - `process::poll`, `send`, `sendBytes`.
  - `tcp::connect`, `accept`, `poll`; `udp::poll`; `tls::connect`, `accept`, `poll`.
  - `net::ping`, `audio::read`, `audio::poll`.

  The DNS step inside the connects and ping is outside their bound (bug-1472).
- **Process scope-exit drop:** `kill(SIGKILL)` then `waitpid`, which ends at once. Windows: `TerminateProcess`, no wait.
- **Thread scope-exit drop, `thread::cancel`, `thread::start`, `thread::isRunning`, `openStdIn`, `closeStdIn`:** lock-only, or no wait.
- **`process::isRunning`, `signal`, `didSignal`, `closeInput`, `spawn`, `shell`:** non-blocking.
- **`process::detach`:** its blocking `waitpid` runs on a background reaper thread, not on the caller.
- **`fs::readAll`, `readAllBytes`, `readBytesAt`, `eof`, `size`, `seek`, and so `json::parse(File)`:** on a FIFO they fail on `lseek` (ESPIPE) instead of blocking.
- **`fs::writeTextAtomic`, `writeBytesAtomic`, `openData`, `createTempFile`, and directory/path calls:** regular or temp files, or metadata only.
- **`tcp::close`, `udp::close`:** `SO_LINGER` is never set (`grep -rn 'SO_LINGER' src/codegen` is empty).
- **`net::toUrl`, `percentDecode`, `parseQuery`, `http::ready`, `done`, `finish`, `route`, `ok`, `status`, `json`, `withHeader`, `bytes`, `responseDefault`, `respondFile`, `respondPath`:** pure, a `poll(…, 0)`, or local files only.
- **`audio::write`, `audio::close` on Windows:** each event wait is bounded and raises `ErrAudioDevice`.
- **`audio::close(AudioInput)`, `devices`, `available`, `xruns`, `render`, and the opens on macOS/Windows:** no wait loop.
- **`canvas::present`/`presentLayers`/`setBytes` without `MFB_CANVAS_SYNC`, `getFrameStats`, image/font create and destroy, `pollMouse`, and the other getters:** at most a short critical section.
- **`app` getters and `shouldClose`:** slot reads.
- **`math::rand`/`seed`:** entropy only at startup.
- **`datetime` and `perf`:** clock reads.
- **The remaining packages** (astrings, big, bits, collections, color, compress, encoding, errorcode, general, money, regex, strings, testing, vector): no blocking host calls.
