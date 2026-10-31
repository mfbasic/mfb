# Linux app sandbox: profile.firejail, Landlock and seccomp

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

1. The compiler writes a `profile.firejail` into the build's resources, so it
   ships in every AppImage at `usr/share/<name>/profile.firejail`.
2. The program applies that profile to itself at startup with Landlock (file
   system and TCP) and seccomp (system calls and socket families), before any
   other startup code runs. Firejail itself is not needed or used.

The file uses Firejail's profile syntax, so the same file also works with
`firejail --profile=profile.firejail ./<name>.AppImage`. The runtime reads only
the subset listed below.

## profile.firejail is a forced resource

* Always written on a Linux `--app` build, generated from what the program uses
  (same reachability rule as `planning/app.md`: whole program, packages included).
* Placed at the resource root, so it lands where `os::appResourcePath("profile.firejail")`
  resolves: `usr/share/<name>/profile.firejail` in the AppDir and AppImage.
* If the project's own `resources` already put a `profile.firejail` at the
  resource root, that file is used instead of the generated one, and a
  post-compile message says so.

## Generated profile

The generated file has four parts. Every path line is valid Firejail syntax.

### 1. Always (the runtime, GTK, display, fonts, GPU)

A starting list. It must be confirmed by tracing the GTK and Canvas examples
(`strace -f -e trace=%file,%network`) on both glibc and musl before landing,
and anything missing added here.

```
# mfb: generated for <name> <major>.<minor>.<patch>.<build>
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
whitelist /tmp
whitelist ${RUNUSER}
whitelist /tmp/.X11-unix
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
* The app's own directories, `os::appDataPath` and `os::appCachePath`, are
  always granted read-write by the runtime itself, not by profile lines. The
  runtime works them out with the same code as those functions, so the
  `XDG_DATA_HOME` / `XDG_CACHE_HOME` overrides are handled. For Firejail users
  the profile also lists the default spelling:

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

Same `grants` object as macOS and Windows. Firejail has a macro for each folder:

| Grant | `read` | `readWrite` |
| --- | --- | --- |
| `downloads` | `whitelist ${DOWNLOADS}` + `read-only ${DOWNLOADS}` | `whitelist ${DOWNLOADS}` |
| `pictures` | `whitelist ${PICTURES}` + `read-only ${PICTURES}` | `whitelist ${PICTURES}` |
| `music` | `whitelist ${MUSIC}` + `read-only ${MUSIC}` | `whitelist ${MUSIC}` |
| `movies` | `whitelist ${VIDEOS}` + `read-only ${VIDEOS}` | `whitelist ${VIDEOS}` |

The runtime resolves the macros from `user-dirs.dirs`, using the parser that
already finds Documents (`src/codegen/builtins/os/gen_user_dirs.rs`), extended
to the other four keys.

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
   finds `${APPDIR}/usr/share/<name>/profile.firejail` with no special case.
   The same holds when the AppDir is run directly.
2. **Read and parse it.** Resolve the macros: `${HOME}` the way
   `os::userHomePath` does; `${DOCUMENTS}` `${DOWNLOADS}` `${PICTURES}`
   `${MUSIC}` `${VIDEOS}` from `user-dirs.dirs`; `${RUNUSER}` from
   `XDG_RUNTIME_DIR`, else `/run/user/<uid>`; `${APPDIR}` from `APPDIR`, else the
   directory two levels above the executable.
3. **`prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)`.** Landlock's `restrict_self`
   and an unprivileged seccomp filter both require it.
4. **Landlock** (below).
5. **seccomp** (below), installed after Landlock so the filter doesn't need to
   allow the Landlock calls.
6. Continue with the normal startup.

### Landlock

There are no libc wrappers, so the calls go through libc `syscall(2)`:
`landlock_create_ruleset` 444, `landlock_add_rule` 445, `landlock_restrict_self`
446. The numbers are the same on x86_64, aarch64 and riscv64.

* **Probe first.** `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION)`
  returns the kernel's Landlock ABI version.
    - `ENOSYS`: the kernel has no Landlock.
    - `EOPNOTSUPP`: Landlock is built in but disabled at boot.
    - Both print the **loud warning** below and continue without a sandbox.
      seccomp is still installed: the app runs without file-system restriction,
      and the warning says so.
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
    - `read-only P`: read file, read directory, execute.
    - `whitelist P` (not also `read-only`): every file-system right except
      execute. Execute comes only from `read-only` lines, so nothing the app can
      write to (`/tmp`, `${HOME}` folders) can be run. Landlock combines rules, so
      `${APPDIR}` under `/tmp` keeps execute from its own `read-only` line.
    - Everything not listed is denied, the opposite of Firejail, where system
      directories are readable by default. That's why part 1 lists `/usr`,
      `/etc` and the rest explicitly.
* **Network (ABI 4 and up).**
    - `net none`: handle both TCP rights with no rules, which denies all TCP.
    - Client only: handle `BIND_TCP` with no rules, so connecting works and
      listening doesn't.
    - Server: don't handle either.
    - Landlock doesn't cover UDP. That is left to the seccomp `socket()` filter.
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
  `open_by_handle_at`, `vhangup`, plus `iopl` and `ioperm` on x86_64.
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
| `read-only <path>` | Landlock read + execute |
| `whitelist <path>` | Landlock read-write, no execute (read-only if also `read-only`) |
| `nonewprivs` | always applied anyway; accepted |
| `seccomp` | default syscall list |
| `seccomp.drop <syscalls>` | extra syscalls refused |
| `protocol <families>` | socket families allowed |
| `net none` | no TCP (Landlock) and no `inet`/`inet6` |
| `nosound` | `/dev/snd` is not granted (it isn't unless whitelisted); accepted |

Any other Firejail directive (`include`, `blacklist`, `private-*`, `caps.*`, …)
is accepted, ignored, and listed in one warning at startup, not the loud one.
`blacklist` in particular can't be expressed in Landlock, which only grants.

## The loud warning

Printed to stderr, at startup, before anything else the program prints. This
fails open: the app keeps running, unsandboxed, exactly as requested.

```
########################################################################
##  WARNING: <name> IS NOT SANDBOXED                                  ##
##  <reason>                                                          ##
##  The app is running with full access to your files and network.    ##
########################################################################
```

`<reason>` is one of:

* `profile.firejail could not be loaded: <path>: <errno text>`, when the file is
  missing or unreadable.
* `profile.firejail line <n> could not be parsed: <line>`, when it's malformed.
  Nothing from the file is applied.
* `this kernel has no Landlock (ENOSYS)`.
* `Landlock is disabled on this system (EOPNOTSUPP); enable it with the lsm= boot parameter`.
* `<call> failed: <errno text>` for any other failure while applying the profile.

If Landlock was applied but seccomp then fails, or the other way round, the
banner says `IS ONLY PARTLY SANDBOXED` and names the part that's missing.

A GUI app launched from the desktop has no terminal, so stderr goes to the
session journal. The warning is printed before GTK starts, so it can't be shown
in the window.

## Post-compile messages (Linux)

Same queue and the same rules as `planning/app.md`: display text only, no codes,
printed last, never stops the build.

* The project supplies its own `profile.firejail`, so the generated one wasn't written.

## project.json

No new keys. Linux uses the shared `version`, `bundleId` (unchanged: Linux keeps
`gtk_app_id`), and `grants`. A `linux` object is reserved for future
Linux-only keys.

## Man pages

* `mfb man store`: add Linux. Explain the AppImage, `profile.firejail`, what
  `grants` does on Linux, and the not-sandboxed warning.
* `mfb man store linux`:
    - what the generated profile allows and why
    - supplying your own `profile.firejail` through `resources`
    - the directives the runtime reads, and that other Firejail directives are ignored
    - checking a kernel: Landlock needs Linux 5.13 or later and must be enabled
      (`cat /sys/kernel/security/lsm` should list `landlock`)
    - running the same profile under Firejail itself

## Spec topics to update (same change, Hard Completion Gate)

* `src/docs/spec/app/02_linux-runtime.md`: the sandbox step at the start of
  startup, the order of operations, and the warnings.
* `src/docs/spec/linker/07_linux-aarch64.md`, `08_linux-x86_64.md`,
  `09_linux-riscv64.md`: the new `prctl` and `syscall` imports.
* `src/docs/spec/tooling/01_project-manifest.md`: `grants` now has an effect on
  Linux; the reserved `linux` object.
* `src/docs/spec/stdlib/14_os.md`: in a sandboxed Linux app, `appDocumentsPath`,
  `appDataPath` and `appCachePath` are granted; other paths need `grants`.
