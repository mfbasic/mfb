# bug-1153: `examples/browser/app` does not build: `astrings.AttrSpan` constructor "not visible from this file"

Last updated: 2026-11-01
Effort: small–medium (localize first)
Severity: MED
Class: Compiler (front end: visibility)

Status: Open
Regression Test: — (a build of `examples/browser/app`; the fix adds a fixture)

Found by plan-171-J's census (`tools/ncode-census/ncode-census.sh`), which builds every corpus
project: `examples/browser/app` fails on every target with the start compiler `c2c2cea1f`, so
the failure is not plan-171-J's. Repro (the census script's package order, by hand):

```
cp -r examples/browser/{dom,fetch,display,app} /tmp/br/   # then drop each build/
mfb build -q /tmp/br/dom
# copy dom.mfp into fetch/, display/, app/ packages/; build fetch and display;
# copy fetch.mfp and display.mfp into app/packages/
mfb build -q /tmp/br/app
error: TYPE_MEMBER_NOT_VISIBLE: Constructor `astrings.AttrSpan` is not visible from this file.
```

The host target fails the same way, so it is a front-end check, not codegen. No source file of
the browser example names `AttrSpan` (`grep -rn AttrSpan examples/browser` → nothing): the
constructor reaches the app through a package (`display` uses `astrings`), and the visibility
check (`src/ir/verify/values.rs`) treats it as the app's own reference.

**The correct behavior a fix produces:** `examples/browser/app` builds on every target, and a
program that names `astrings.AttrSpan` itself still gets the diagnostic.

References: `README.md` of `tools/ncode-census` ("All 57 projects build for the first three"
targets at `f5eb4b557`), `src/ir/verify/values.rs`, `src/codegen/builtins/astrings/`.
