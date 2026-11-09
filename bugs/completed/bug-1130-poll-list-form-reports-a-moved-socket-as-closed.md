# bug-1130: list-form `poll` reports a socket handed to another thread as `ErrResourceClosed`, not `ErrResourceMoved`

Last updated: 2026-11-09
Effort: small (≤1h)
Severity: LOW
Class: Runtime (error reporting)

Status: Fixed (bs40-agent-a)
Regression Test: `tests/runtime/rt_moved_handle_guards.rs::list_form_poll_reports_a_moved_socket` (udp and tcp: a list holding a socket that `thread::transfer` moved raises `ErrResourceMoved`)

## Cause (coordinator, bug-staging-40)

The rule (bug-702): every operation on a built-in resource handle opens with `closed_or_moved_guard`, so a moved
handle raises `ErrResourceMoved` and a closed one `ErrResourceClosed`. The scalar `lower_net_poll_helper`
(`src/codegen/os/socket/poll.rs`) applies it. `lower_net_poll_list_helper` never reads the elements' flag words.
It fills the pollfd array straight from the fds, and its only resource error is the after-the-fact `poll_fail`
mapping to `ErrResourceClosed`. The fix: guard each element as the fill loop reads it, freeing the pollfd array
before raising, and declare `ErrResourceMoved` on the list overloads of `udp::poll`, `tcp::poll` and (check)
`tls::poll` (`func_poll.rs` errors). Check whether `tls::poll`'s list form shares this helper. If it has its own
loop, the same rule applies there, so fix it in the same commit.

`mfb man udp` and `mfb man udp close` say any use of a socket after
`thread::transfer` handed it away raises `ErrResourceMoved`. The list form of
`poll` does not: `src/codegen/os/socket/poll.rs:lower_net_poll_list_helper` never
calls `closed_or_moved_guard` (its only resource error is "a stale/closed fd →
`ErrResourceClosed`"), and `src/codegen/builtins/udp/func_poll.rs` overload 2
declares no `ErrResourceMoved`. The same helper backs `tcp::poll`'s list form.

**The correct behavior a fix produces:** a moved socket in the list raises
`ErrResourceMoved`, and the list overloads declare it.

References:

- Found by the plan-125 B recheck (`udp` package), finding 3 (source only).

## Fix

The rule (bug-702) restored where it was missing: `lower_net_poll_list_helper`
(`src/codegen/os/socket/poll.rs`), which backs the list form of both `udp::poll` and `tcp::poll`, now loads each
element's flag word as its fill loop reads the element and runs `closed_or_moved_guard` on it, exactly as the
scalar `lower_net_poll_helper` guards its one socket. A closed or moved element frees the `pollfd` array and raises
`ErrResourceClosed`/`ErrResourceMoved`. The list overloads of `udp::poll`, `tcp::poll` and `tls::poll` declare
`ErrResourceMoved`, and each page says what a closed or moved element raises. Spec `stdlib transports` says so too.

`tls::poll`'s list form does not share the helper: `lower_tls_poll_list_helper` calls the scalar
`_mfb_rt_tls_tls_poll` per element, which already guards and propagates. So for `tls` only the declaration was
missing. Measured by a /tmp probe (a local TLS peer, the connected socket appended to a list then transferred):
`tls poll list 77030009`.

RED (poll.rs at HEAD, the test above): `udp poll list 77050008`, `tcp poll list 77050008` (the moved socket's
fd went to `poll(2)`; nothing was readable, so it timed out). GREEN: `77030009` for both, 3/3 in the binary.

### Goldens expected to move (not regenerated here)

`byte-identity/udp` and `byte-identity/tcp` `.ncode` (all targets) where they emit `udp.pollList`/`tcp.pollList`:
the new per-element flag load and guard and the two free-and-raise tails. Any other fixture whose program calls a
list-form `udp::poll`/`tcp::poll` moves its `.ncode` the same way.

### Two pin tests corrected (one row each per list overload)

`codegen::builtins::udp::tests::members_declare_the_errors_they_raise` and
`codegen::builtins::tcp_tls_error_declaration_tests::every_{tcp,tls}_member_declares_the_errors_its_lowering_raises`
(bug-608/bug-553) pin "declared errors = what the lowering raises". Only the three list-form `poll` rows gain
`ErrResourceMoved`: for `udp`/`tcp` because the lowering now raises it (this fix); for `tls` because it already
did — the row's own comment says the list form's set is "the scalar's plus the two it raises itself", and the
scalar's set has `ErrResourceMoved` (the /tmp probe above measured `77030009`). No other row changed.
