# variable

What a variable holds, when it can change, and the one kind of value two names can share

## Synopsis

```
mfb man variable
```

## Imports

`variable` is a documentation topic, not an importable package. Everything on
this page is part of the core language and needs no `IMPORT`.

## Description

MFBASIC is built so that you do not have to think about memory. There is
nothing to reserve, nothing to release, and no way to leak by forgetting. This
page is the one place the whole model is written down, so that no other page
has to explain it.

There are only two ideas, and the second one has exactly one exception:

1. **A variable holds a value, and every value is independent.** Assigning or
   passing gives a copy. Changing one name can never change another.
2. **A RES handle is the exception.** A handle is not copied — a second name is
   an *alias* for the same open thing. A `Thread` is a RES handle too: two
   names for one thread are two names for the same running thread (see
   `mfb man thread`).

Everything else follows from those two.

## LET and MUT

`LET` binds a value that never changes. `MUT` binds one that can.

```basic
IMPORT io

FUNC main() AS Nothing
  LET greeting AS String = "hello"
  MUT count AS Integer = 0

  count = count + 1
  count = count + 1

  io::print(greeting & " " & toString(count))
END FUNC
```

```
hello 2
```

`LET` is the default and the one to reach for. Use `MUT` when a name genuinely
has to take a new value over time. Assigning to a `LET` is refused
(`TYPE_ASSIGN_REQUIRES_MUT`).

The `AS Type` is optional when the value makes the type obvious: `LET x = 5`. A
`LET` must be given its value on the line that declares it; a `MUT` may be
declared bare (`MUT total AS Integer`) and starts at the type's default — `0`,
the empty `String`, and so on. An empty list or map still needs its type
spelled.

A name declared inside a function cannot reuse the name of a top-level `LET` or
`MUT` that its file can see: one in the same file, or a `PUBLIC` one from another
file. This first program does not build; the compiler points at the inner `LET`
and says `limit` is already a top-level binding:

```basic
IMPORT io

LET limit AS Integer = 5

FUNC main() AS Nothing
  LET limit AS Integer = 10
  io::print(toString(limit))
END FUNC
```

Within one function a name is declared once, whatever block it sits in: a second
`LET` or `MUT` of the same name inside an `IF`, `FOR` or `WHILE` body is rejected
(`SYMBOL_DUPLICATE_LOCAL`), not a new inner variable. A `MUT` declared outside a
block may be assigned from inside it.

Give the inner name its own spelling instead:

```basic
IMPORT io

LET limit AS Integer = 5

FUNC main() AS Nothing
  LET localLimit AS Integer = limit * 2
  io::print(toString(localLimit))
END FUNC
```

```
10
```

## Top-level bindings

A `LET` or `MUT` outside any `FUNC` is visible to every function in its file, and
a `PUBLIC` one to other files too. A top-level `MUT` is one variable that every
function in the program reads and assigns: two functions that each add one to it
leave it two higher. A thread started with `thread::start` gets its own copy of
the top-level state instead (see `mfb man thread`).

Top-level bindings get their values before `main` runs, one file at a time in
file-name order and top to bottom within each file. An initializer may use only
the bindings that already have theirs: `LET a = b + 1` written above `LET b = 5`
does not build, and neither does an initializer that calls a function which reads
a binding declared later. Move the later binding up. A function body may read any
top-level binding, because it runs after all of them are set.

## Every value is independent

Assigning copies. The two names go their separate ways:

```basic
IMPORT io

FUNC main() AS Nothing
  MUT a AS Integer = 1
  MUT b AS Integer = a
  b = 42
  io::print("a = " & toString(a) & ", b = " & toString(b))
END FUNC
```

```
a = 1, b = 42
```

Passing to a call copies too, so a call cannot reach back and change your
variable. A parameter is a `LET`: it cannot be assigned inside the function
(`TYPE_ASSIGN_REQUIRES_MUT`), so copy it into a `MUT` when you need to change it,
as `bump` does:

```basic
IMPORT io

FUNC bump(n AS Integer) AS Nothing
  MUT local AS Integer = n
  local = local + 100
  io::print("  inside bump, local = " & toString(local))
END FUNC

FUNC main() AS Nothing
  MUT n AS Integer = 7
  bump(n)
  io::print("after bump, n = " & toString(n))
END FUNC
```

```
  inside bump, local = 107
after bump, n = 7
```

This is not special treatment for numbers. It is true of records and of
collections as well — a `List` you hand to a call is the callee's own copy:

```basic
IMPORT io
IMPORT collections

FUNC growList(items AS List OF Integer) AS Nothing
  MUT local AS List OF Integer = items
  local = collections::append(local, 999)
  io::print("  inside growList, local len = " & toString(len(local)))
END FUNC

FUNC main() AS Nothing
  MUT xs AS List OF Integer = [1, 2, 3]
  MUT ys AS List OF Integer = xs
  ys = collections::append(ys, 4)
  io::print("xs len = " & toString(len(xs)) & ", ys len = " & toString(len(ys)))

  growList(xs)
  io::print("after growList, xs len = " & toString(len(xs)))
END FUNC
```

```
xs len = 3, ys len = 4
  inside growList, local len = 4
after growList, xs len = 3
```

`xs` is untouched by both. No function can change a `List` through its
parameters: what it receives is its own copy. The one route to an outer `MUT`
list is a lambda handed straight to `collections::forEach`, which
`mfb man lambda` describes.

## Changing a record: WITH

A record is a value like any other, so it is copied on assignment — with one
exception: a `RES` field is still an alias after the copy, so both records name
the same open handle, and closing it through either closes it for both. To change
a record, build a new one from the old with `WITH`, naming only the fields that
differ:

```basic
IMPORT io

TYPE Point
  x AS Integer
  y AS Integer
END TYPE

FUNC main() AS Nothing
  MUT p AS Point = Point[x := 1, y := 2]
  MUT q AS Point = p
  q = WITH q { x := 50 }
  io::print("p.x = " & toString(p.x) & ", q.x = " & toString(q.x))
END FUNC
```

```
p.x = 1, q.x = 50
```

`q` started as a copy of `p`, so updating `q` left `p` alone. Every name in the
braces must be a field of the record: `WITH q { z := 3 }` is a compile error
(`TYPE_UNKNOWN_FIELD`), as reading `q.z` is. For an ordinary
record value, `WITH` is the only way to update its fields — `q.x = 50` as a
statement is rejected, because `=` also spells equality and such a line would
otherwise compare and silently throw the result away. A `RES` handle's `STATE`
payload is the one exception, and it has its own form; see below.

## The exception: RES handles

An open file, socket, or audio stream is not a value you can copy — there is
one real open thing behind it. Those are bound with `RES` instead of `LET` or
`MUT`, and a second name for one is an **alias**: two names, one open thing.
`RES` marks only such a handle: writing it on a plain value — `RES n AS
Integer`, a function `AS RES Integer`, a field or a list element `RES String` —
is refused (`TYPE_RES_REQUIRES_RESOURCE`) wherever it is written. The other
way round, a handle always carries it: `LET f AS fs::File`, at the top of a file
or inside a function, and a function declared `AS fs::File` rather than
`AS RES fs::File`, are refused (`TYPE_RESOURCE_REQUIRES_RES`).

Because it is an alias and not a copy, handing a handle to a call and using it
afterwards works exactly as you would hope:

```basic
IMPORT io
IMPORT fs

FUNC writeLine(f AS fs::File, text AS String) AS Nothing
  fs::writeAll(f, text)
  io::print("  wrote through the handle inside writeLine")
END FUNC

FUNC main() AS Nothing
  RES a AS fs::File = fs::open("/tmp/variable-demo.txt", "write")
  writeLine(a, "first\n")
  fs::writeAll(a, "second\n")
  io::print("still wrote through it after the call returned")
  fs::close(a)

  io::print("contents: " & fs::readText("/tmp/variable-demo.txt"))
END FUNC
```

```
  wrote through the handle inside writeLine
still wrote through it after the call returned
contents: first
second
```

Both writes went to the same file, and `a` was still usable after `writeLine`
returned. The call was given an alias, not a copy, and it did not take the
handle away.

Binding a handle to a new `RES` name is different: `RES g = f` hands the handle
to `g`, and `f` cannot be used again — the compiler rejects any later use of `f`
(`TYPE_USE_AFTER_MOVE`). There is still one open thing; it now has one name.
`RETURN f` does the same hand-over: the function's name ends, the caller's `RES`
binding takes the one open thing, and it closes when that binding's scope ends.

The flip side of one open thing is that closing through **either** name closes
it. After `fs::close(a)`, `a` cannot be used again — and neither can any other
name for the same file. Using a closed handle is refused at compile time where
the compiler can see it, and reported as `ErrResourceClosed` where it cannot.

## Handles close themselves

You usually do not call `close` at all. A handle closes when its binding's
scope ends — on every way out that does not `RETURN` the handle itself: a normal
end of scope, `RETURN`, `FAIL`, a failure that propagates, `EXIT` or `CONTINUE`
out of a loop body, and `os::exit`:

```basic
IMPORT io
IMPORT fs

FUNC useThenReturn() AS Nothing
  RES f AS fs::File = fs::open("/tmp/variable-scope.txt", "write")
  fs::writeAll(f, "scope test\n")
  io::print("  handle open here; the scope is about to end")
END FUNC

FUNC main() AS Nothing
  useThenReturn()
  io::print("after the scope ended: " & fs::readText("/tmp/variable-scope.txt"))
END FUNC
```

```
  handle open here; the scope is about to end
after the scope ended: scope test
```

Nothing closed the file explicitly. Call `close` only when you want the handle
released *earlier* than the end of its scope.

## Where a handle can live

A handle is not only a local binding. It can be a **field of a record** and an
**element of a collection** — and in both of those the rules above hold: the
handle is still an alias, and it is still closed once, when the scope that holds
it ends.

Handing a handle to **another thread** is the one place they do not.
`thread::transfer` takes the name: on success the sending name cannot be used
again, even though its scope has not ended. `thread::accept` produces the same
open thing at the other end, and it is closed there — explicitly, or when the
receiving scope ends. There is still exactly one open thing and exactly one
close; it just happens on the other side. See `mfb man thread transfer`.

A record with a `RES` field is built the same way as any other record, with the
positional `Type[...]` form:

```basic
IMPORT io
IMPORT fs

TYPE LogFile
  name AS String
  handle AS RES fs::File
END TYPE

FUNC main() AS Nothing
  RES f AS fs::File = fs::open("/tmp/variable-holder.txt", "write")
  LET log AS LogFile = LogFile["app", f]

  fs::writeAll(log.handle, "written through a record field\n")
  io::print("wrote through " & log.name)
END FUNC
```

```
wrote through app
```

`log.handle` and `f` are two names for one open file, exactly as a parameter and
its argument are.

A collection of handles is written `List OF RES fs::File` — the `RES` marker
on the element is required, and a bare `List OF fs::File` is refused:

```basic
IMPORT io
IMPORT fs
IMPORT collections

FUNC main() AS Nothing
  RES a AS fs::File = fs::open("/tmp/variable-a.txt", "write")
  RES b AS fs::File = fs::open("/tmp/variable-b.txt", "write")

  MUT files AS List OF RES fs::File = []
  files = collections::append(files, a)
  files = collections::append(files, b)

  io::print("holding " & toString(len(files)) & " handles")
END FUNC
```

```
holding 2 handles
```

The list closes each of them once, at the end of the scope that holds the list.

Crossing a thread is the one shape that is not available to every handle. Each
resource type page says which it is — `mfb man fs types`, `mfb man tcp types`
and so on — and `mfb man thread` describes the resource channel that carries it.

## A handle can carry its own data: STATE

A `RES` binding may carry a data value alongside the open thing, written with
`STATE`. That value is always a record: one you declare with `TYPE`, that can be
copied and has a default for every field — so no handle fields. A number,
a `String`, a list or an enum on its own is not accepted as the `STATE`; put it in
a record with one field. Only a handle carries a `STATE`: writing one on a `LET`
or `MUT` binding, or on a template's `T`, is an error that says so. It is the one
place a field is updated by assignment rather than with `WITH`:

```basic
IMPORT io
IMPORT fs

TYPE Cursor
  pos AS Integer
END TYPE

FUNC main() AS Nothing
  fs::writeText("/tmp/variable-state.txt", "notes")
  RES f AS fs::File STATE Cursor = fs::open("/tmp/variable-state.txt", "read")
  f.state.pos = 7
  io::print("at " & toString(f.state.pos))
END FUNC
```

```
at 7
```

`f.state = value` replaces the whole payload; `f.state.field = value` updates
one field of it. The payload starts at its default value, travels with the
handle, and goes away when the handle does. Updating a field writes it where it
lies, without rebuilding the payload, when the field is a scalar, a collection
changed by a builtin such as `collections::append`, or a fixed-size record such as
`vector::Float3`; a field whose size depends on its value, such as a `String`, is
rebuilt.

## What goes away, and when

A value lasts as long as the name that holds it. When the scope ends, it is
gone, and you do not do anything to make that happen — there is nothing to
release and no way to leak by forgetting. The one thing worth being deliberate
about is a `RES` handle you want closed early, which is what `close` is for.

## Where to look next

- `mfb man types` — the types a variable can hold.
- `mfb man flow` — the block forms a `LET` or `MUT` can be declared inside.
- `mfb man lambda` — what a lambda copies, what it aliases, and the
  `collections::forEach` exception.
- `mfb man thread` — each thread's own copy of top-level state, and handing a
  handle across.
- `mfb spec memory` — the internal memory model, for anyone working on the
  compiler itself. Nothing on this page depends on it.
