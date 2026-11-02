# bug-1220: Two directory symlinks to the same directory outside the source root pick their walked name by `read_dir` order

Last updated: 2026-11-01
Effort: small (<1h) once the owner picks a rule
Severity: LOW
Class: Correctness

Status: Fixed (bug-staging-31, agent A2, owner option C)
Regression Test: tests/cli/cli_source_selection_symlink_alias.rs (`two_outside_root_links_walk_the_lexicographically_first_name`)

Found while fixing bug-920. The bug-920 ruling (option A) only covers directory
symlinks that resolve INSIDE the walked source root; links resolving outside the root
(but inside the project) "keep today's behavior". Today's behavior for two such links
to the same directory is the bug-920 race: `collect_mfb_files` records the canonical
directory as visited, so whichever link name `read_dir` lists first is walked and the
other is skipped. That name is the file's root-relative path (what patterns match) and
its display path, so it contradicts `mfb spec tooling source-selection`: "the same
manifest over the same tree must select the same files in the same order".

## Failing Reproduction

```
W=<worktree>/target/release/mfb
for P in b:f x:m; do A=${P%%:*}; B=${P##*:}
  rm -rf /tmp/s1220 && mkdir -p /tmp/s1220/src /tmp/s1220/lib && cd /tmp/s1220
  printf '{"name":"s","version":"0.1.0","mfb":"1.0","kind":"executable","sources":[{"root":"src"}]}' > project.json
  printf 'IMPORT io\n\nFUNC main() AS Integer\n  io::print("dot=" & toString(dot()))\n  RETURN 0\nEND FUNC\n' > src/main.mfb
  printf 'FUNC dot() AS Integer\n  RETURN "x"\nEND FUNC\n' > lib/d.mfb
  ln -s ../lib src/$A; ln -s ../lib src/$B
  echo "links=$A,$B readdir: $(ls -f src | tr '\n' ' ')"; $W build 2>&1 | grep '^\./src'
done
```

Observed (macOS APFS, bs29-agent-q build with the bug-920 fix):

```
links=b,f readdir: . .. f main.mfb b
./src/f/d.mfb:2 error[2-203-0041 TYPE_RETURN_MISMATCH]: ...
links=x,m readdir: . .. main.mfb m x
./src/m/d.mfb:2 error[2-203-0041 TYPE_RETURN_MISMATCH]: ...
```

The walked name is the one `read_dir` lists first (`f` over `b`, `m` over `x`), not a
fixed rule. With `include: ["main.mfb", "b/*.mfb"]` the first tree drops the file.

## Open Decision (owner)

- Walk every outside-root link under its own name and let the canonical-file
  `MFB_SOURCE_OVERLAP` check reject the double selection; or
- sort the directory entries so the lexicographically first link always wins; or
- reject two in-project links to the same outside-root directory with a diagnostic.

## Owner ruling (2026-11-01) - follow the bug-920 rule

A directory's identity is its REAL path, never a link name. One directory reached through several directory symlinks
is walked exactly once, under its real path, independent of `read_dir` order. Open sub-point for the implementer: source
patterns are relative to the source root and cannot name a path outside it; if the ruling cannot be expressed for
include/exclude matching of an outside-root real path, STOP and report (the coordinator asks the owner) rather than
choose.

## Owner ruling (2026-11-01, replaces the earlier "follow 920" reading) - option C

Outside-root directory links keep the project's existing link handling: files under a link that resolves outside the
source root are matched and displayed under the LINK name (as `src/ext -> ../lib` gives `src/ext/d.mfb` today). When
several links reach the same directory, the choice is deterministic and never depends on `read_dir` order: the
lexicographically first link name wins (sort the directory entries before recursing, or pick the smallest name among
aliases of one canonical directory). The spec's *Recursive Walk* states it; the in-root alias rule (bug-920) is unchanged.

## Fix (bug-staging-31, agent A2)

`src/ast/manifest.rs:collect_mfb_files` sorts each directory's entries by file name
before visiting them, so the depth-first walk reaches several outside-root links to one
directory in name order and the visited-set keeps the lexicographically first link name.
The in-root alias rule (bug-920) is untouched. Spec: `mfb spec tooling source-selection`
*Recursive Walk* (the "known gap" sentence is replaced by the rule).

RED -> GREEN: `cargo test --release --test cli_source_selection_symlink_alias --
two_outside_root_links` failed before the fix (`./src/f/d.mfb:2` displayed for links
`b,f`) and passes after it. The test builds `b,f` and `x,m` in both creation orders and
checks the display path and an include pattern through the winning name.

Expected golden moves: none. Only the order the walker visits entries changes; the
selected file list was already sorted by display path
(`collect_selected_source_files`), and `find tests examples packages repository -type l`
lists no directory link inside a source root.
