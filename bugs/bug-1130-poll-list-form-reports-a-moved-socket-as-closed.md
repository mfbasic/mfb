# bug-1130: list-form `poll` reports a socket handed to another thread as `ErrResourceClosed`, not `ErrResourceMoved`

Last updated: 2026-10-26
Effort: small (≤1h)
Severity: LOW
Class: Runtime (error reporting)

Status: Open
Regression Test: —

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
