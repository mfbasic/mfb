# bug-1470: built-ins that wait with no `timeoutMs` at all (spec §18.4 says every waiting built-in takes one)

Last updated: 2026-11-09
Effort: medium (needs an owner ruling first; then one family at a time)
Severity: LOW
Class: API consistency (owner ruling needed)

Status: Open — needs an owner ruling (adding a parameter is new API surface, so the bug-1306 sweep did not add any). The full list (57 members, with evidence) is `planning/timeout.md` (owner request 2026-11-09).
Regression Test: — (the registry census `every_waiting_member_takes_the_conventional_timeout_ms` checks members that HAVE a wait bound; it cannot see a member that waits with none)

Found by the bug-1306 sweep (bug-staging-41, agent b).

Spec `language builtin-functions` §18.4 opens "Every built-in that can **wait** takes an optional trailing
`timeoutMs AS Integer`", and the owner ruling of 2026-11-09 is "follow the standard timeout rules and names for all
timeouts everywhere and always". The sweep found these public members that block with no bound parameter at all
(registry dump of every implementation's parameters, `/tmp/bs41b-registry-dump.txt`, built by a throwaway registry
test; read of each lowering):

- `process::waitFor(p)` — waits for the child to exit (`waitpid` / `WaitForSingleObject(INFINITE)`).
- `process::receive(p[, from])`, `process::receiveBytes(p[, from])` — block until a line / bytes or EOF.
- `thread::waitFor(t)` — waits for the worker to finish.
- `canvas::waitFrame()` — waits for the next frame.
- `http::read`, `http::write`, `http::finish`, `http::pump`, `http::handleRequest` — network waits whose bounds are
  internal constants (`__HTTP_CONNECT_TIMEOUT_MS` and friends), not a parameter.
- `fs::readLine`/`readAll`/`readBytes`/... on a FIFO or other slow file block without bound.

Out of scope by ruling: `os::sleep(ms)` (a duration, owner bug-1127), and the `internal_only` canvas waits
(`canvas::waitForRedraw(timeoutNanos)`, `canvas::awaitPickup(intervalNanos)`), which user code cannot name.
Socket reads/writes (`tcp::read`, `udp::receive`, ...) are bounded by the socket-option setters, as §18.4 says.

## Open decision (owner)

Either each member above gains an optional trailing `timeoutMs` with the §18.4 table (and joins the Conforming
list), or §18.4's first sentence is narrowed to "every built-in that takes a wait bound". Which members, if any,
get a parameter is not settled by any doc.

## The list (owner request, 2026-11-09)

"make a list of all the functions that wait and dont have a timeout in a planning/timeout.md file". Done:
`planning/timeout.md` lists 57 public members found from the lowerings, each with what it waits on, how it ends
today, and the blocking host call. Separate sections cover the 6 members bounded only by a socket-option setter and
the internal or indirect waits. The list above is superseded by it. Found while building it: bug-1472 (the connect
and ping `timeoutMs` does not bound their DNS lookup).
