# Linux app sandbox: profile.sandbox, Landlock and seccomp

The Linux counterpart of `planning/app.md` (macOS) and `planning/app-win.md`
(Windows). Same project.json keys where the concept is shared.

Scope: Linux `--app` builds (the AppImage). Console builds are not sandboxed.

## What a Linux `--app` build produces today

One AppImage per libc flavor, `build/<name>-glibc.AppImage` and
`build/<name>-musl.AppImage` (`src/os/linux/appimage/mod.rs`). Each is sealed
from `<name>-<flavor>.AppDir` (`src/os/linux/appdir.rs`): `AppRun`, a `.desktop`
entry, the icon, `usr/bin/<name>`, and the resources under `usr/share/<name>`.
Nothing is sandboxed. An AppImage has no permission manifest.

## What it adds

1. The compiler writes a `profile.sandbox` into the build's resources, so it
   ships in every AppImage at `usr/share/<name>/profile.sandbox`.
2. The program applies that profile to itself at startup with Landlock (file
   system and TCP) and seccomp (system calls and socket families), before any
   other startup code runs. Firejail itself is not needed or used.

The file uses Firejail's profile syntax, but the meaning is MFB's: the runtime
reads the subset listed below and gives each line the meaning in "Directives the
runtime reads". It is **not** a Firejail profile and isn't promised to behave the
same under Firejail (`${APPDIR}` and `${APPTMP}` aren't Firejail macros, and
Firejail's `whitelist` hides the rest of a directory where Landlock doesn't).

### What the sandbox does and doesn't stop

It is best-effort confinement of a program that may be buggy or exploited, with
these limits, all stated in `mfb man store linux`:

* Landlock can only grant. Rules add up: a path gets every right of every rule
  on it or above it. A `read` grant nested inside a read-write folder is
  read-write.
* Connecting to a Unix socket by path is not a file access Landlock controls, and
  `unix` is always allowed. So D-Bus, PipeWire/PulseAudio, Wayland, X11,
  ssh-agent and gpg-agent sockets stay reachable. `nosound` therefore withholds
  `/dev/snd` only; audio and the microphone through PipeWire still work.
* `protocol` limits which sockets the program can create. A descriptor it
  inherited is not affected.
* Dropping `execve` stops starting programs; it doesn't stop code already running
  in the process.

## profile.sandbox is a forced resource

* Always written on a Linux `--app` build, generated from what the program uses
  (same reachability rule as `planning/app.md`: whole program, packages included).
* Placed at the resource root, so it lands where `os::appResourcePath("profile.sandbox")`
  resolves: `usr/share/<name>/profile.sandbox` in the AppDir and AppImage.
* If the project's own `resources` already put a `profile.sandbox` at the
  resource root, that file is used instead of the generated one, and a
  post-compile message says so.

## Generated profile

The generated file has four parts.

### 1. Always (the runtime, GTK, display, fonts, GPU)

A starting list. It must be confirmed by tracing the GTK and Canvas examples
(`strace -f -e trace=%file,%network`) on both glibc and musl before landing,
and anything missing added here.

```
# mfb: generated for <name> <major>.<minor>.<patch>.<build>, based on firejail
nonewprivs
seccomp

read-only /usr
read-only /lib
read-only /lib64
read-only /etc
read-only /proc
read-only /sys
read-only /dev/null
read-only ${APPDIR}

whitelist /dev/dri
whitelist /dev/shm
whitelist ${APPTMP}
whitelist ${RUNUSER}/dconf
read-only /tmp/.X11-unix
read-only ${HOME}/.Xauthority
read-only ${HOME}/.config/gtk-4.0
read-only ${HOME}/.config/fontconfig
read-only ${HOME}/.local/share/fonts
whitelist ${HOME}/.cache/fontconfig
```

* `${APPDIR}` is the AppImage mount (`/tmp/.mount_…`), exported by the AppImage
  runtime. It must be readable because vendored libraries are loaded from it by
  RPATH after startup, and the resources live there.
* `/dev/null` is needed because `emit_reserve_standard_fds` opens it right after
  the sandbox is applied.
* `${APPTMP}` is the app's own temp directory, replacing all of `/tmp` (which
  holds other programs' files). The runtime uses `${RUNUSER}/<name>`, created
  mode 0700 if missing and refused unless it is a real directory owned by this
  user (`O_NOFOLLOW` + `fstat`); with no `${RUNUSER}`, a fresh
  `mkdtemp("/tmp/<name>-XXXXXX")`. It sets `TMPDIR` to it before anything else
  runs, so `fs::tempDirectory` (which reads `TMPDIR`) and child processes use it.
* `${RUNUSER}` itself is not granted, only `dconf` (GTK settings). The sockets
  in it are reachable anyway (above); the trace confirms whether anything else
  in it is opened as a file.
* The app's own directories, `os::appDataPath` and `os::appCachePath`, are
  always granted read-write by the runtime itself, not by profile lines. The
  runtime works them out with the same code as those functions, so the
  `XDG_DATA_HOME` / `XDG_CACHE_HOME` overrides are handled. So a reader can see
  the grant, the profile also lists the default spelling:

```
whitelist ${HOME}/.local/share/<name>
whitelist ${HOME}/.cache/<name>
```

### 2. Documents

`os::appDocumentsPath` on Linux is the user's Documents folder
(`planning/app.md`), so it is granted read-write when `fs::*` or
`os::appDocumentsPath` is used:

```
whitelist ${DOCUMENTS}
```

### 3. grants

Same `grants` object as macOS and Windows, one macro per folder:

| Grant | `read` | `readWrite` |
| --- | --- | --- |
| `downloads` | `whitelist ${DOWNLOADS}` + `read-only ${DOWNLOADS}` | `whitelist ${DOWNLOADS}` |
| `pictures` | `whitelist ${PICTURES}` + `read-only ${PICTURES}` | `whitelist ${PICTURES}` |
| `music` | `whitelist ${MUSIC}` + `read-only ${MUSIC}` | `whitelist ${MUSIC}` |
| `movies` | `whitelist ${VIDEOS}` + `read-only ${VIDEOS}` | `whitelist ${VIDEOS}` |

The runtime resolves the macros from `user-dirs.dirs`, using the parser that
already finds Documents (`src/codegen/builtins/os/gen_user_dirs.rs`), extended
to the other four keys.

**A folder that resolves to `${HOME}` or above is not granted.** `xdg-user-dirs`
sets a folder to `$HOME/` when it doesn't exist, so `whitelist ${DOWNLOADS}`
could otherwise grant the whole home folder. After resolving (`realpath`), a
`${DOCUMENTS}` `${DOWNLOADS}` `${PICTURES}` `${MUSIC}` or `${VIDEOS}` path equal
to `${HOME}` or an ancestor of it is skipped, and named in the startup notice
(not the loud warning). The same check applies to every `whitelist` line, so a
custom profile can't grant `${HOME}` or `/` read-write either.

### 4. Network, audio, processes

| Program uses | Profile lines |
| --- | --- |
| no network trigger | `net none` and `protocol unix` |
| a client trigger (`tcp::connect`, `tls::connect`, `udp::send`, `udp::receive`, `http::read`, `http::write`, `http::startRead`, `net::lookup`, `net::ping`) | `protocol unix,inet,inet6,netlink` |
| a server trigger (`tcp::listen`, `tls::listen`, `udp::bind`, `http::server`, `http::serverSSL`) | `protocol unix,inet,inet6,netlink`, plus TCP bind allowed (below) |
| no `audio::*` | `nosound` |
| `audio::*` | `whitelist /dev/snd`, `read-only ${HOME}/.asoundrc` |
| no `process::*` | `seccomp.drop execve,execveat` |
| `process::*` | (nothing extra; `/usr` is already readable and executable) |

The trigger lists are the same as the macOS entitlements in `planning/app.md`.
`unix` stays in every `protocol` line because GTK needs it for Wayland, X11 and
D-Bus.

## Startup: applying the profile

This runs first in the Linux `--app` entry, before `emit_reserve_standard_fds`
(`src/codegen/engine/function/entry/process_setup.rs`), before the arena, and
before the GTK bootstrap (`src/target/linux_gtk/bootstrap.rs`) starts any
thread. Landlock and seccomp apply to the calling thread and the threads and
children it creates afterwards, so the sandbox has to be in place while there
is still one thread. Only the dynamic loader and libc's own startup run before
it, and that can't be avoided.

1. **Find the file.** `readlink("/proc/self/exe")`, then the same
   `strip "bin/<name>", append "share/<name>"` derivation `os::appResourcePath`
   uses (`resource_base_offset` in `src/codegen/builtins/os/gen_paths.rs`).
   Inside an AppImage, `/proc/self/exe` is the binary inside the mount, so this
   finds `${APPDIR}/usr/share/<name>/profile.sandbox` with no special case.
   The same holds when the AppDir is run directly.
2. **Read and parse it.** Resolve the macros: `${HOME}` the way
   `os::userHomePath` does; `${DOCUMENTS}` `${DOWNLOADS}` `${PICTURES}`
   `${MUSIC}` `${VIDEOS}` from `user-dirs.dirs`; `${RUNUSER}` from
   `XDG_RUNTIME_DIR`, else `/run/user/<uid>`; `${APPDIR}` from `APPDIR`, else the
   directory two levels above the executable; `${APPTMP}` as in part 1 (created
   here, and `TMPDIR` set to it).
3. **Prepare everything, apply nothing.** Probe the Landlock ABI, open every
   path, build the ruleset and the BPF program in memory. Any failure here is a
   loud warning with nothing applied.
4. **Check for one thread** (`Threads:` in `/proc/self/status`). Landlock has no
   way to restrict threads that already exist, so with more than one the
   sandbox is not applied (loud warning, reason names the thread count).
5. **`prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)`.** Landlock's `restrict_self`
   and an unprivileged seccomp filter both require it. It can't be undone, and
   it also means a program started by `process::*` can't gain privileges
   (`sudo`, `pkexec` and other setuid programs don't work).
6. **Landlock** (below).
7. **seccomp** (below), installed after Landlock so the filter doesn't need to
   allow the Landlock calls.
8. **Report** what was applied (below), then continue with the normal startup.

The runtime records each of steps 5–7 as applied or not. Nothing applied can be
undone, so a later failure doesn't roll back an earlier step; the report says
exactly which parts are in force.

### Landlock

There are no libc wrappers, so the calls go through libc `syscall(2)`:
`landlock_create_ruleset` 444, `landlock_add_rule` 445, `landlock_restrict_self`
446. The numbers are the same on x86_64, aarch64 and riscv64.

* **Probe first.** `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)`
  returns the kernel's Landlock ABI version.
    - `ENOSYS`: the kernel has no Landlock.
    - `EOPNOTSUPP`: Landlock is built in but disabled at boot.
    - ABI 1 (5.13–5.18): Landlock is not used. Without `REFER`, Landlock
      refuses every rename or link between directories, which breaks
      `fs::rename` across folders.
    - All three print the **loud warning** below and continue without file
      restriction. seccomp is still installed, and the warning says so.
* **Best effort by ABI version.** Handle only the access rights this kernel
  knows, masking out newer ones. As I remember them (check against the kernel's
  `landlock.h` when implementing):

| ABI | Kernel | Adds |
| --- | --- | --- |
| 1 | 5.13 | file system: execute, read, write, make, remove |
| 2 | 5.19 | `REFER` (rename and link between directories) |
| 3 | 6.2 | `TRUNCATE` |
| 4 | 6.7 | TCP `BIND_TCP` and `CONNECT_TCP` |
| 5 | 6.10 | `IOCTL_DEV` |
| 6 | 6.12 | signal and abstract unix socket scoping |

* **Path rules.** Open each path with `O_PATH | O_CLOEXEC` and add a
  `LANDLOCK_RULE_PATH_BENEATH` rule. A path that doesn't exist is skipped
  quietly (no `~/.asoundrc` is normal).
    - `read-only P`: read file, read directory, and execute, except that
      execute is left out when `P` is under `${HOME}`, `${RUNUSER}`, `/tmp`,
      `/dev`, `/proc`, `/sys` or `/etc`, or under any `whitelist` path. So
      execute goes to `/usr`, `/lib`, `/lib64` and `${APPDIR}` (a read-only
      squashfs mount), and never to a path the app can write.
    - `whitelist P` (not also `read-only`): every file-system right except
      execute.
    - Rules add up (Landlock only grants), so the checks above are made on the
      resolved paths (`realpath`) of the whole profile before any rule is added.
    - Everything not listed is denied, the opposite of Firejail, where system
      directories are readable by default. That's why part 1 lists `/usr`,
      `/etc` and the rest explicitly.
* **Network (ABI 4 and up).**
    - `net none`: handle both TCP rights with no rules, which denies all TCP.
    - Client only: handle `BIND_TCP` with no rules, so connecting works and
      listening doesn't.
    - Server: don't handle either.
    - Landlock doesn't cover UDP. That is left to the seccomp `socket()` filter.
    - Below ABI 4, `net none` still holds (seccomp allows only `unix` sockets),
      but a client-only program can also listen. The startup notice says so.
* **`landlock_restrict_self(ruleset, 0)`**, then close the ruleset fd.

### seccomp

Install a BPF filter with `seccomp(SECCOMP_SET_MODE_FILTER, 0, &prog)` via
`syscall(2)` (x86_64 317, aarch64 and riscv64 277).

* **Architecture check first.** A syscall from any other architecture is
  killed (`SECCOMP_RET_KILL_PROCESS`), and so are x32 numbers
  (`nr >= 0x40000000`) on x86_64. Otherwise a 32-bit call would bypass the list.
* **`seccomp`**, the default list, returns `EPERM` for syscalls an app never
  needs, modelled on Firejail's default list: `mount`, `umount2`, `pivot_root`,
  `move_mount`, `open_tree`, `fsopen`, `fsmount`, `fspick`, `ptrace`,
  `process_vm_readv`, `process_vm_writev`, `kexec_load`, `kexec_file_load`,
  `init_module`, `finit_module`, `delete_module`, `bpf`, `perf_event_open`,
  `userfaultfd`, `keyctl`, `add_key`, `request_key`, `reboot`, `swapon`,
  `swapoff`, `syslog`, `acct`, `settimeofday`, `clock_settime`, `adjtimex`,
  `clock_adjtime`, `quotactl`, `setns`, `name_to_handle_at`,
  `open_by_handle_at`, `vhangup`, `io_uring_setup`, `io_uring_enter`,
  `io_uring_register`, plus `iopl` and `ioperm` on x86_64. io_uring is refused
  because `IORING_OP_SOCKET` creates sockets without `socket()`, which would get
  past the `protocol` filter.
* Refused calls return `EPERM` rather than killing the process, so a library
  that tries `execve` or another refused call gets an error it can handle.
* **`seccomp.drop <list>`** adds those syscalls to the `EPERM` list.
* **`protocol <list>`**: `socket()` and `socketpair()` with a family not on the
  list return `EAFNOSUPPORT` (`unix` → `AF_UNIX`, `inet` → `AF_INET`,
  `inet6` → `AF_INET6`, `netlink` → `AF_NETLINK`).
* **`net none`** is enforced through `protocol unix` (above) together with
  Landlock's TCP rules.

### Directives the runtime reads

| Directive | Effect |
| --- | --- |
| `# …`, blank line | ignored |
| `read-only <path>` | Landlock read, plus execute outside writable areas (above) |
| `whitelist <path>` | Landlock read-write, no execute (read-only if also `read-only`) |
| `nonewprivs` | always applied anyway; accepted |
| `seccomp` | default syscall list |
| `seccomp.drop <syscalls>` | extra syscalls refused |
| `protocol <families>` | socket families allowed |
| `net none` | no TCP (Landlock) and no `inet`/`inet6` |
| `nosound` | `/dev/snd` is not granted (it isn't unless whitelisted); accepted |

Macros are `${HOME}` `${DOCUMENTS}` `${DOWNLOADS}` `${PICTURES}` `${MUSIC}`
`${VIDEOS}` `${RUNUSER}` `${APPDIR}` `${APPTMP}`. An unknown macro is a parse
error.

Any other Firejail directive (`include`, `blacklist`, `private-*`, `caps.*`, …)
is accepted, ignored, and listed in the startup notice.
`blacklist` in particular can't be expressed in Landlock, which only grants.

## Startup notice

One line to stderr, only when something is weaker than the profile asks and the
sandbox is otherwise in place: ignored directives, skipped grants (folder
resolves to `${HOME}`), no TCP bind restriction below ABI 4, rights this kernel's
ABI doesn't know.

## The loud warning

Printed to stderr, at startup, before anything else the program prints. This
fails open: the app keeps running with whatever was applied, exactly as
requested.

```
########################################################################
##  WARNING: <name> IS NOT SANDBOXED                                  ##
##  <reason>                                                          ##
##  <what is in force>                                                ##
########################################################################
```

`<what is in force>` is built from the record in startup step 8:

* nothing applied: `The app has full access to your files and network.`
* seccomp only: `File access is not restricted. System-call and socket limits are active.`
* Landlock only (banner says `IS ONLY PARTLY SANDBOXED`): `File limits are active. System-call and socket limits are not.`

`<reason>` is one of:

* `profile.sandbox could not be loaded: <path>: <errno text>`, when the file is
  missing or unreadable.
* `profile.sandbox line <n> could not be parsed: <line>`, when it's malformed.
  Nothing from the file is applied.
* `this kernel has no Landlock (ENOSYS)`.
* `Landlock is disabled on this system (EOPNOTSUPP); enable it with the lsm= boot parameter`.
* `Landlock ABI 1 (Linux 5.13–5.18) can't rename between folders; Linux 5.19 or later is needed`.
* `<n> threads were already running; the sandbox needs one`.
* `<call> failed: <errno text>` for any other failure while preparing or applying the profile.

A GUI app launched from the desktop has no terminal, so stderr goes to the
session journal. The warning is printed before GTK starts, so it can't be shown
in the window.

## Post-compile messages (Linux)

Same queue and the same rules as `planning/app.md`: display text only, no codes,
printed last, never stops the build.

* The project supplies its own `profile.sandbox`, so the generated one wasn't written.

## project.json

No new keys. Linux uses the shared `version`, `bundleId` (unchanged: Linux keeps
`gtk_app_id`), and `grants`. A `linux` object is reserved for future
Linux-only keys.

## Man pages

* `mfb man store`: add Linux. Explain the AppImage, `profile.sandbox`, what
  `grants` does on Linux, and the not-sandboxed warning.
* `mfb man store linux`:
    - what the generated profile allows and why
    - supplying your own `profile.sandbox` through `resources`
    - the directives the runtime reads, and that other Firejail directives are ignored
    - that the file uses Firejail syntax with MFB meaning, and is not a Firejail profile
    - what the sandbox doesn't stop ("What the sandbox does and doesn't stop")
    - checking a kernel: Landlock needs Linux 5.19 or later and must be enabled
      (`cat /sys/kernel/security/lsm` should list `landlock`)
    - the startup notice and the loud warning

## Spec topics to update (same change, Hard Completion Gate)

* `src/docs/spec/app/02_linux-runtime.md`: the sandbox step at the start of
  startup, the order of operations, and the warnings.
* `src/docs/spec/linker/07_linux-aarch64.md`, `08_linux-x86_64.md`,
  `09_linux-riscv64.md`: the new `prctl` and `syscall` imports.
* `src/docs/spec/tooling/01_project-manifest.md`: `grants` now has an effect on
  Linux; the reserved `linux` object.
* `src/docs/spec/stdlib/14_os.md`: in a sandboxed Linux app, `appDocumentsPath`,
  `appDataPath` and `appCachePath` are granted; other paths need `grants`.
  `fs::tempDirectory` returns `${APPTMP}`.

## Acceptance tests

Each runs the built AppImage on a real kernel and checks the effect, not just
the generated lines.

* Trace (part 1): the GTK and Canvas examples, glibc and musl, x86_64 and
  aarch64, open nothing outside the profile; GTK, Canvas, DNS, a TLS client and
  audio playback and recording work.
* Effective rights: writing to `/usr`, executing from `${APPTMP}`,
  `${DOCUMENTS}` and `${HOME}`, and reading `/tmp` outside `${APPTMP}` all fail.
* `user-dirs.dirs` with `XDG_DOWNLOAD_DIR="$HOME/"` and a `downloads` grant:
  the grant is skipped, the notice names it, and `${HOME}` is not writable.
* A `read` grant nested in a read-write folder: read-write, as documented.
* `net none`: `tcp::connect` and `udp::send` fail; an io_uring socket attempt
  fails. Client-only: listening fails on ABI 4+, and the notice shows below it.
* No `process::*`: `execve` returns `EPERM`; the app keeps running.
* Missing, unreadable and malformed profile; an unknown macro; a custom
  profile through `resources`.
* Kernel without Landlock, Landlock disabled, ABI 1, and a forced failure at
  each of steps 3–7: the banner text matches what is actually in force.
