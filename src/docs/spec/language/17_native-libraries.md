# 17. Native Libraries

Native libraries are host dynamic libraries loaded through reusable `.mfp` binding packages. MFBASIC code cannot call arbitrary C symbols directly. A binding package introduces its **native resource types at package scope** (`RESOURCE … CLOSE BY …`) and declares a `LINK` block holding the library name, its package-like namespace, and the typed native wrapper functions visible to MFBASIC code. Compiling that package emits a normal `.mfp` (structured Binary Representation) plus native binding metadata.

Application packages do not repeat a dependency's `LINK` block. They import the binding package normally with `IMPORT`, call its exported wrapper functions, and use its resource types through ordinary ownership and lexical-drop behavior. Final executable builds collect native dependencies from all imported `.mfp` packages, resolve them once for the target platform, validate their manifests, and link or load the declared native libraries before `main`. Each library is opened and every declared symbol resolved by a generated load-time initializer that runs before `main`; if a library or symbol cannot be loaded the program aborts at startup with `ErrNativeBindingUnavailable` (`77030007`) rather than continuing with an unbound symbol.

* Native ABI details do not leak across package boundaries unless explicitly part of the binding package's public API.
* Application code importing a binding package sees ordinary MFBASIC types, functions, resources, failure/auto-propagation behavior, and lexical-drop cleanup behavior.
* A source package that declares `LINK` is a binding package. It may also include ordinary MFBASIC wrapper code, validation, and higher-level helpers around the native symbols.

```basic
' The native resource type is declared at PUBLIC scope. `EXPORT` makes it
' nameable by importers as `sqlite::Db`; `CLOSE BY` names its registered close
' op — a native LINK function declared below.
EXPORT RESOURCE Db CLOSE BY sqlite::close

LINK "sqlite3" AS sqlite
  FUNC open(path AS String) AS RES Db
    SYMBOL "sqlite3_open"
    ABI (path CString, db OUT CPtr) AS status CInt32
    SUCCESS_ON status = 0
    RETURN db
  END FUNC

  FUNC close(db AS Db) AS Nothing
    SYMBOL "sqlite3_close"
    ABI (db CPtr) AS status CInt32
    SUCCESS_ON status = 0
  END FUNC
END LINK

' Re-export the registered close op under the package name (see below).
EXPORT FUNC close AS sqlite::close
```

`LINK "sqlite3" AS sqlite` creates the namespace `sqlite`, so native wrapper functions are called like package functions. A producer wrapper returns `AS RES Db`, so its result is bound with `RES`:

```basic
RES db AS Db = sqlite::open("app.db")
' pass db to wrapper calls — each receives a pointer to the one handle...
' db is closed by lexical drop when its scope ends, or by an explicit sqlite::close(db)
```

**Declaring the native resource (`[visibility] RESOURCE Name CLOSE BY closeFn`).** A native resource is declared at **package scope, not inside the `LINK` block** — it is named and exported exactly like any other type, so package wrapper code resolves the bare name `Db` and `EXPORT` lets importers write `sqlite::Db`. Omitting `EXPORT` keeps it package-private. The declaration may forward-reference a `LINK` function defined later in the file. `Db` is an opaque unique native handle whose hidden representation is a `CPtr`; source code cannot inspect, cast, compare, serialize, print, duplicate the native handle, capture it in a lambda, do arithmetic on it, or name its `CPtr`. Its pointer may be stored in a `RES` collection slot or record field under §15.6. A resource may be passed only to functions whose signatures explicitly accept that resource type in a `RES` position. Resources are not thread-sendable unless the declaration opts in with a trailing `THREAD_SENDABLE`.

The declared name may coincide with a **built-in resource type**'s bare name — `File`, `Socket`, `Listener`, `AudioInput`, `AudioOutput` — without shadowing it: built-in resources are package-qualified (`fs::File`, `tcp::Socket`, `udp::Socket`, `tls::Socket`, …), and several packages share a bare name without colliding, so a user `RESOURCE File` names a distinct, package-scoped type with its own registered close op, and the two never collide in resolution or in close-op dispatch.

`CLOSE BY <closeFn>` names the resource's **registered close op** — a native `LINK` function whose single parameter is this resource type (resource invalidation event #1, §15). It runs automatically when the resource binding is dropped at scope exit, including on error exits, and may also be called explicitly to release early or to observe a close failure. `closeFn` must be a native `LINK` function; naming an ordinary MFBASIC function is rejected (`RESOURCE_CLOSE_NOT_NATIVE`), and a close op that does not consume exactly one parameter of its resource is rejected (`RESOURCE_CLOSE_SIGNATURE`). Calling a native wrapper with a closed resource fails with `ErrResourceClosed`.

**Re-exporting the close op (`[visibility] FUNC alias AS qualified::func`).** A binding publishes its close op under the package name with a transparent **function alias**, so importers can close explicitly through `sqlite::close(db)`. The alias is the *same* registered close op: calling it consumes its resource argument exactly as the native close op does. A hand-written MFBASIC wrapper may also close through its resource parameter (§15). The alias additionally preserves registered-close identity at the caller for static move tracking; an ordinary wrapper relies on the shared runtime closed flag. [[src/ir/verify/resources/mod.rs:check_resource_moves]]

**LINK-alias namespace resolution.** `LINK "lib" AS alias` registers `alias` as a **package-local namespace** — distinct from a package import — whose members resolve directly against the block's declared native functions. The resolver collects every `LINK` block in a dedicated first pass (before all other top-level symbols), keying a per-alias table on the block's alias and mapping each `FUNC` name to its captured signature (parameter types, per-parameter `RES` flags, and return). This first pass runs ahead of ordinary symbol collection precisely so that resource `CLOSE BY` targets and `FUNC … AS` re-export aliases, both of which name `alias::func`, can be resolved.[[src/resolver/mod.rs:collect_top_level_symbols]]

A qualified name `alias::func` is resolved by splitting off the leading root: if the root is a known `LINK` alias, the name resolves *there* — the member after the root must be one of the block's declared native functions, otherwise it is rejected with `SYMBOL_UNKNOWN_IDENTIFIER` ("LINK `alias` does not declare a native function `func`"). This LINK-alias branch is checked **before** the import table, so a LINK alias never falls through to package-import or built-in-package resolution; a root that is not a LINK alias and not an imported package is `SYMBOL_UNKNOWN_IMPORT`. (Although source spells these names with `::`, the resolver operates on the dotted internal form `alias.func`.)[[src/resolver/resolution/types.rs:resolve_package_qualified_name]]

The same per-alias table backs the two places that must name a native LINK function:

* A resource's `CLOSE BY <closeFn>`. `closeFn` must be the dotted form `alias.func`; a bare name (no alias) is `RESOURCE_CLOSE_NOT_NATIVE`. An unknown alias is also `RESOURCE_CLOSE_NOT_NATIVE` ("references unknown LINK alias"); a known alias that does not declare the named function is `RESOURCE_CLOSE_MISSING`. The close-op signature rule is enforced here: the target must take **exactly one** parameter, that parameter must be a resource (a parameter is one by its type, §15), and its base resource type must equal the declaring resource's name — otherwise `RESOURCE_CLOSE_SIGNATURE`.[[src/resolver/resolution/mod.rs:resolve_resource_decl]]
* A re-export `FUNC alias AS <target>`. The `target` must resolve through the same `alias.func` lookup; if it does not name a native LINK function the alias is rejected with `SYMBOL_UNKNOWN_IDENTIFIER` ("targets `…`, which is not a native LINK function"). At symbol-collection time the alias is registered as an ordinary callable carrying the LINK target's parameter types, which is why importers call it like any package function.[[src/resolver/resolution/mod.rs:resolve_func_alias]]

**Declaring a C struct (`CSTRUCT <CName> AS <MfbType>`).** A C function that takes a struct by pointer needs that struct's exact byte layout. `CSTRUCT` declares it inside the `LINK` block, together with the ordinary MFBASIC record it presents as:

```basic
TYPE AudioFormat            ' the public face — an ordinary record
  format    AS Integer
  name      AS String
  extension AS String
END TYPE

LINK "libsnd" AS sndLink
  CSTRUCT SfFormatInfo AS AudioFormat     ' 24 bytes, align 8
    format     CInt32                     ' @0, then 4 bytes of padding
    name       CString                    ' @8
    extension  CString                    ' @16
  END CSTRUCT
END LINK
```

Fields are `name ctype`, one per line, in **C declaration order** — the order is load-bearing, since it drives the offsets, unlike a `TYPE`'s field order.

**The layout is computed, never declared.** There is no offset, size, or padding syntax: the compiler derives each field's offset from the field ctypes using standard C natural alignment (align the running offset up to the field's alignment, place it, advance by its size; the struct's alignment is its widest field's, and the total size is padded out to that). This is not merely convenient — it is what makes the package path safe. Offsets and sizes are **never transported in the `.mfp`**; only the field ctypes are, and the layout is recomputed at decode. A crafted package can therefore choose ctypes, each of which has a known size and alignment, but it has no offset to forge. [[src/ir/link.rs:compute_c_layout]]

A `CSTRUCT`'s field ctype sizes and alignments: 1 byte for `CInt8`/`CUInt8`/`CBool`/`CByte`, 2 for `CInt16`/`CUInt16`, 4 for `CInt32`/`CUInt32`/`CFloat`, and 8 for `CInt64`/`CUInt64`/`CDouble`/`CPtr`/`CString`. A `CString` field is a `const char *` — the **pointer**, not its bytes. `CVoid` has no storage and cannot be a field. These explicitly sized ctypes have the same sizes on every supported target; this does not imply that host C `long` has the same width on Windows and Unix. [[src/ir/link.rs:ctype_size_align]]

`AS <MfbType>` is required, and names the record this struct presents as. The correspondence is by field name and must be **total**: every `CSTRUCT` field must appear in the record with a compatible type, and vice versa. A silently-unmapped field would be zeroed going in and dropped coming out — a wrong answer with no diagnostic — so partial coverage is rejected (`NATIVE_STRUCT_FIELD_MISMATCH`).

**A `CSTRUCT` name never leaves its `LINK` block.** It is a native-side layout descriptor, not a type, and is nameable in exactly three places: its own declaration, an `ABI (...)` slot's ctype position, and `SIZEOF`. Naming one in a wrapper's MFBASIC-facing signature is `NATIVE_CSTRUCT_ESCAPE` — the same containment argument that confines `CPtr`, and the reason `AS <MfbType>` exists: with the mapping declared once, no other site needs the C name. Ordinary code only ever sees the record.

Rejected as unlayoutable (`NATIVE_CSTRUCT_INVALID`): a struct with no fields, a duplicate field name, a duplicate `CSTRUCT` name within one alias, a `CVoid` field, or a field whose type names another `CSTRUCT` — nested structs, fixed-size arrays, unions, and bitfields are not supported, and there is no packing control. A struct laying out larger than **1024 bytes** is `NATIVE_CSTRUCT_TOO_LARGE`: the struct buffer lives in the marshaling thunk's stack frame, so an unbounded size decoded from a crafted `.mfp` would be a frame-overflow primitive.

`SYMBOL "sqlite3_open"` gives the exact native symbol name to look up in the loaded library. The MFBASIC function name is the public wrapper name; it does not have to match the native symbol name.

`ABI (...) AS ...` gives the native C-facing call shape. The `FUNC` signature is the MFBASIC-facing wrapper type; the `ABI` signature is the host-library symbol's argument and return representation. Each ABI slot is `name type` in native C argument order, and slots bind to wrapper parameters **by name** (so `path` in the ABI matches the `path` parameter). The native return is named too, after `AS`: it is always `AS <name> <ctype>`, so a `void` function is `AS r CVoid` (only a `FREE` block's ABI return is a bare `AS <ctype>`); a return with a single identifier after `AS` is rejected with `MFB_PARSE_INVALID_IDENTIFIER` ("must be `AS <name> <ctype>`"). [[src/ast/link_items.rs:parse_abi_spec]] Every slot name is an ordinary identifier — none is magic. Every wrapper parameter must map to an ABI slot of the same name, and every ordinary (input) ABI slot must be satisfied by a wrapper parameter or a `CONST` pin — otherwise `NATIVE_ABI_UNBOUND_PARAM` / `NATIVE_ABI_UNBOUND_SLOT`. An `OUT` slot needs neither: it is native storage the callee fills, surfaced by naming it in `RETURN`.

Native ABI types are separate from MFBASIC source types. The names below are the ones the marshaling backend acts on, and they are the **only** names an `ABI (...)` **return** may use, and the only ones a `CSTRUCT` **field** may use. An `ABI (...)` **slot** may additionally name a `CSTRUCT` declared in the same `LINK` alias — that is how a struct is passed, and the struct rules then apply instead of the scalar table. Any other name is rejected with `NATIVE_ABI_UNKNOWN_CTYPE`, on both the source path and the `.mfp` package path. Two of the names below are position-restricted — `CVoid` is valid only as the ABI return (a C function takes no `void` argument), and `CString` only as an argument (it means "build a NUL-terminated copy of this `String` for the duration of the call"; a C function returning `char *` is declared `CPtr` and paired with a wrapper `AS String`, which drives the copy-out). An `OUT` slot is a produced value and so takes a return-shaped ctype. (A separate, narrower allow-list governs which C-ABI type names are rejected from a wrapper's MFBASIC-facing signature via `NATIVE_CPTR_ESCAPE`; it does **not** include `CBool`, `CByte`, or `CVoid`, and it answers the opposite question — do not confuse the two.) [[src/types.rs:CAbiType]] [[src/ir/link.rs:abi_ctype_valid_as_argument]] [[src/ir/link.rs:abi_ctype_valid_as_return]] [[src/ir/verify/link.rs:check_link_function]] [[src/resolver/mod.rs:is_c_abi_type]]

| Type | Meaning |
|------|---------|
| `CInt8`, `CInt16`, `CInt32`, `CInt64` | Signed fixed-width C integer values. |
| `CUInt8`, `CUInt16`, `CUInt32`, `CUInt64` | Unsigned fixed-width C integer values. |
| `CBool` | C `_Bool` / `bool` value (return marshals a nonzero value to `TRUE`, zero to `FALSE`). |
| `CFloat`, `CDouble` | 32-bit (`float`) and 64-bit (`double`) C floating-point values. |
| `CByte` | C `unsigned char` byte value (return marshals the low 8 bits). |
| `CString` | Null-terminated UTF-8 string pointer created from a MFBASIC `String` for the duration of the call. |
| `CPtr` | Opaque native pointer value used only inside native bindings. It cannot be inspected, manipulated, stored, returned, or named by ordinary MFBASIC code except as the hidden representation of a declared `RESOURCE`. |
| `CVoid` | Native `void` return. Valid only as an ABI return type (and the `FREE` deallocator return). Use MFBASIC `Nothing` for the wrapper's source-level return type. |
| `CBuffer` | A runtime-sized writable byte buffer the callee fills, surfaced as `List OF Byte`. Valid **only** as an `OUT` slot carrying a `BUFFER … SIZE` clause and named by `RETURN`; see below. |

The fixed-width names are preferred over C spellings such as `int` or `long`, because those spellings vary by platform. Bindings should map the platform header's actual ABI to one of these types.

**Wrapper types pair with ctypes.** The thunk marshals by ctype only, so each wrapper parameter's MFBASIC type must be the type its slot's (or its `BIND IN` field's) ctype pairs with, and the wrapper's result type must be the type of the value `RETURN` produces. A mismatch is a binding bug and a build error (`NATIVE_ABI_TYPE_MISMATCH`), never a run-time conversion:

| ctype | parameter (argument) | produced value (ABI return, `OUT` slot) | input slot read by `RETURN` |
|-------|----------------------|------------------------------------------|-----------------------------|
| `CInt8` … `CInt64`, `CUInt8` … `CUInt64` | `Integer` | `Integer` | `Integer` |
| `CByte` | `Byte` | `Byte` | `Byte` |
| `CBool` | `Boolean` | `Boolean` | `Boolean` |
| `CFloat`, `CDouble` | `Float` | `Float` | `Float` |
| `CString` | `String` | — | — |
| `CPtr` | a native resource | `AS RES <native resource>`, or `String` (copy-out) | — |
| `CBuffer`, `CVoid`, a `CSTRUCT` | paired by their own rules (`NATIVE_BUFFER_INVALID`, the position rules, `NATIVE_STRUCT_FIELD_MISMATCH`) | | |

A computed `RETURN` is `Boolean` for a comparison or `AND`/`OR`/`NOT`, and `Integer` for arithmetic or an integer literal. A *native resource* is a type a `RESOURCE … CLOSE BY` declaration names (the program's own or an import's) or a type some `LINK` function of the program produces `AS RES`; the second is what the thunk wraps and unwraps, and it is the only record a decoded package carries. A `RES`/`STATE` marker is not compared — whether one belongs is the resource rules' question. A type that is itself a C ABI type or a `CSTRUCT` name is reported by `NATIVE_CPTR_ESCAPE`/`NATIVE_CSTRUCT_ESCAPE` instead, and a `List OF Byte` result by the `CBuffer` rules. The check runs in `ir::verify`, so a decoded `.mfp` gets it too. [[src/ir/link.rs:c_abi_pairing]] [[src/ir/verify/link_pairing.rs:check_link_type_pairing]]

> Implementation status: the spellings `CFloat32`/`CFloat64`, `CIntPtr`, `CUIntPtr`, and `CSize` do **not** exist — use `CFloat`/`CDouble` and an explicit fixed-width integer instead. Writing one is rejected with `NATIVE_ABI_UNKNOWN_CTYPE`. [[src/codegen/link/thunk/link_thunk/lower_thunk.rs:lower_link_thunk]]

The marshaling boundary aims to validate values rather than silently corrupting them. As implemented:

* A `CInt32` **argument** is range-checked: a 64-bit MFBASIC `Integer` that does not fit signed 32-bit fails with `ErrOverflow` (`77050010`) instead of truncating. The argument loop special-cases only `CString` and `CInt32`; every other ABI argument type — the narrower integers (`CInt8`/`CInt16`, the `CUInt*` family), `CBool`, `CByte`, and `CPtr` — is passed through as a raw 64-bit value with no narrowing or validation. (`CDouble` arguments are loaded into a floating-point register but otherwise unmodified.)
* A `CFloat` crosses as a real C `float` at every boundary. An argument or `BIND IN` field fed by a parameter is rounded to binary32 (nearest, ties to even); a finite value too large for binary32 fails with `ErrFloatOverflow` (`77050015`) before the call. A `CFloat` return, `OUT` slot, or struct field is widened exactly to a `Float` and then passes the same finiteness gate as `CDouble`. [[src/codegen/link/thunk/link_thunk/value_marshal.rs:emit_narrow_to_cfloat]] [[src/codegen/link/thunk/link_thunk/value_marshal.rs:emit_widen_from_cfloat]]
* A by-value `CFloat`/`CDouble` argument travels in the target C ABI's floating-point argument register. Every other argument, including an `OUT` slot of either type (its word's address), travels in an integer register. Win64 assigns those registers by argument position, shared across the two banks; the other targets count the banks separately. [[src/codegen/link/thunk/link_thunk/lower_thunk.rs:lower_link_thunk]]
* An integer literal bound to a `CFloat`/`CDouble` slot (`CONST`) or field (`BIND IN`) is converted to that numeric value, not stored as the integer's bit pattern. [[src/codegen/link/thunk/link_thunk/value_marshal.rs:c_literal_bits]]
* A `CDouble` or `CFloat` **return** that is NaN or infinite is rejected with `ErrFloatNaN` (`77050013`) / `ErrFloatInf` (`77050014`), at the native result boundary (§4.1). A `CBool` **return** is normalized (nonzero→`TRUE`). Every C ABI defines only the low N bits of an N-bit integer result, so a narrow integer read back — the ABI return and every `OUT` word — is extended from its declared width before anything reads it: `CInt8`/`CInt16`/`CInt32` are sign-extended (an `int8_t` of `-1` surfaces as `-1`), `CByte`/`CUInt8`/`CUInt16`/`CUInt32` zero-extended (whatever the callee left above the width is discarded). The bare `RETURN`, a `SUCCESS_ON`/`ERROR_ON` gate and a `RETURN` expression all read that one extended value. `CInt64`/`CUInt64`/`CPtr` fill the register and load unchanged. [[src/codegen/link/thunk/link_thunk/struct_marshal.rs:emit_extend_c_int]] [[src/codegen/link/thunk/link_thunk/struct_marshal.rs:narrow_int_width]]
* The bytes of a returned `CPtr`-to-`String` are validated as UTF-8, failing with `ErrEncoding` (`77020004`) when malformed; a NULL return yields an empty `String`. [[src/codegen/link/thunk/link_thunk/value_marshal.rs:emit_copy_cstring_to_string]]
* The `String` a `CPtr` wrapper returns is the thunk's own fresh arena block (a NULL return allocates its empty `String` too), owned by whoever receives it like any other `String` a call returns: a binding, a returned or stored value keeps it, and used as a statement temporary (`len(lib::f())`, `"a" & lib::f()`, an `IF` operand, a discarded call) it is freed at the end of the statement. A `String` result a wrapper produces any other way is not promised fresh. [[src/ir/link.rs:IrLinkFunction]] [[src/codegen/engine/value/builder_values/ownership.rs:call_returns_fresh_string]]
* A `CString` **argument** is copied verbatim and NUL-terminated without an interior-NUL check; a C string consumer sees only the prefix before an embedded NUL. [[src/codegen/link/thunk/link_thunk/value_marshal.rs:emit_copy_string_to_cstring]]
* Every `CString` copy a call makes — an argument's or a `BIND IN` struct field's — is freed when the call returns, on every exit of the wrapper: success, a `SUCCESS_ON` rejection, and a marshalling failure (an `ErrOverflow` range check, an allocation failure, a closed-handle guard). The C function must not keep the pointer past the call; to keep the text it copies it (for SQLite, `SQLITE_TRANSIENT`). [[src/codegen/link/thunk/link_thunk/value_marshal.rs:CStringCopies]]

**Passing a struct (`INOUT` / `BIND IN`).** An `ABI (...)` slot may name a `CSTRUCT` as its ctype. The thunk stages a sized, aligned buffer in its frame, **zeroes it entirely**, writes the bound input fields, and passes its *address* as the C argument — the same shape as an `OUT` scalar, only sized.

```basic
FUNC getFormat(index AS Integer) AS AudioFormat
  SYMBOL "sf_command"
  ABI (sndfile CPtr, command CInt32, info INOUT SfFormatInfo, datasize CInt32) AS status CInt32
  CONST sndfile = NOTHING
  CONST command = 4129                   ' SFC_GET_SIMPLE_FORMAT
  CONST datasize = SIZEOF SfFormatInfo
  BIND IN info
    format = index                       ' the one input field; the rest stay zero
  END BIND
  RETURN info                            ' the post-call struct, as an AudioFormat
  SUCCESS_ON status = 0
END FUNC
```

A struct slot takes a direction: `IN` (the default) for a struct the callee only reads, `OUT` for one it only fills, `INOUT` for both. `INOUT` on a non-struct slot is rejected — a scalar is either an argument or a produced value, never both. The buffer is **always fully zeroed** before the call: that is a correctness requirement (libsndfile demands a zeroed `SF_INFO` for a non-RAW read) and a safety one — an unzeroed buffer would hand the thunk's stack contents to the C library.

`BIND IN <slot> … END BIND` writes named fields before the call; every field it does not name is zero. A value is a wrapper parameter or an integer literal. This is why the caller writes `getFormat(3)` rather than constructing a whole record whose other fields the C function immediately overwrites. `BIND IN` on an `OUT` slot is rejected (the callee fills it), as is naming a field the `CSTRUCT` does not declare, or binding a parameter that does not exist (`NATIVE_BIND_IN_INVALID`).

A parameter consumed by `BIND IN` needs no ABI slot of its own — it feeds a struct *field*. Likewise an `IN` struct slot needs no parameter: its `BIND IN` block satisfies it.

**Integer-slot limit (target-dependent).** A `LINK` thunk calls a real C function, so its arguments follow the target's **external** C ABI, not the compiler's internal calling convention. AArch64 (AAPCS64) and riscv64 pass eight integer arguments in registers; SysV x86-64 passes only **six**, taking the rest from the stack. Stack arguments are not yet staged for native calls, so a native function declaring more integer (non-`CDouble`) ABI slots than the target passes in registers is **rejected at build time** rather than called with arguments the callee never reads. The limit comes from the selected target's external register model; `CDouble` slots are counted separately. It applies to the C call's ABI slots only, never to the wrapper's MFBASIC parameters: the wrapper itself is called by the compiler's internal convention, which passes parameters past the eighth on the stack, so a wrapper may declare any number of parameters (ten feeding one `IN` struct slot is one integer slot). [[src/codegen/link/thunk/link_thunk/lower_thunk.rs:lower_link_thunk]] [[src/target/shared/regmodel.rs:external_int_argument_registers]]

`RETURN <struct-slot>` builds the `CSTRUCT`'s mapped record from the buffer the callee filled, so the wrapper must return that record type. `RETURN` on an `IN` struct slot is rejected: an input slot is zeroed and never read back. Field values marshal by width and signedness — a signed narrow field is sign-extended (so a `CInt32` of `-1` surfaces as `-1`, not `4294967295`), a `CBool` normalizes to `TRUE`/`FALSE`, and a `CDouble` that is NaN or infinite is rejected, since an MFBASIC `Float` is always finite. Writing a field range-checks the same way a `CInt32` argument does: a 64-bit `Integer` that does not fit the C field fails with `ErrOverflow` rather than truncating. [[src/codegen/link/thunk/link_thunk/struct_marshal.rs:marshal_struct_out]]

**A native resource that carries `STATE` (`BIND STATE`).** A native `LINK` function that produces a resource may declare a `STATE T` clause on its `RES` return — `FUNC openFile(path) AS RES SoundFile STATE FileInfo` — exactly as an ordinary function does (§15.5), and under the same two rules: the clause sits on a resource (`TYPE_STATE_REQUIRES_RESOURCE`) and names a copyable, defaultable record `TYPE` (`TYPE_STATE_INVALID`), on a native parameter as on a native return. Such a resource carries STATE the same way a built-in `File STATE T` does: `.state` reads it, a state update made through any reference to it is visible to the owning scope, and drop reclaims it.

**Every** native resource is a 112-byte resource **record** — a type tag at offset 0, a handle at offset 8, a closed flag at offset 16, a STATE payload pointer at offset 24, and the owner word at offset 32, which the producing thunk writes `0` (unowned) — whether or not it declares `STATE`. A stateless native resource is a record whose STATE pointer is null, not a bare `CPtr`; the native symbol still receives the raw handle, which the thunk loads from the record before the call. The uniform representation is what gives a stateless resource a closed flag, which a bare handle had nowhere to store.

`BIND STATE <res-slot> = <out-struct-slot>` populates that STATE from a struct the native call filled through an `OUT` parameter: the thunk marshals the filled `CSTRUCT` (via its `AS S` record, exactly as `RETURN <struct-slot>` does) into the returned resource's STATE payload. This is the shape a library like libsndfile needs — `sf_open` hands back an `SNDFILE*` and fills an `SF_INFO`, which becomes the handle's state:

```basic
FUNC openFile(path AS String) AS RES SoundFile STATE FileInfo
  SYMBOL "sf_open"
  ABI (path CString, mode CInt32, info OUT SfFileInfo) AS file CPtr
  CONST mode = 16
  BIND STATE file = info        ' the returned resource carries the filled SF_INFO
  ERROR_ON file = NOTHING
  RETURN file
END FUNC
```

Without `BIND STATE`, a stateful native return's STATE default-initializes (the caller's binding allocates it) exactly as a built-in resource's does. `<out-struct-slot>` must be an `OUT` `CSTRUCT` slot whose `AS S` record matches the resource's declared STATE type, and `<res-slot>` must name the slot the wrapper returns — the STATE always attaches to the returned resource, so naming any other slot is a mistake and is rejected (`NATIVE_BIND_STATE_INVALID`) rather than silently ignored. A native FUNC may declare at most one `BIND STATE`. A resource's STATE type is fixed: every native declaration that names it — a producer's return, the close op's resource parameter — must agree on it (`TYPE_STATE_MISMATCH`), since the payload carries no runtime tag. The stateful return and its STATE ride an exported signature, so an importer binds the resource and reads its `.state` across the package boundary. [[src/codegen/link/thunk/link_thunk/lower_thunk.rs:lower_link_thunk]]

**`CString` struct fields.** A `const char *` field marshals both ways. Coming **out**, the pointer is copied into an owned MFBASIC `String`, its bytes validated as UTF-8 (`ErrEncoding` if not), and a NULL yields `""`. Going **in**, a `String` field becomes a NUL-terminated C buffer that lives for the duration of the call.

The out direction is **copy-and-leave**: the wrapper copies the bytes and never frees the source. That is correct when the C library owns the storage and keeps it valid — libsndfile's format names live in a `static const` table, so freeing them would be a wild free. There is deliberately **no per-field `FREE`**: the compiler cannot tell a library-owned pointer from a caller-owned one (it is a fact about the C API, not the type), so a struct field is always copy-and-leave. **Using a `CString` struct field for caller-owned storage therefore leaks it** — a binding that needs to release a returned pointer must take it as the wrapper's own `CPtr` result and use a `FREE` block. A `CPtr` field is rejected outright: a raw pointer may not surface in a record.

A `String` field carries the marshaler's existing embedded-NUL gap: the copy does not scan for an interior NUL, so a `String` containing one truncates on the C side. [[src/codegen/link/thunk/link_thunk/value_marshal.rs:emit_copy_string_to_cstring]]

ABI parameters may use a direction modifier:

| Form | Meaning |
|------|---------|
| `OUT T` | Pass a pointer to native storage and copy the produced value back after the call. The pointer lifetime ends when the native call returns. |
| `CPtr` | Pass a resource handle or opaque pointer as-is inside the binding boundary. |

The parser accepts `IN`, `OUT`, and `INOUT`; no `REF` modifier exists. `IN` is the default, and `INOUT` is restricted to struct slots. [[src/ast/link_items.rs:parse_abi_spec]]

**Bulk byte output (`CBuffer` and `BUFFER <slot> SIZE <expr>`).** Every other ABI ctype is fixed-width: its size is a constant the compiler knows, and both the C struct layout computer and the thunk's frame layout rest on that. A C bulk-read API — `sf_readf_short`, `read`, `recv` — instead takes a caller-allocated buffer and a capacity, and the capacity is computed from the *other* arguments. `CBuffer` is the ctype for that slot, and `BUFFER <slot> SIZE <expr>` is where its capacity is stated:

```basic
FUNC readFrames(file AS RES SoundFile, frames AS Integer, channels AS Integer) AS List OF Byte
  SYMBOL "sf_readf_short"
  ABI (sndfile CPtr, buf OUT CBuffer, frames CInt64) AS read CInt64
  BUFFER buf SIZE frames * channels * 2
  RETURN buf LENGTH read * channels * 2
END FUNC
```

`SIZE` is in **bytes**, and the expression may read the wrapper's **parameters** and its **`CONST` pins** — nothing else. Naming anything else is `NATIVE_ABI_UNBOUND_SLOT`.

That is narrower than `SUCCESS_ON` / `RETURN`, and deliberately so. Those are evaluated *after* the native call, so they may read the ABI return and `OUT` slots. A `BUFFER … SIZE` decides how many bytes to allocate *before* the call runs, so the ABI return and every `OUT` slot are still uninitialized at that point. Naming one is not a typo but a causality error, and it would silently size a buffer from stack garbage — so it is rejected rather than accepted and read.

Deriving the capacity from a sibling slot by naming convention (a `buflen CInt64` next to a `buf OUT CBuffer`) was rejected: it is implicit, unstated in the `ABI` line, and silently picks the wrong slot whenever a C function takes two lengths. The clause states the relationship the C API actually has.

`SIZE` is a **memory-safety boundary the author owns**: it must be greater than or equal to the maximum number of bytes the callee can write into the buffer. The compiler cannot verify this — it cannot know which ABI slot (if any) the C function treats as `buf`'s write length, nor how a multi-argument API derives it — so the write's safety rests on the `SIZE` expression being large enough. To keep an understated `SIZE` from silently corrupting the arena, the thunk allocates `SIZE` plus a small guard region, stamps a canary past the `SIZE`-th byte before the call, and checks it after: a callee that wrote past `SIZE` clobbers the canary and the call traps with `ErrNativeBufferOverrun` (`7-703-0010`) instead of continuing on corrupted memory. The guard detects writes that alter the canary after the native call returns; it cannot contain arbitrary native memory corruption or guarantee recovery. `SIZE` must cover the callee's maximum write.

A `CBuffer` is legal in exactly one position, and every other use is rejected with `NATIVE_BUFFER_INVALID` on both the source path and the `.mfp` package path:

* It must be `OUT`. `IN`/`INOUT CBuffer` would need a `List OF Byte` *input* marshal, which does not exist; there is no send direction.
* It must carry exactly one `BUFFER … SIZE` clause. Zero leaves the capacity undefined, more than one leaves it ambiguous.
* A `BUFFER` clause must name a `CBuffer` slot of the same function.
* It must be the slot `RETURN` names. Unlike a scalar `OUT`, which merely goes unread, an unreturned buffer costs a runtime-sized allocation whose bytes nothing can observe.
* The wrapper's return type must then be `List OF Byte` — and, conversely, **a wrapper returning `List OF Byte` must return a `CBuffer` slot.** Nothing else can produce a byte list.
* It cannot be a `CSTRUCT` field (a struct field needs a constant offset) and cannot be the ABI return proper (`AS r CBuffer`): a C function fills storage the caller passed in, it does not return a buffer whose size the caller declared.
* It **must** carry a `RETURN <slot> LENGTH <expr>` clause. See below.

**Reporting what was written (`RETURN <slot> LENGTH <expr>`).** The buffer is allocated at its full `SIZE` capacity, but a C bulk read routinely writes less — a short read, an EOF, an error. `LENGTH` says, in **bytes**, how much the callee actually wrote, and it is what the returned list's length becomes:

```basic
  BUFFER buf SIZE frames * channels * 2
  RETURN buf LENGTH read * channels * 2
```

Unlike `SIZE`, a `LENGTH` expression is evaluated **after** the call, so it may read the ABI return and any `OUT` slot — which is the point, since that is where the callee reports what it wrote. The value is **clamped to `[0, capacity]`**: `read(2)`, `pread(2)` and `sf_read_short` all return `-1` on error and `0` at EOF, and an unclamped negative stored as a length is a huge *unsigned* value that would send every later read off the end of the block.

`LENGTH` is **mandatory** on a returned `CBuffer`, not optional. Without it the list's length would be the buffer's full capacity, so a callee that short-writes would leave the remainder as uninitialized arena memory readable as ordinary data. Requiring the clause closes that by construction and costs nothing at run time; zero-filling every buffer instead would mean an O(N) write on every call, including the calls that fill it completely. A callee that always fills the buffer simply writes `LENGTH n`.

The buffer's *capacity* deliberately stays at the full `SIZE` after truncation. That is what lets the arena reclaim the whole block — block size is computed from capacity, so lowering it would leak the tail — and `capacity > count` is sanctioned headroom (§Collections); a value-semantic copy is shrink-to-fit, so the slack disappears the first time the list is copied.

A `SIZE` that is negative, or larger than the project's buffer ceiling, raises `ErrInvalidArgument` **before anything is allocated**: the size comes from a wrapper parameter, so without a ceiling it is an unbounded allocation request driven by the caller.

That ceiling is **64 MiB** by default and is set per project by `options.maxBuffer` in `project.json`, in MiB:

```json
{
  "name": "recorder",
  "options": { "maxBuffer": 256 }
}
```

Valid values are whole numbers from 1 to 4096 (MiB); anything else is `PROJECT_JSON_FIELD_TYPE`. The default of 64 MiB is ~5.8 minutes of stereo 48 kHz 16-bit audio.

`options.maxBuffer` is the **consuming** project's setting, not the binding's. `LINK` thunks are emitted when an executable links, so the application that imports a binding decides how much memory one native read may claim — a binding cannot raise an application's ceiling on its behalf, and a package does not carry one.

`BUFFER` capacities and `RETURN ... LENGTH` expressions are serialized with the native function and restored from compiled `.mfp` packages. Source and imported bindings use the same buffer marshaling. [[src/ir/binary/link_codec.rs:encode_link_function]] [[src/ir/binary/link_codec.rs:decode_link_function]]

**Pinning constant and NULL arguments (`CONST slot = value`).** The `ABI (...)` line always states the true native signature — every C argument in C order. Some of those arguments are fixed values the caller never supplies (a `-1` length, a NULL callback, a sentinel destructor). `CONST <slot> = <value>` pins one ABI slot to a fixed value and removes it from the wrapper's parameter list. The value is checked against the slot's declared ABI type. `NOTHING` pins a C NULL on a pointer slot; a pointer-sized integer literal pins a sentinel pointer (e.g. `-1` for SQLite's `SQLITE_TRANSIENT`). A `CONST` slot is input-only — marking it `OUT` or as the result is rejected (`NATIVE_CONST_OUT`), and pinning an unknown slot is `NATIVE_CONST_UNKNOWN_SLOT`. A pin is call metadata baked into the native frame; it never materializes as a source value, so it cannot forge or leak a `CPtr`. A pinned integer is lowered as a 64-bit **bit pattern**, so the full unsigned range is available: `CONST flags = 0xFFFFFFFFFFFFFFFF` pins all sixty-four bits, exactly as the equivalent `-1` does. A pin's literal must denote an integer: `CONST a = 0.5` is `NATIVE_CONST_UNKNOWN_SLOT` (not foldable), and a non-integer `BIND IN` literal is `NATIVE_BIND_IN_INVALID`, even on a `CFloat`/`CDouble` slot or field, where an integer literal is converted to its value. [[src/ir/lower_link.rs:link_const_bits]] [[src/ir/shape/mod.rs:link_const_foldable]]

```basic
FUNC bindText(stmt AS Stmt, iCol AS Integer, zVal AS String) AS Nothing
  SYMBOL "sqlite3_bind_text"
  ABI (stmt CPtr, iCol CInt32, zVal CString, nByte CInt32, destructor CPtr) AS status CInt32
  CONST nByte = -1            ' bind up to the terminating NUL
  CONST destructor = -1       ' SQLITE_TRANSIENT (void*)-1: copy the bytes now
  SUCCESS_ON status = 0
END FUNC
```

**Success gating (`SUCCESS_ON` / `ERROR_ON`).** When the native return is a status code rather than the result, a Boolean expression over the named slots decides success:

| Form | Meaning |
|------|---------|
| `SUCCESS_ON <expr>` | The wrapper succeeds when `<expr>` is true; any other outcome auto-propagates as an `Error`. |
| `ERROR_ON <expr>` | The De Morgan complement of `SUCCESS_ON`; the wrapper fails when `<expr>` is true. A wrapper states one, not both. |

`<expr>` is any Boolean expression over slot names, including compound conditions: `SUCCESS_ON status = 0`, `SUCCESS_ON status >= 0`, or `SUCCESS_ON status = 100 OR status = 101`. Comparisons bind tighter than `AND`/`OR` (§11), so the compound form needs no parentheses. `SUCCESS_ON status = 0` is common for libraries such as SQLite; `ERROR_ON status = -1` is common for POSIX-style APIs. When the gate fails, the wrapper produces `ErrNativeBindingCallFailed` (`77030008`), which auto-propagates like any other call failure.

An identifier in `<expr>` names an `ABI (...)` slot or the ABI return, and is resolved against them: a name that is neither is rejected with `NATIVE_ABI_UNBOUND_SLOT`. The ABI return resolves to the status **extended from its declared width** (see the marshaling list above), so `ERROR_ON status = -1` on a `CInt32` or `CInt16` return compares against `-1` and not `4294967295`. An `OUT` slot resolves to its produced value, extended the same way, so a gate may read what the callee wrote. The expression language is **integer-only**: a comparison is an integer compare and a name reads its slot's integer word, so naming a `CFloat`/`CDouble` slot (the ABI return, an `OUT` slot or an input slot) in a gate, a computed `RETURN` or a `LENGTH`, or writing a non-integer literal (`0.5`, `1.0`) anywhere in one, is `NATIVE_LINK_EXPR_FLOAT`. A floating-point result reaches the wrapper only as a bare `RETURN` of the ABI return or an `OUT` slot, which is the marshaled passthrough with its finiteness gate, not an expression. [[src/ir/verify/link.rs:check_link_function]] [[src/ir/shape/declarations.rs:walk_link]] [[src/ir/lower_link.rs:lower_link_expr]] [[src/codegen/link/thunk/link_thunk/link_expr.rs:emit_link_expr]]

**Naming the result (`RETURN <expr>`).** A wrapper's result is whatever `RETURN <expr>` names. There is exactly one such clause, and `<expr>` is the same expression language `SUCCESS_ON` uses — so `RETURN db` is the degenerate case where the expression is a bare slot reference, and `RETURN status = 100` is the computed case.

`RETURN <slot>` over an `OUT` slot surfaces the value the callee produced (a handle, a count); `RETURN <abi-return-name>` passes the C return through, marshaled by its ctype; and any other expression computes the result from the named slots. For example SQLite's `sqlite3_step` returns `SQLITE_ROW` (100) or `SQLITE_DONE` (101); the wrapper returns `AS Boolean` meaning "a row is ready":

```basic
FUNC step(stmt AS Stmt) AS Boolean
  SYMBOL "sqlite3_step"
  ABI (stmt CPtr) AS status CInt32
  SUCCESS_ON status = 100 OR status = 101   ' both are non-errors
  RETURN status = 100                       ' TRUE iff a row is ready
END FUNC
```

A plain value-returning call needs no gate: name the C return and hand it back, e.g. `ABI (stmt CPtr, name CString) AS value CInt32` + `RETURN value`. A value-producing wrapper with no `RETURN` is rejected (`NATIVE_ABI_NO_RESULT`); a `Nothing` wrapper with one is `NATIVE_ABI_RESULT_MARKER`.

**Multiple outputs — not implemented.** A wrapper surfaces exactly one result, so an ABI signature whose C function produces two independent outputs cannot express both. A binding works around it by splitting the call, or by using a follow-up query that returns the second value on its own (libsndfile's `sf_open` fills an `SF_INFO` *and* returns a handle; a binding takes the handle from `sf_open` and reads the info back with `SFC_GET_CURRENT_SF_INFO`).

```basic
TYPE DivModResult
  quotient AS Integer
  remainder AS Integer
END TYPE

LINK "mylib" AS mylib
  FUNC divmod(a AS Integer, b AS Integer) AS DivModResult
    SYMBOL "divmod"
    ABI (a CInt32, b CInt32, quotient OUT CInt32, remainder OUT CInt32) AS CVoid
    ' No way to name both OUT slots as the result — DEFERRED, not compilable.
  END FUNC
END LINK
```

Multiple `OUT` slots parse and marshal, but `RETURN` does not construct a record from several slots. A returned resource may separately receive a struct payload through `BIND STATE`. [[src/ast/link_items.rs:parse_link_function]]

**Freeing a caller-owned return (`FREE`).** A `CPtr` result mapped to an owned MFBASIC value (such as `AS String`) is **copied** out of the native buffer and the source pointer is then left untouched — *copy-and-leave*. That is correct when the native library **owns** the buffer and keeps it valid (a transient or static pointer), as with `sqlite3_column_text`. When the call instead returns a buffer the **caller owns and must release** — `sqlite3_expanded_sql`, `sqlite3_mprintf`, `strdup` — copy-and-leave would leak it. A `FREE` block names the produced slot and the deallocator that releases it:

```basic
LINK "sqlite3" AS sqlite
  FUNC expandedSql(stmt AS Stmt) AS String
    SYMBOL "sqlite3_expanded_sql"
    ABI (stmt CPtr) AS text CPtr
    RETURN text
    FREE text
      SYMBOL "sqlite3_free"
      ABI (ptr CPtr) AS CVoid
    END FREE
  END FUNC
END LINK
```

`FREE text` means: after the wrapper has copied the `text` slot into its owned MFBASIC result, pass the **original** native pointer to the named deallocator. The nested `SYMBOL`/`ABI` declare that deallocator — exactly one pointer parameter and a `CVoid` return. The freed slot must be the named `CPtr` ABI return; a `FREE` naming an `OUT` slot is rejected. [[src/ir/shape/declarations.rs:walk_link]] The deallocator runs **once, after the copy, on the success path only**; if the wrapper fails before the value is produced (a failed `SUCCESS_ON` gate, a marshaling error), nothing is freed. A NULL produced pointer is passed to the deallocator unchanged, because deallocators such as `sqlite3_free` define NULL as a no-op. The original pointer is never surfaced as an MFBASIC value, so `FREE` is the only sanctioned way to release a caller-owned native return — a raw `CPtr` cannot be handed back to source code to free by hand (`NATIVE_CPTR_ESCAPE`). A wrapper carries one deallocator descriptor; it does not provide independent deallocation rules for several outputs. [[src/ir/link.rs:IrLinkFunction]]

Rules:

- `LINK` names and all declared `SYMBOL` names are resolved before `main` starts. Native libraries are not lazy-loaded. The backend emits a load-time initializer `_mfb_linker_init` that `dlopen`s each distinct library with `RTLD_NOW` and `dlsym`s every declared symbol (and every `FREE` deallocator) into a per-function global pointer slot. [[src/codegen/link/thunk/link_thunk/mod.rs:_mfb_linker_init]]
- **The filename `dlopen` is given is the one the binding author declared** for the build's exact `(os, arch, libc)`, resolved from that binding's `libraries` section (`./mfb spec tooling project-manifest`). The compiler does not synthesize a soname. See *Locator resolution* below. [[src/codegen/link/locator/link_locator.rs:resolve]]
- If a required native library or symbol cannot be loaded before `main`, the initializer fails with an error carrying `ErrNativeBindingUnavailable` (`77030007`, `ERR_NATIVE_LINK_LOAD_CODE`). The program entry handles this exactly like a failed global initializer and aborts before running `main`. (Note: this differs from the build-time linker diagnostic `5-500-0001`/`LINK_FAILED`, not the runtime load-failure code.)
- Linked names occupy a package-like namespace. A package-qualified name such as `sqlite::open` follows the same two-part rule as package access.
- A native call may resolve only the symbols declared by `SYMBOL` entries in the binding package. Dynamic lookup by source strings or computed names is not available to ordinary MFBASIC code.
- Native functions expose ordinary MFBASIC signatures. At call sites they auto-unwrap, auto-propagate, and participate in `MATCH` like any other fallible function. A direct call `alias::func(...)` is a call to a declared function: the shape pass checks its arity (`TYPE_CALL_ARITY_MISMATCH`), argument types (`TYPE_CALL_ARGUMENT_MISMATCH`) and names (`TYPE_UNKNOWN_ARGUMENT_NAME`) against the wrapper's MFBASIC parameters, and lowering binds named arguments by name, fills omitted defaults and lowers each argument against its parameter type — one table (`alias.func` keys beside the `.mfb` functions) serves both. [[src/ir/shape/expressions.rs:callee_params]] [[src/ir/lower/typing.rs:function_params]] [[src/ir/lower/call_args.rs:lower_local_call_arguments]]
- Native functions may accept and return MFBASIC primitive values, strings, byte lists, and declared resource types through an explicit `ABI` mapping, each paired with its ctype by the table under *Wrapper types pair with ctypes*; any other pairing is `NATIVE_ABI_TYPE_MISMATCH`.
- A value-returning native function must name its result with exactly one `RETURN <expr>`; otherwise it is rejected with `NATIVE_ABI_NO_RESULT`. A `Nothing` wrapper must not declare one (`NATIVE_ABI_RESULT_MARKER`). A second `RETURN` is also `NATIVE_ABI_RESULT_MARKER`; `SYMBOL`, `ABI`, `BIND STATE` and `FREE` (and the `SYMBOL`/`ABI` inside a `FREE`) are each written at most once, and `SUCCESS_ON` and `ERROR_ON` together at most once — a repeat is reported at the repeating clause (`MFB_PARSE_UNEXPECTED_STATEMENT`, "A native FUNC may declare at most one …") and the first is kept. `CONST`, `BIND IN` and `BUFFER` may repeat under their own rules. [[src/ast/link_items.rs:first_clause]] Within one function the ABI slot names and the native return's name are distinct (`SYMBOL_DUPLICATE_LOCAL`), and a native function name is declared once per `LINK` alias, across all of its blocks (`SYMBOL_DUPLICATE_TOP_LEVEL`). [[src/ir/verify/link.rs:check_link_function]] [[src/resolver/mod.rs:collect_top_level_symbols]] A slot named `return` does not parse — the name carries no meaning and is a keyword.
- A `FREE` block must name the `CPtr`-typed ABI return — and its deallocator must declare exactly one pointer parameter and a `CVoid` return. The deallocator is called once on the success path, after the produced value is copied into the wrapper's owned MFBASIC result, with the original (possibly NULL) native pointer; it is not called on a failed call. Without a `FREE` block a `CPtr` result is copied and the source pointer is left untouched (copy-and-leave), which leaks a caller-owned buffer — `FREE` is the only way to release one.
- `RESOURCE` is a declaration form for concrete opaque unique-handle types; it is not an inheritance base type and cannot be used as a generic catch-all type.
- Native resource ownership is declared at package scope with `RESOURCE <Name> CLOSE BY <closeFn>`. Raw C ABI types (`CPtr`, `CString`, `CInt32`, …) may appear only inside `ABI (...)` slots, never in a wrapper's MFBASIC-facing signature; a `CPtr` exists solely as the hidden representation of a declared resource and must not escape into an ordinary API (`NATIVE_CPTR_ESCAPE`).
- `OUT` native pointer values are temporary call-frame values (there is no `REF` modifier). Native code must not retain them after return; if a binding needs retained native storage, it must model that storage as a declared `RESOURCE`.
- An `ABI (...)` slot's C type, and the ABI return's, must name a type the marshaling backend implements; anything else is `NATIVE_ABI_UNKNOWN_CTYPE`. `CVoid` is return-only and `CString` argument-only (see the type table above). Enforced on both the source and package paths.
- A `CSTRUCT`'s layout is computed from its field ctypes and is never declared or transported; offsets are recomputed when a package is decoded. A struct the compiler cannot lay out faithfully is rejected (`NATIVE_CSTRUCT_INVALID`), and one over 1024 bytes is `NATIVE_CSTRUCT_TOO_LARGE`.
- A `CSTRUCT` name is nameable only in its declaration, an `ABI (...)` slot's ctype position, and `SIZEOF`; anywhere else is `NATIVE_CSTRUCT_ESCAPE`.
- A struct slot's buffer is always fully zeroed before the call, so an unbound field is `0` and no stack contents reach the C library. `BIND IN` writes its inputs; `RETURN <slot>` reads the result back as the `CSTRUCT`'s mapped record. `INOUT` is valid only on a struct slot.
- Native `LINK` resources slot into the resource model of §15 unchanged: bound with `RES`, passed as a pointer at ordinary calls (which do not move ownership), auto-closed by lexical drop through the registered close op, stored only as resource pointers in `RES` slots or fields, and thread-sendable only with `THREAD_SENDABLE`. Diagnostics specific to native bindings use codes `1-102-0008`…`0009`, `2-203-0089`…`0098`, and `2-203-0123` (see `./mfb man errors`).
- Native libraries are platform-specific dependencies. A binding package declares which concrete shared object to load per platform in its project.json `libraries` section; the compiler encodes those locators into the `.mfp` (`./mfb spec package native-bindings`), together with a sha256 for any library the author vendors. The native library itself is never portable binary representation and is not carried inside the `.mfp` — only its name, or its hash.
- Two **built-in** packages also load platform libraries at run time, through the same `dlopen`/`dlsym` mechanism but internal to their runtime helpers rather than via a `LINK` block: `tls` (Network.framework/Security.framework on macOS, `libssl`/`libcrypto` on Linux) and `crypto` (Security.framework SecKey on macOS, `libcrypto.so.3` falling back to `libcrypto.so.1.1` on Linux, for the NIST-EC public-key operations only — every other `crypto` primitive is a portable software core). These built-ins resolve their symbols lazily inside each helper call, not in `_mfb_linker_init`, and surface load failures as ordinary package errors (`ErrTlsFailed` / `ErrUnknown`), not `ErrNativeBindingUnavailable`. See `./mfb spec stdlib crypto` for the crypto backend split.

**Example:**

```

EXPORT RESOURCE Db CLOSE BY sqliteLink::close
RESOURCE Stmt CLOSE BY sqliteLink::finalize

LINK "sqlite3" AS sqliteLink
  FUNC open(path AS String) AS RES Db
    SYMBOL "sqlite3_open"
    ABI (path CString, db OUT CPtr) AS status CInt32
    SUCCESS_ON status = 0
    RETURN db
  END FUNC

  FUNC openV2(path AS String, flags AS Integer) AS RES Db
    SYMBOL "sqlite3_open_v2"
    ABI (path CString, db OUT CPtr, flags CInt32, zVfs CPtr) AS status CInt32
    CONST zVfs = NOTHING         ' NULL: use the default VFS
    SUCCESS_ON status = 0
    RETURN db
  END FUNC

  FUNC close(db AS Db) AS Nothing
    SYMBOL "sqlite3_close"
    ABI (db CPtr) AS status CInt32
    SUCCESS_ON status = 0
  END FUNC

  FUNC busyTimeout(db AS Db, ms AS Integer) AS Nothing
    SYMBOL "sqlite3_busy_timeout"
    ABI (db CPtr, ms CInt32) AS status CInt32
    SUCCESS_ON status = 0
  END FUNC

  FUNC exec(db AS Db, sql AS String) AS Nothing
    SYMBOL "sqlite3_exec"
    ABI (db CPtr, sql CString, callback CPtr, arg CPtr, errmsg CPtr) AS status CInt32
    CONST callback = NOTHING     ' NULL: no per-row callback
    CONST arg = NOTHING          ' NULL: no callback argument
    CONST errmsg = NOTHING       ' NULL: report failures through status, not a buffer
    SUCCESS_ON status = 0
  END FUNC

  FUNC prepare(db AS Db, sql AS String) AS RES Stmt
    SYMBOL "sqlite3_prepare_v2"
    ABI (db CPtr, sql CString, nByte CInt32, prepared OUT CPtr, pzTail CPtr) AS status CInt32
    CONST nByte = -1             ' read sql up to the terminating NUL
    CONST pzTail = NOTHING       ' NULL: discard the trailing-SQL pointer
    SUCCESS_ON status = 0
    RETURN prepared
  END FUNC

  FUNC bindText(stmt AS Stmt, iCol AS Integer, zVal AS String) AS Nothing
    SYMBOL "sqlite3_bind_text"
    ABI (stmt CPtr, iCol CInt32, zVal CString, nByte CInt32, destructor CPtr) AS status CInt32
    CONST nByte = -1             ' bind up to the terminating NUL
    CONST destructor = -1        ' SQLITE_TRANSIENT (void*)-1: copy bytes now, do not alias
    SUCCESS_ON status = 0
  END FUNC

  FUNC bindParameterIndex(stmt AS Stmt, name AS String) AS Integer
    SYMBOL "sqlite3_bind_parameter_index"
    ABI (stmt CPtr, name CString) AS value CInt32
    RETURN value
  END FUNC

  FUNC step(stmt AS Stmt) AS Boolean
    SYMBOL "sqlite3_step"
    ABI (stmt CPtr) AS status CInt32
    SUCCESS_ON status = 100 OR status = 101
    RETURN status = 100
  END FUNC

  FUNC columnText(stmt AS Stmt, col AS Integer) AS String
    SYMBOL "sqlite3_column_text"
    ABI (stmt CPtr, col CInt32) AS text CPtr
    RETURN text
  END FUNC

  FUNC columnType(stmt AS Stmt, col AS Integer) AS Integer
    SYMBOL "sqlite3_column_type"
    ABI (stmt CPtr, col CInt32) AS value CInt32
    RETURN value
  END FUNC

  FUNC columnInt(stmt AS Stmt, col AS Integer) AS Integer
    SYMBOL "sqlite3_column_int64"
    ABI (stmt CPtr, col CInt32) AS value CInt64
    RETURN value
  END FUNC

  FUNC columnDouble(stmt AS Stmt, col AS Integer) AS Float
    SYMBOL "sqlite3_column_double"
    ABI (stmt CPtr, col CInt32) AS value CDouble
    RETURN value
  END FUNC

  FUNC columnCount(stmt AS Stmt) AS Integer
    SYMBOL "sqlite3_column_count"
    ABI (stmt CPtr) AS value CInt32
    RETURN value
  END FUNC

  FUNC finalize(stmt AS Stmt) AS Nothing
    SYMBOL "sqlite3_finalize"
    ABI (stmt CPtr) AS status CInt32
    SUCCESS_ON status = 0
  END FUNC

  FUNC expandedSql(stmt AS Stmt) AS String
    SYMBOL "sqlite3_expanded_sql"
    ABI (stmt CPtr) AS text CPtr
    RETURN text
    FREE text
      SYMBOL "sqlite3_free"
      ABI (ptr CPtr) AS CVoid
    END FREE
  END FUNC

  FUNC errmsg(db AS Db) AS String
    SYMBOL "sqlite3_errmsg"
    ABI (db CPtr) AS text CPtr
    RETURN text
  END FUNC

  FUNC extendedErrcode(db AS Db) AS Integer
    SYMBOL "sqlite3_extended_errcode"
    ABI (db CPtr) AS value CInt32
    RETURN value
  END FUNC

  FUNC errstr(code AS Integer) AS String
    SYMBOL "sqlite3_errstr"
    ABI (code CInt32) AS text CPtr
    RETURN text
  END FUNC
END LINK
```

## Locator resolution

`LINK "sqlite3"` names a **logical** library. Which concrete shared object that
becomes is declared by the binding author's project.json `libraries` section (see
`./mfb spec tooling project-manifest` for the schema) and carried in the `.mfp` as
the `NATIVE_LIBRARY_TABLE`. At **executable** build time the compiler resolves,
for the exact `(os, arch, libc)` being emitted, the **most-specific** matching
locator.

A locator matches when its `os` equals the target's, and its `arch` and `libc` are
each either absent (a wildcard meaning *any*) or equal to the target's. Among
matches, **specificity** is the number of axes pinned — `(arch specified? 1:0) +
(libc specified? 1:0)` — and the highest wins:

| locator | building `linux/riscv64/musl` | specificity |
| --- | --- | --- |
| `{os: linux, type: system, source: libsqlite3.so.0}` | matches (both wildcards) | 0 |
| `{os: linux, arch: riscv64, libc: musl, source: libsqlite3-riscv64-musl.so}` | matches | 2 |

The vendored build wins here; every other Linux slot falls to the system soname.
"Vendor on one slot, the system library everywhere else" therefore needs no
special rule — and because a Linux `vendor` locator must pin both axes, it always
outranks a wildcarding `system` entry for its exact slot.

- No matching locator → `NATIVE_LIBRARY_NO_MATCH` (**build error**, not a runtime
  `ErrNativeBindingUnavailable`). A build error beats emitting a soname that
  cannot load.
- Two equally-specific matches → `NATIVE_LIBRARY_AMBIGUOUS` (build error). Only
  reachable via genuinely duplicate entries.
- A logical name is a label each package picks for itself, but the merged IR's
  `LINK` functions carry only that label, so it is resolved once for the whole
  program. Two units (imported packages, or a package and the project) that declare
  one logical name must therefore declare the same locators — compared as a set, in
  full and independent of the target, so a build that passes on one target cannot
  start failing on another. Different locators → `NATIVE_LIBRARY_LABEL_CONFLICT`
  (build error, reported once, before any library is resolved or any executable is
  written), naming the label, both units and both locator sets. Identical
  declarations (a shared system library) are one library and build.
  [[src/codegen/link/locator/link_locator.rs:label_conflict]] [[src/codegen/link/locator/link_locator.rs:from_units]]

A Linux `mfb build` emits both libc flavors from one invocation, each its own
codegen pass with its own data image, so a locator that differs per libc lands in
the correct binary automatically.

### What gets `dlopen`ed

The emitted string is always a bare **filename**, never a path — the loader finds
it, via the system search path for a `system` locator or the executable's RPATH
for a `vendor` one:

- a **`system`** locator emits its `source` verbatim: the exact soname;
- a **`vendor`** locator emits `<declaring-unit>-<source>`, the disambiguated name
  the build copies the file under. Vendor filenames are unique only *within* one
  manifest, and the output flattens every vendor file into one directory, so two
  packages each shipping a `libfoo.so` would otherwise silently load one another's
  library.

### Vendor verification

A `.mfp` carries a vendored library's **sha256, never its bytes**. Where the file
comes from depends on who declared the locator:

| whose locator | vendor file read from | who puts it there |
| --- | --- | --- |
| the project's own `libraries` section | `<project>/vendor/<source>` | the author, by hand |
| an imported binding's section-10 table | `<project>/packages/<name>.vendor/<source>` | `mfb pkg add`/`pkg install`, automatically |

An imported binding's vendored libraries **arrive with the package**: publishing
uploads each one to the registry as its own content-addressed blob, and
installing downloads every blob the package's section-10 table names, verifying
each against the signed hash before it is allowed to exist under a usable name.
Nothing has to be placed by hand. (See `./mfb spec package-manager
repository-protocol` for the blob endpoints and the ordering argument.)

At build time the compiler hashes the resolved file and compares it to the
recorded digest, whichever root it came from:

- missing/unreadable → `NATIVE_LIBRARY_FILE_MISSING` (build error, naming the full
  expected path);
- digest differs → `NATIVE_LIBRARY_HASH_MISMATCH` (build error — the wrong version
  of the library).

### How a vendored library is found at run time

The verified file is copied into the build's output directory and the executable
carries an **RPATH** pointing at it, so `dlopen` of the bare filename resolves —
from any working directory, and after the whole output directory is moved:

| build | rpath | vendor files |
| --- | --- | --- |
| linux console | `$ORIGIN/vendor` (`DT_RUNPATH`) | `build/vendor/` |
| linux `--app` | `$ORIGIN/../lib` (`DT_RUNPATH`) | `build/<name>.AppDir/usr/lib/`, and therefore inside the sealed `<name>.AppImage` |
| macos console | `@loader_path/vendor` (`LC_RPATH`) | `build/vendor/` |
| macos `--app` | `@executable_path/../Frameworks` (`LC_RPATH`) | `build/<name>.app/Contents/Frameworks/` |
| windows console | *(no rpath — see below)* | `build/vendor/` |

The two Linux shapes differ by exactly that one string: an app build's executable
sits at `usr/bin/<name>` inside the AppDir, one directory below its libraries, so
it cannot share the console build's `$ORIGIN/vendor`. Because the AppImage is a
*sealed* file, the vendored libraries are copied into the AppDir **before** the
seal closes it (`finalize_app_bundle` runs after `copy_vendor_libraries`); nothing
can be added afterwards.

A build with no `vendor` locators emits **no** vendor RPATH and no vendor directory. `DT_RUNPATH` (tag 29) is
used rather than the deprecated `DT_RPATH`, so `LD_LIBRARY_PATH` can still
override it. RPATH is what keeps `dlopen` a bare-filename call with no runtime
code: the loader resolves it, and the executable's own `DT_RUNPATH`/`LC_RPATH` is
consulted for a `dlopen` issued from the executable itself, which is where
`_mfb_linker_init` lives.

**Windows has no rpath**, so the vendor directory is found at run time instead of
at link time. `_mfb_linker_init` uses the Win32 loader (`LoadLibraryExA` +
`GetProcAddress`) in place of `dlopen`/`dlsym`, and for a vendored library it
builds the absolute path `<exe_dir>\vendor\<name>` — `GetModuleFileNameA` to find
the running executable, `PathRemoveFileSpecA` (shlwapi) to strip the filename,
then `lstrcatA` to append `\vendor\<name>` — and loads it with
`LoadLibraryExA(path, NULL, LOAD_WITH_ALTERED_SEARCH_PATH)`, so the DLL and its
own dependencies resolve from `vendor/` regardless of the working directory. A
`system` locator is loaded by bare name through the default DLL search
(`LoadLibraryExA(name, NULL, 0)`); the vendor-path construction runs only for the
libraries a build actually vendors, so a Windows build that vendors nothing needs
none of it. This is the run-time analogue of `$ORIGIN/vendor`: the same
`build/vendor/` layout, reached by constructing the path at load time rather than
recording it in the image.

Only *resolved* locators are copied — a project vendoring blobs for six targets
ships one per build. Both Linux libc flavors share the one `build/vendor/`, which
is sound because vendor filenames are unique project-wide.

Each copied file is named `<declaring-unit>-<source>` — the package (or project)
that declared the locator, then the filename — because the output directory is
flat and the filename *is* the library's identity to `dlopen`. Two packages each
vendoring a `libfoo.so` would otherwise silently load one another's library.

The *input* side is disambiguated too, by a different mechanism: an imported
binding's vendored files live in a per-package `packages/<name>.vendor/`
directory, so two imported packages that each vendor a `libfoo.so` hold distinct
files on disk and both resolve. The prefix then keeps them distinct in the flat
output directory. The prefix does not make the name unique, though: unit names and
vendor filenames may both contain `-`, so project `a-b` vendoring `c.dylib` and
dependency `a` vendoring `b-c.dylib` both copy to `a-b-c.dylib` (as would a project
that shares its own name with one of its dependencies). Two resolved libraries with
one output name and different contents are `NATIVE_LIBRARY_VENDOR_COLLISION`, naming
both declaring units and the output name; the build is refused before anything is
linked, so no executable is written. Libraries with one output name and identical
contents (the two Linux libc flavors resolving to one locator) are one library.
[[src/cli/build/native_libs.rs:resolved_vendor_libraries]] [[src/cli/build/native_libs.rs:check_vendor_collisions]]

The build performs **no signature check** on a vendored dylib, and adds no
diagnostic for it. Worth knowing rather than discovering: Apple Silicon requires
loadable code to carry at least an ad-hoc signature, so an unsigned vendored
`.dylib` may be refused by `dyld` regardless of where it sits. Satisfying that is
the vendoring author's responsibility; most distributed dylibs already are signed.

Package installation fetches declared vendored-library blobs from the registry;
the `.mfp` stores their metadata and hashes, not library bytes.

## See Also

* ./mfb spec tooling project-manifest — the `libraries` locator schema
* ./mfb spec package native-bindings — how `LINK` metadata is carried in `.mfp`
* ./mfb spec linker import-selection — native import resolution at link time
* ./mfb spec language resource-management — the resource model `LINK` handles join
* ./mfb man errors — diagnostics raised for native bindings
