# bug-1107: a program that calls `crypto::seal` and `crypto::open` ends with 4,592 bytes live

Last updated: 2026-10-18
Effort: small (<1h)
Severity: MEDIUM
Class: Correctness (memory leak)

Status: Fixed
Regression Test: none yet (a `--debug` run whose report shows `arena.0.live_bytes 0`)

Found by bs24-agent-f while fixing bug-863, reproduced by the bug-staging-24 coordinator,
and placed in a later phase.

**The single correct behavior a fix produces:** the program below reports
`arena.0.live_bytes 0` at exit, as a program without the two calls does.


## Cause (coordinator, bug-staging-26)

- SAME CAUSE AS bug-1068 (one fix, phase 7). Measured (main 51325db61, `--debug`): ANY crypto use leaks the same 13 blocks / 4,592 bytes, `crypto::randomInt(1, 6)` alone included (134 allocs, 121 frees), and `seal`/`open` add nothing; a plain user global `LET table AS List OF Integer = [1, 2, 3, 4]` leaks 80 bytes the same way. The blocks are the crypto package's module-level bindings.
- Rule: bug-1068's owner rulings (2026-10-11): a module-level binding holds its value until exit, and the instance teardown then frees what the MODULE scope owns (the module-level bindings' values and records owned by `MODULE_OWNER_TOKEN`), never everything still live.
- Where: the instance teardown that closes module-owned resources (`src/codegen/resource/module_owner.rs`, the `MODULE_RESOURCES_GLOBAL` list) closes resources but frees no global's heap value; builtin package globals and user globals alike.
- Fix: at instance teardown, free each module-level binding's value (user and builtin package globals, by the same drop the type's scope exit uses) after its resources are closed; the regression is 1068's six programs plus this crypto program, all `live_bytes 0`.

## Reproduction (main `c60f81037`)

```
IMPORT crypto
IMPORT io

FUNC main() AS Nothing
  LET key AS List OF Byte = crypto::randomBytes(32)
  LET nonce AS List OF Byte = crypto::randomBytes(12)
  LET box AS crypto::Sealed = crypto::seal(crypto::SymmetricCipher.AES256GCM, key, nonce, "hello")
  LET back AS List OF Byte = crypto::open(crypto::SymmetricCipher.AES256GCM, key, nonce, box.ciphertext, box.tag)
  io::print(toString(len(back)))
END FUNC
```

`mfb build -q --debug . && ./build/<name>.out`: prints `5`, then the report:
`arena.0.alloc_calls 434`, `arena.0.free_calls 421`, `arena.0.live_bytes 4592`,
`arena.0.peak_live_bytes 6400`. A program that only prints: 0 / 0 / `live_bytes 0`.
Which of the 13 unfreed blocks belong to `seal`, `open` or `randomBytes` is not yet traced.

## Fix (bs26 fix agent G, with bug-1068)

Status: Fixed by bug-1068's teardown (see `bugs/completed/bug-1068-*.md`): the 13 blocks are
`crypto`'s module-level tables (`#CRYPTO_K256` … `#CRYPTO_ED448_B`, read from `mfb build --nir`),
now freed at instance teardown. The reproduction program now ends `alloc_calls 378`,
`free_calls 378`, `live_bytes 0`; `crypto::randomInt(1, 6)` alone 134 / 134 / 0
(`/tmp/g1068/probe.sh`). Regression Test: `tests/runtime/rt_module_teardown_frees.rs:the_crypto_packages_tables_are_freed_at_exit`.
