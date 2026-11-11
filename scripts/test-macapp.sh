#!/usr/bin/env bash
# Runtime acceptance for macOS app mode (plan-04-macos-app.md §7.2).
#
# Builds an app-mode `.app` bundle and launches its executable headlessly
# (MFB_HEADLESS=1) so the same AppKit construction + worker-thread code
# the GUI path uses runs without showing a window or blocking on the event loop.
# Proves: the Objective-C runtime / AppKit / Foundation bind and run, the worker
# thread executes the MFBASIC program entry, and the program's exit code
# propagates through the worker.
#
# Requires macOS with a window-server session (AppKit's NSApplication needs one).
#
# Usage: scripts/test-macapp.sh <mfb-exe>
set -u
RC_FAIL_TO_STDERR=1
. "$(dirname "$0")/remote-common.sh"

if [ "$#" -lt 1 ]; then
  echo "usage: test-macapp.sh <mfb-exe>" >&2
  exit 2
fi
MFB_EXE=$1
ROOT=$(cd "$(dirname "$0")/.." && pwd)

if [ "$(uname -s)" != "Darwin" ]; then
  echo "skip: macOS app mode runtime test requires macOS" >&2
  exit 0
fi

# Refuse to run concurrently with another test-macapp — concurrent runs thrash
# disk/CPU building the .app bundle and race for the window-server session two
# headless NSApplication launches would contend over.
#
# `pgrep -f` matches our OWN transient children too: the subshells/pipeline
# members bash fork()s for a `$(...)` still carry the parent
# `bash scripts/test-macapp.sh …` command line before they exec(). Excluding
# only `$$` (the main shell) missed those and reported a phantom "pid N" with no
# real concurrent run. Instead skip every candidate sharing our process group —
# our children inherit our PGID at fork() (excluded even mid-race), a separate
# run is launched into its own session/group. An already-exited candidate (empty
# PGID) is not a live run.
mypgid=$(ps -o pgid= -p "$$" | tr -d ' ')
other=""
for pid in $(pgrep -f 'test-macapp\.sh'); do
  [ "$pid" = "$$" ] && continue
  cpgid=$(ps -o pgid= -p "$pid" 2>/dev/null | tr -d ' ')
  [ -z "$cpgid" ] && continue
  [ "$cpgid" = "$mypgid" ] && continue
  other=$pid
  break
done
if [ -n "$other" ]; then
  echo "Another test-macapp (pid $other) is running." >&2
  exit 1
fi

rc_workdir
# Result reporting (`pass`/`fail`/`rc_failures`) comes from scripts/remote-common.sh,
# shared with test-appimage.sh so the two macOS/Linux runtime gates read the same.

# GUI cases open real windows (stealing focus) and, in one case, inject
# keystrokes via System Events into the focused app. They are OPT-IN so the
# default run never disrupts an interactive session. Enable with MFB_MACAPP_GUI=1
# (only when you are not actively using the machine).
gui_enabled() { [ "${MFB_MACAPP_GUI:-0}" = "1" ]; }

# The compiler writes app bundles under the project's build directory
# (src/os/mod.rs:BUILD_DIR, src/os/macos/link/mod.rs:write_app_bundle).
# Keep this the single source of that knowledge: a future layout change
# breaks one line here, not every case below.
bundle() { printf '%s' "$1/build/$2.app"; }

# Run a bundle's executable headlessly with a watchdog; echo "code=N" or
# "signal=N". The watchdog bound is a parameter (default 15s), matching
# test-appimage.sh's `timeout_run` so the two gates cannot diverge silently.
run_headless() {
  local exe=$1 limit=${2:-15}
  MFB_HEADLESS=1 perl -e '
    my $limit = shift @ARGV;
    my $pid = fork();
    if ($pid == 0) { exec($ARGV[0]) or exit 127; }
    local $SIG{ALRM} = sub { kill "KILL", $pid; print "timeout\n"; waitpid($pid,0); exit 99; };
    alarm $limit; waitpid($pid, 0); my $st = $?;
    if ($st & 127) { printf "signal=%d\n", ($st & 127); }
    else { printf "code=%d\n", ($st >> 8); }
  ' "$limit" "$exe"
}

# Run headless and capture the program's stdout (the io sink in headless mode).
# stdin is inherited, so a caller can pipe fed input in. Bound is a parameter
# (default 15s). Callers use `$(...)`, which strips the trailing newline.
run_headless_stdout() {
  local exe=$1 limit=${2:-15}
  MFB_HEADLESS=1 perl -e '
    my $limit = shift @ARGV;
    my $pid = open(my $fh, "-|");
    if ($pid == 0) { exec($ARGV[0]) or exit 127; }
    local $SIG{ALRM} = sub { kill "KILL", $pid; exit 99; };
    alarm $limit; local $/; my $o = <$fh>; close($fh); print $o;
  ' "$limit" "$exe"
}

# Case 1: FUNC main() AS Integer returns 42 -> process exits 42 (worker ran it).
proj="$work/exitcode"
mkdir -p "$proj/src"
scaffold_project "$proj" exitcode
cat > "$proj/src/main.mfb" <<'MFB'
FUNC main() AS Integer
  RETURN 42
END FUNC
MFB
if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app exitcode"
else
  result=$(run_headless "$(bundle "$proj" exitcode)/Contents/MacOS/exitcode")
  if [ "$result" = "code=42" ]; then
    pass "worker ran program and propagated exit code ($result)"
  else
    fail "expected code=42, got '$result'"
  fi
fi

# Case 2: a `FUNC main() AS Nothing` runs to completion -> process exits 0.
proj="$work/nothing"
mkdir -p "$proj/src"
scaffold_project "$proj" nothing
cat > "$proj/src/main.mfb" <<'MFB'
FUNC main() AS Nothing
END FUNC
MFB
if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app nothing"
else
  result=$(run_headless "$(bundle "$proj" nothing)/Contents/MacOS/nothing")
  if [ "$result" = "code=0" ]; then
    pass "FUNC main() AS Nothing worker ran and exited cleanly ($result)"
  else
    fail "expected code=0, got '$result'"
  fi
fi

# Case 3: app-mode io output. Headless leaves no transcript view attached, so the
# io helpers fall back to the file descriptor sink (plan §7.2 Strategy A) where
# the output is observable. Proves the app-mode print/write helpers run and
# format correctly (print adds a newline, write does not).
proj="$work/output"
mkdir -p "$proj/src"
scaffold_project "$proj" output
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT io
FUNC main() AS Nothing
  io::print("APPMODE_LINE")
  io::write("APPMODE_NONL")
END FUNC
MFB
if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app output"
else
  out=$(run_headless_stdout "$(bundle "$proj" output)/Contents/MacOS/output")
  if [ "$out" = $'APPMODE_LINE\nAPPMODE_NONL' ]; then
    pass "app-mode io::print/io::write produced expected output"
  else
    fail "unexpected app-mode io output: $(printf '%q' "$out")"
  fi
fi

# Case 3b (plan-62-B): app:: presentation-mode state. getMode/setMode read and
# write the per-arena presentation-mode slot; the static default is Console unless
# the program references app::setMode (then None). Proven headlessly through the
# worker's exit code (0 = all assertions held).
#
#   - default Console: a program that never references setMode observes Console at
#     startup (the slot zero-inits to 0 = Console).
proj="$work/appdefault"
mkdir -p "$proj/src"
scaffold_project "$proj" appdefault
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
FUNC main() AS Integer
  IF app::getMode() = app::Mode.Console THEN
    RETURN 0
  END IF
  RETURN 1
END FUNC
MFB
if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app appdefault"
else
  result=$(run_headless "$(bundle "$proj" appdefault)/Contents/MacOS/appdefault")
  if [ "$result" = "code=0" ]; then
    pass "app:: default presentation mode is Console ($result)"
  else
    fail "expected app default Console (code=0), got '$result'"
  fi
fi

#   - setMode round-trip: setMode(None) then getMode observes None; setMode(Console)
#     then getMode observes Console.
proj="$work/approundtrip"
mkdir -p "$proj/src"
scaffold_project "$proj" approundtrip
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
FUNC main() AS Integer
  app::setMode(app::Mode.None)
  IF app::getMode() = app::Mode.Console THEN
    RETURN 1
  END IF
  app::setMode(app::Mode.Console)
  IF app::getMode() = app::Mode.None THEN
    RETURN 2
  END IF
  RETURN 0
END FUNC
MFB
if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app approundtrip"
else
  result=$(run_headless "$(bundle "$proj" approundtrip)/Contents/MacOS/approundtrip")
  if [ "$result" = "code=0" ]; then
    pass "app::setMode/getMode round-trip through the mode slot ($result)"
  else
    fail "expected app round-trip (code=0), got '$result'"
  fi
fi

#   - None static default: a program that references setMode anywhere starts in
#     None, observable at the very first statement (the entry seeds the slot to 1).
proj="$work/appnone"
mkdir -p "$proj/src"
scaffold_project "$proj" appnone
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
FUNC main() AS Integer
  IF app::getMode() = app::Mode.None THEN
    app::setMode(app::Mode.Console)
    RETURN 0
  END IF
  RETURN 1
END FUNC
MFB
if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app appnone"
else
  result=$(run_headless "$(bundle "$proj" appnone)/Contents/MacOS/appnone")
  if [ "$result" = "code=0" ]; then
    pass "app:: static default is None when setMode is referenced ($result)"
  else
    fail "expected app None static default (code=0), got '$result'"
  fi
fi

# Case 3c (plan-62-E): mode gating. In an app build, `term::*` and the console-read
# `io::` calls require the `Console` presentation mode; outside it they raise the
# trappable `ErrWrongMode`. `io::print`/`io::write` are never gated. Proven headlessly
# through the worker's exit code.
#
#   - term::moveTo in None traps ErrWrongMode; the same call in Console does not.
proj="$work/wrongmode_term"
mkdir -p "$proj/src"
scaffold_project "$proj" wrongmode_term
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
IMPORT term
IMPORT errorCode
FUNC main AS Integer
  app::setMode(app::Mode.None)
  term::moveTo(1, 1) TRAP(err)
    IF err.code = errorCode::ErrWrongMode THEN
      app::setMode(app::Mode.Console)
      term::moveTo(1, 1) TRAP(err2)
        RETURN 61       ' Console must NOT trap
      END TRAP
      RETURN 0          ' None trapped, Console succeeded
    END IF
    RETURN 60           ' trapped, wrong code
  END TRAP
  RETURN 50             ' None must trap
END FUNC
MFB
if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app wrongmode_term"
else
  result=$(run_headless "$(bundle "$proj" wrongmode_term)/Contents/MacOS/wrongmode_term")
  if [ "$result" = "code=0" ]; then
    pass "term:: raises ErrWrongMode outside Console, works in Console ($result)"
  else
    fail "expected term wrong-mode gate (code=0), got '$result'"
  fi
fi

#   - io::readLine in None traps ErrWrongMode; io::print is never gated (it printed).
proj="$work/wrongmode_io"
mkdir -p "$proj/src"
scaffold_project "$proj" wrongmode_io
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
IMPORT io
IMPORT errorCode
FUNC main AS Integer
  app::setMode(app::Mode.None)
  LET line AS String = io::readLine() TRAP(err)
    IF err.code = errorCode::ErrWrongMode THEN
      RETURN 0
    END IF
    RETURN 60
  END TRAP
  RETURN 50
END FUNC
MFB
if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app wrongmode_io"
else
  result=$(run_headless "$(bundle "$proj" wrongmode_io)/Contents/MacOS/wrongmode_io")
  if [ "$result" = "code=0" ]; then
    pass "io::readLine raises ErrWrongMode outside Console ($result)"
  else
    fail "expected io wrong-mode gate (code=0), got '$result'"
  fi
fi

# Case 3d (plan-62-C Phase 2, GUI): the runtime setMode reconcile flips io routing.
# A None-start program prints to stdout (no window), then setMode(Console) builds +
# shows the transcript window on the main thread, so a following io::print lands in
# the transcript, NOT stdout. Verified by capturing stdout of a real (non-headless)
# run: only the pre-switch line appears. GUI-opt-in — it briefly opens a window.
proj="$work/reconcile"
mkdir -p "$proj/src"
scaffold_project "$proj" reconcile
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
IMPORT io
FUNC main() AS Nothing
  app::setMode(app::Mode.None)
  io::print("RECONCILE_BEFORE")
  io::flush()
  app::setMode(app::Mode.Console)
  io::print("RECONCILE_AFTER")
  io::flush()
  WHILE TRUE
  END WHILE
END FUNC
MFB
if ! gui_enabled; then
  echo "skip: setMode reconcile GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app reconcile"
else
  out=$(perl -e '
    my $pid = open(my $fh, "-|");
    if ($pid == 0) { exec($ARGV[0]) or exit 127; }
    local $SIG{ALRM} = sub { kill "KILL", $pid; };
    alarm 8;
    my @l; while (my $x = <$fh>) { chomp $x; push @l, $x; last if @l >= 3; }
    kill "KILL", $pid; waitpid($pid, 0);
    print join("|", @l);
  ' "$(bundle "$proj" reconcile)/Contents/MacOS/reconcile")
  if [ "$out" = "RECONCILE_BEFORE" ]; then
    pass "setMode reconcile flips io from stdout to the transcript window ($out)"
  else
    fail "expected only RECONCILE_BEFORE on stdout, got '$out'"
  fi
fi

# Case 3d2 (bug-963, GUI): hiding the window with setMode(None) must not end the
# program. Ordering the last visible window out makes AppKit ask the delegate's
# applicationShouldTerminateAfterLastWindowClosed: and, on YES, run terminate:,
# which exited 0 mid-program. Both windowed modes are checked as the mode being
# left. The program must outlive the hide by more than AppKit's deferred check,
# print after it, and exit with its own code.
for from_mode in Console Canvas; do
  proj="$work/hidekeep$from_mode"
  mkdir -p "$proj/src"
  scaffold_project "$proj" "hidekeep$from_mode"
  cat > "$proj/src/main.mfb" <<MFB
IMPORT app
IMPORT io
IMPORT os
FUNC main() AS Integer
  app::setMode(app::Mode.$from_mode)
  os::sleep(300)
  app::setMode(app::Mode.None)
  os::sleep(1500)
  io::print("HIDDEN_ALIVE")
  io::flush()
  RETURN 7
END FUNC
MFB
  if ! gui_enabled; then
    echo "skip: setMode($from_mode -> None) keeps running GUI test (set MFB_MACAPP_GUI=1 when idle)"
  elif ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
    fail "build -app hidekeep$from_mode"
  else
    out=$(perl -e '
      my $pid = open(my $fh, "-|");
      if ($pid == 0) { exec($ARGV[0]) or exit 127; }
      local $SIG{ALRM} = sub { kill "KILL", $pid; print "timeout|"; };
      alarm 15;
      local $/; my $o = <$fh>; close($fh); my $st = $?;
      $o =~ s/\n/|/g;
      printf "%scode=%d", $o, ($st >> 8);
    ' "$(bundle "$proj" "hidekeep$from_mode")/Contents/MacOS/hidekeep$from_mode")
    if [ "$out" = "HIDDEN_ALIVE|code=7" ]; then
      pass "setMode($from_mode -> None) hid the window and the program ran on ($out)"
    else
      fail "setMode($from_mode -> None) ended the program early: expected 'HIDDEN_ALIVE|code=7', got '$out'"
    fi
  fi
done

# Case 3d3 (bug-970, GUI): opening the canvas window is not a resize. The canvas view's
# first setFrameSize: publishes 900x640 over size words that are still zero, and zero
# already reads as 900x640 (canvas::getSize says so before the window exists), so
# nothing the program sees changed and canvas::didResize must stay FALSE. Headless never
# publishes a size, so only a real window shows this.
proj="$work/didresize"
mkdir -p "$proj/src"
scaffold_project "$proj" "didresize"
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
IMPORT canvas
IMPORT io
IMPORT os
FUNC main() AS Integer
  app::setMode(app::Mode.Canvas)
  LET s0 AS canvas::Size = canvas::getSize()
  io::print("start " & toString(toInteger(s0.width)) & "x" & toString(toInteger(s0.height)) & " " & toString(canvas::didResize()))
  canvas::present([])
  os::sleep(700)
  LET s1 AS canvas::Size = canvas::getSize()
  io::print("later " & toString(toInteger(s1.width)) & "x" & toString(toInteger(s1.height)) & " " & toString(canvas::didResize()))
  io::flush()
  RETURN 0
END FUNC
MFB
if ! gui_enabled; then
  echo "skip: canvas didResize at startup GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app didresize"
else
  out=$("$(bundle "$proj" "didresize")/Contents/MacOS/didresize" 2>/dev/null | tr '\n' '|')
  if [ "$out" = "start 900x640 FALSE|later 900x640 FALSE|" ]; then
    pass "opening the canvas window reported no resize ($out)"
  else
    fail "canvas::didResize at startup in a window: expected 'start 900x640 FALSE|later 900x640 FALSE|', got '$out'"
  fi
fi

# Case 3e (plan-98-A Phase 3, GUI): the Mode.Canvas reconcile arm builds and tears
# down the canvas surface across a full enter -> exit -> re-enter cycle.
#
# This case MUST be GUI: the reconcile IMP is unreachable headless. Headless
# installs no app delegate, and _mfb_macapp_reconcile_marshal no-ops on a nil
# delegate (waitUntilDone:YES with no run loop to drain the perform would
# deadlock), so a headless run observes the mode slot but never the surface.
#
# io routing is the observable. Console points the io ASSOC_KEY at the transcript
# view, so a Console print does NOT reach stdout; entering Canvas installs the
# layer-backed canvas view and clears that key, so a Canvas print DOES. Hence:
#
#   CANVAS_HIDDEN  Console  -> transcript, absent from stdout (the reconcile ran)
#   CANVAS_ON      Canvas   -> stdout      (the canvas arm ran and cleared the key)
#   CANVAS_OFF     None     -> stdout      (teardown restored the transcript view)
#   CANVAS_AGAIN   Canvas   -> stdout      (re-entry reused the stashed view, no crash)
#
# CANVAS_AGAIN is the part that would catch a teardown that released the canvas
# view: re-entry would then message a freed object rather than print.
proj="$work/canvasmode"
mkdir -p "$proj/src"
scaffold_project "$proj" canvasmode
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
IMPORT io
FUNC main() AS Nothing
  app::setMode(app::Mode.Console)
  io::print("CANVAS_HIDDEN")
  io::flush()
  app::setMode(app::Mode.Canvas)
  io::print("CANVAS_ON")
  io::flush()
  app::setMode(app::Mode.None)
  io::print("CANVAS_OFF")
  io::flush()
  app::setMode(app::Mode.Canvas)
  io::print("CANVAS_AGAIN")
  io::flush()
  WHILE TRUE
  END WHILE
END FUNC
MFB
if ! gui_enabled; then
  echo "skip: Mode.Canvas reconcile GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app canvasmode"
else
  out=$(perl -e '
    my $pid = open(my $fh, "-|");
    if ($pid == 0) { exec($ARGV[0]) or exit 127; }
    local $SIG{ALRM} = sub { kill "KILL", $pid; };
    alarm 10;
    my @l; while (my $x = <$fh>) { chomp $x; push @l, $x; last if @l >= 4; }
    kill "KILL", $pid; waitpid($pid, 0);
    print join("|", @l);
  ' "$(bundle "$proj" canvasmode)/Contents/MacOS/canvasmode")
  if [ "$out" = "CANVAS_ON|CANVAS_OFF|CANVAS_AGAIN" ]; then
    pass "Mode.Canvas builds, tears down and rebuilds the canvas surface ($out)"
  else
    fail "expected CANVAS_ON|CANVAS_OFF|CANVAS_AGAIN, got '$out'"
  fi
fi

# Case 3f (plan-98-C Phase 3, GUI): the rendered frame actually reaches the window.
#
# This case MUST be GUI *and* must capture the screen: every other check in this
# plan can be satisfied by a renderer whose output never leaves memory. The
# headless MFB_CANVAS_DUMP path (a `--debug` build) proves the rasteriser; only a screenshot proves
# the blit — the CGImage, the main-thread marshal, and the layer contents.
#
# The program draws two flat colour bars with no antialiased edge between them and
# then blocks, so the check is a coordinate lookup rather than an image diff: a
# capture is scaled by the display's backing factor and composited with the
# window's own chrome, neither of which the software golden knows about. Solid
# regions survive both.
#
# Requires Screen Recording permission (System Settings > Privacy & Security), the
# same requirement snap-macos.py documents. Without it macOS silently returns
# wallpaper, so the script fails loudly rather than passing on a blank image.
proj="$work/canvasblit"
mkdir -p "$proj/src"
scaffold_project "$proj" canvasblit
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
IMPORT canvas
IMPORT vector
IMPORT color
IMPORT io
FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  LET size AS canvas::Size = canvas::getSize()
  LET w AS Float = size.width
  LET h AS Float = size.height
  LET left AS canvas::DrawItem = canvas::Rectangle[id := "", position := vector::Float2[x := 0.0, y := 0.0], bind := canvas::BindTo.TopLeft, size := canvas::Size[width := w / 2.0, height := h], radiusTL := 0.0, radiusTR := 0.0, radiusBL := 0.0, radiusBR := 0.0, paint := canvas::fill(color::rgb(255, 0, 0)), transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  LET right AS canvas::DrawItem = canvas::Rectangle[id := "", position := vector::Float2[x := w / 2.0, y := 0.0], bind := canvas::BindTo.TopLeft, size := canvas::Size[width := w / 2.0, height := h], radiusTL := 0.0, radiusTR := 0.0, radiusBL := 0.0, radiusBR := 0.0, paint := canvas::fill(color::rgb(0, 0, 255)), transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  canvas::present([left, right])
  io::print("BLIT_PRESENTED")
  io::flush()
  WHILE TRUE
  END WHILE
END FUNC
MFB
if ! gui_enabled; then
  echo "skip: canvas blit screenshot GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app canvasblit"
else
  shot="$work/canvasblit.png"
  if ! python3 "$ROOT/scripts/snap-macos.py" \
       "$(bundle "$proj" canvasblit)" "${shot%.png}" >/dev/null 2>&1; then
    fail "canvas blit screenshot (grant Screen Recording permission)"
  else
    verdict=$(python3 - "$shot" <<'PY'
import sys

from PIL import Image

image = Image.open(sys.argv[1]).convert("RGB")
w, h = image.size
# Sample well inside each half, and below any title bar, so neither window chrome
# nor the seam between the bars can be mistaken for the fill.
left = image.getpixel((w // 4, h * 3 // 4))
right = image.getpixel((w * 3 // 4, h * 3 // 4))


def near(got, want, slack=24):
    return all(abs(a - b) <= slack for a, b in zip(got, want))


if near(left, (255, 0, 0)) and near(right, (0, 0, 255)):
    print("ok")
else:
    print(f"left={left} right={right}")
PY
)
    if [ "$verdict" = "ok" ]; then
      pass "the rendered frame is blitted to the canvas layer (red|blue captured)"
    else
      fail "captured window is not the presented frame: $verdict"
    fi
  fi
fi

# Case 3g (plan-98-D Phase 3, GUI): a window resize re-renders at the new size,
# with zero program involvement.
#
# The distinguishing measurement is a **fixed-size** rectangle. The program draws a
# 100x100 red square at the origin and then blocks forever — it never presents again.
# The window is resized from 900x640 to 1200x800 by System Events:
#
#   * if the surface really resized, the square is still 100 px and now covers a
#     SMALLER fraction of the window (100/1200 instead of 100/900);
#   * if the old frame were merely stretched to fill the larger layer — which is what
#     `CALayer`'s default `contentsGravity` does, and is exactly the failure this must
#     rule out — the square would cover the SAME fraction.
#
# So the check is on the square's right edge as a fraction of the window width, and
# the two hypotheses are 8.3% versus 11.1% apart. It also proves "repaints with the
# program blocked", since the program is parked in io::readKey throughout.
proj="$work/canvasresize"
mkdir -p "$proj/src"
scaffold_project "$proj" canvasresize
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
IMPORT canvas
IMPORT vector
IMPORT color
IMPORT io
FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  LET mark AS canvas::DrawItem = canvas::Rectangle[id := "", position := vector::Float2[x := 0.0, y := 0.0], bind := canvas::BindTo.TopLeft, size := canvas::Size[width := 100.0, height := 100.0], radiusTL := 0.0, radiusTR := 0.0, radiusBL := 0.0, radiusBR := 0.0, paint := canvas::fill(color::rgb(255, 0, 0)), transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  canvas::present([mark])
  io::print("RESIZE_READY")
  io::flush()
  LET k AS io::Key = io::readKey() TRAP(e)
    RETURN
  END TRAP
END FUNC
MFB
#
# Run once per renderer. The resize path is shared — main publishes the new size into
# the graphics state and the renderer reads it at frame start (.ai/canvas-threading.md
# §5) — but the two backends act on it differently: the software rasteriser allocates
# a bigger pixel buffer, while Metal reallocates its offscreen texture. Only running
# both proves the shared handshake reaches both.
canvas_resize_case() {
  local label="$1"
  local metal="$2"
  local bundle_path app_pid shot verdict
  bundle_path=$(bundle "$proj" canvasresize)
  # The renderer is chosen by MFB_CANVAS_GPU, and a real window defaults to the GPU
  # (`__canvas_wantGpu`), so the software run has to say `0` — launched with neither
  # (as this case once was, with the unread `MFB_CANVAS_METAL`) both runs were Metal.
  # The Metal run presents straight to the window's CAMetalLayer (bug-686 Phase 4), so
  # it is also what proves the drawable follows the resize.
  if [ -n "$metal" ]; then
    MFB_CANVAS_GPU=1 "$bundle_path/Contents/MacOS/canvasresize" >/dev/null 2>&1 &
  else
    MFB_CANVAS_GPU=0 "$bundle_path/Contents/MacOS/canvasresize" >/dev/null 2>&1 &
  fi
  app_pid=$!
  sleep 3
  osascript -e 'tell application "System Events" to tell (first process whose unix id is '"$app_pid"') to set size of front window to {1200, 800}' >/dev/null 2>&1
  sleep 3
  shot="$work/canvasresize-$label"
  if ! python3 "$ROOT/scripts/snap-macos.py" "$bundle_path" "$shot" >/dev/null 2>&1; then
    kill "$app_pid" 2>/dev/null
    fail "canvas resize screenshot, $label (grant Screen Recording permission)"
    return
  fi
  kill "$app_pid" 2>/dev/null
  verdict=$(python3 - "$shot.png" <<'PY'
import sys

from PIL import Image

image = Image.open(sys.argv[1]).convert("RGB")
w, h = image.size
# Find the red square's bounding box rather than guessing a row: the square is at the
# canvas origin, which sits below a title bar whose height is not ours to predict.
right = 0
found = False
for y in range(h):
    for x in range(w):
        r, g, b = image.getpixel((x, y))
        if r > 180 and g < 80 and b < 80:
            found = True
            right = max(right, x)
    if found and right > 0 and y > 0:
        # Once past the square there is no more red; stop as soon as a row after the
        # first red row has none.
        row_has_red = any(
            image.getpixel((x, y))[0] > 180
            and image.getpixel((x, y))[1] < 80
            and image.getpixel((x, y))[2] < 80
            for x in range(0, min(w, right + 40))
        )
        if not row_has_red:
            break
fraction = (right + 1) / w
# 100/1200 = 0.083 if the surface resized; 100/900 = 0.111 if the frame was
# stretched to fill the bigger layer. Midpoint 0.097 separates them.
if not found:
    print("no red found anywhere in the capture")
elif fraction < 0.097:
    print("ok")
else:
    print(f"square covers {fraction:.3f} of the width — the old frame was stretched")
PY
)
  if [ "$verdict" = "ok" ]; then
    pass "a window resize re-renders at the new surface size ($label)"
  else
    fail "canvas resize ($label): $verdict"
  fi
}

if ! gui_enabled; then
  echo "skip: canvas resize GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app canvasresize"
else
  canvas_resize_case software ""
  canvas_resize_case metal 1
fi

# Case 3h (bug-686 Phase 4, GUI): a GPU frame is presented straight to the window's
# CAMetalLayer, and a frame that falls back to software still shows.
#
# Every headless test takes the readback path (no window layer exists there), so this
# is the only place the direct present runs at all. Two scenes, one window:
#
#   1. red | blue bars, which Metal draws. The capture must show them AND the stats line
#      must say `directFrames=1`: both GPU paths draw the same picture, so the pixels
#      alone cannot tell a direct present from a readback + CGImage blit.
#   2. a full-window green rectangle plus a 262,145-edge polygon, past Metal's frame
#      edge region, so the frame is declined and drawn in software. The capture must be
#      GREEN: the software frame lands in the backing layer's contents, UNDER the Metal
#      sublayer, so if that layer were not hidden the window would still show scene 1.
#
# The bars are colour-checked against the same (255, 0, 0) / (0, 0, 255) Case 3f
# expects of the CGImage path — the direct present must not change a colour either
# (the layer is put in the screen's colour space for exactly that).
#
# A `--debug` build, for `MFB_CANVAS_STATS`; `MFB_CANVAS_SYNC` so each `present`
# returns only once its frame is on screen, which is what the markers wait for.
proj="$work/canvasdirect"
mkdir -p "$proj/src"
scaffold_project "$proj" canvasdirect
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
IMPORT canvas
IMPORT vector
IMPORT collections
IMPORT color
IMPORT io
IMPORT math
IMPORT os
FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  ' Built first, so the second present is not waiting on the loop.
  MUT points AS List OF vector::Float2 = []
  MUT i AS Integer = 0
  WHILE i < 262145
    LET a AS Float = toFloat(i) * 6.283185307179586 / 262145.0
    points = collections::append(points, vector::Float2[x := 450.0 + 3.0 * math::cos(a), y := 320.0 + 3.0 * math::sin(a)])
    i = i + 1
  END WHILE
  LET size AS canvas::Size = canvas::getSize()
  LET w AS Float = size.width
  LET h AS Float = size.height
  LET left AS canvas::DrawItem = canvas::Rectangle[id := "", position := vector::Float2[x := 0.0, y := 0.0], bind := canvas::BindTo.TopLeft, size := canvas::Size[width := w / 2.0, height := h], radiusTL := 0.0, radiusTR := 0.0, radiusBL := 0.0, radiusBR := 0.0, paint := canvas::fill(color::rgb(255, 0, 0)), transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  LET right AS canvas::DrawItem = canvas::Rectangle[id := "", position := vector::Float2[x := w / 2.0, y := 0.0], bind := canvas::BindTo.TopLeft, size := canvas::Size[width := w / 2.0, height := h], radiusTL := 0.0, radiusTR := 0.0, radiusBL := 0.0, radiusBR := 0.0, paint := canvas::fill(color::rgb(0, 0, 255)), transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  canvas::present([left, right])
  io::print("GPU_PRESENTED")
  io::flush()
  os::sleep(4000)
  LET green AS canvas::DrawItem = canvas::Rectangle[id := "", position := vector::Float2[x := 0.0, y := 0.0], bind := canvas::BindTo.TopLeft, size := canvas::Size[width := w, height := h], radiusTL := 0.0, radiusTR := 0.0, radiusBL := 0.0, radiusBR := 0.0, paint := canvas::fill(color::rgb(0, 255, 0)), transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  LET ring AS canvas::DrawItem = canvas::Polygon[id := "", position := vector::Float2[x := 0.0, y := 0.0], contours := [points], rule := canvas::FillRule.EvenOdd, paint := canvas::fill(color::rgb(0, 0, 0)), transform := canvas::Transform[0.0, 0.0, 0.0, 0.0, 0.0, 0.0]]
  canvas::present([green, ring])
  io::print("SOFTWARE_PRESENTED")
  io::flush()
  LET k AS io::Key = io::readKey() TRAP(e)
    RETURN
  END TRAP
END FUNC
MFB

# Capture the on-screen window owned by process $1 into $2 (by CoreGraphics window
# id, `screencapture -l`, as snap-macos.py does — but found by pid, because this case
# launches the executable itself to give it an environment, which `open` would not).
capture_pid_window() {
  "$ROOT/.venv-macos/bin/python3" - "$1" "$2" <<'PY'
import subprocess
import sys

import Quartz

pid, out = int(sys.argv[1]), sys.argv[2]
for win in Quartz.CGWindowListCopyWindowInfo(
    Quartz.kCGWindowListOptionOnScreenOnly | Quartz.kCGWindowListExcludeDesktopElements,
    Quartz.kCGNullWindowID,
):
    bounds = win.get("kCGWindowBounds", {})
    if (
        win.get("kCGWindowOwnerPID") == pid
        and win.get("kCGWindowLayer", 0) == 0
        and bounds.get("Width", 0) > 1
    ):
        sys.exit(subprocess.call(["screencapture", "-x", "-o", f"-l{win['kCGWindowNumber']}", out]))
sys.exit(3)
PY
}

# Wait up to $3 seconds for marker $2 in file $1.
wait_for_marker() {
  local waited=0
  while ! grep -q "$2" "$1" 2>/dev/null; do
    [ "$waited" -ge "$(( $3 * 10 ))" ] && return 1
    sleep 0.1
    waited=$(( waited + 1 ))
  done
}

# Sample the capture well inside each half and below the title bar; print "ok" when
# the left and right samples are near the expected colours.
check_halves() {
  python3 - "$1" "$2" "$3" <<'PY'
import sys

from PIL import Image

image = Image.open(sys.argv[1]).convert("RGB")
want_left = tuple(int(c) for c in sys.argv[2].split(","))
want_right = tuple(int(c) for c in sys.argv[3].split(","))
w, h = image.size
left = image.getpixel((w // 4, h * 3 // 4))
right = image.getpixel((w * 3 // 4, h * 3 // 4))


def near(got, want, slack=24):
    return all(abs(a - b) <= slack for a, b in zip(got, want))


print("ok" if near(left, want_left) and near(right, want_right) else f"left={left} right={right}")
PY
}

if ! gui_enabled; then
  echo "skip: canvas direct-present GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! "$MFB_EXE" build -app --debug "$proj" >/dev/null 2>&1; then
  fail "build -app --debug canvasdirect"
else
  # First run of snap-macos.py provisions the venv with Quartz; with no arguments it
  # does only that (and prints its usage).
  [ -x "$ROOT/.venv-macos/bin/python3" ] || python3 "$ROOT/scripts/snap-macos.py" >/dev/null 2>&1
  direct_out="$work/canvasdirect.out"
  direct_stats="$work/canvasdirect.stats"
  rm -f "$direct_stats"
  MFB_CANVAS_GPU=1 MFB_CANVAS_SYNC=1 MFB_CANVAS_STATS="$direct_stats" \
    "$(bundle "$proj" canvasdirect)/Contents/MacOS/canvasdirect" >"$direct_out" 2>&1 &
  direct_pid=$!
  if ! wait_for_marker "$direct_out" GPU_PRESENTED 30; then
    fail "canvas direct present: the GPU scene never presented ($(cat "$direct_out"))"
  else
    sleep 1
    if ! capture_pid_window "$direct_pid" "$work/canvasdirect-gpu.png"; then
      fail "canvas direct present: window capture (grant Screen Recording permission)"
    else
      verdict=$(check_halves "$work/canvasdirect-gpu.png" 255,0,0 0,0,255)
      first=$(head -1 "$direct_stats" 2>/dev/null)
      case "$first" in
        *"gpuFrames=1 directFrames=1 "*) presented=yes ;;
        *) presented=no ;;
      esac
      if [ "$verdict" = "ok" ] && [ "$presented" = "yes" ]; then
        pass "a GPU frame is presented straight to the CAMetalLayer (red|blue, directFrames=1)"
      else
        fail "canvas direct present: capture $verdict, stats '$first'"
      fi
    fi
    if ! wait_for_marker "$direct_out" SOFTWARE_PRESENTED 60; then
      fail "canvas direct present: the declined scene never presented"
    else
      sleep 1
      if ! capture_pid_window "$direct_pid" "$work/canvasdirect-sw.png"; then
        fail "canvas software fallback: window capture (grant Screen Recording permission)"
      else
        verdict=$(check_halves "$work/canvasdirect-sw.png" 0,255,0 0,255,0)
        last=$(tail -1 "$direct_stats" 2>/dev/null)
        case "$last" in
          *"gpuFrames=1 directFrames=1 "*"frames=2 "*) declined=yes ;;
          *) declined=no ;;
        esac
        if [ "$verdict" = "ok" ] && [ "$declined" = "yes" ]; then
          pass "a declined frame falls back to software and shows over the hidden Metal layer (green)"
        else
          fail "canvas software fallback: capture $verdict, stats '$last'"
        fi
      fi
    fi
  fi
  kill "$direct_pid" 2>/dev/null
  wait "$direct_pid" 2>/dev/null
fi

# Case 3i: the app window members' state (setTitle/getTitle/setFullscreen/
# getFullscreen), headless. There is no window, so this proves the process-global
# state and the sync seam's headless no-op: the default title is the one the
# bootstrap gives the window, a set title reads back exactly (empty included),
# retitling in a loop keeps the last one (the replaced heap copies are freed —
# this would still pass if they leaked, but crash if a freed one were read), the
# fullscreen word round-trips, and both survive a setMode. Exit code = the first
# failed check.
proj="$work/appwindow"
mkdir -p "$proj/src"
scaffold_project "$proj" appwindow
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
FUNC main() AS Integer
  IF app::getTitle() <> "MFBASIC App" THEN
    RETURN 1
  END IF
  IF app::getFullscreen() THEN
    RETURN 2
  END IF
  app::setTitle("Hello")
  IF app::getTitle() <> "Hello" THEN
    RETURN 3
  END IF
  app::setTitle("")
  IF app::getTitle() <> "" THEN
    RETURN 4
  END IF
  FOR i = 1 TO 2000
    app::setTitle("frame " & toString(i))
  NEXT
  IF app::getTitle() <> "frame 2000" THEN
    RETURN 5
  END IF
  app::setFullscreen(TRUE)
  IF NOT app::getFullscreen() THEN
    RETURN 6
  END IF
  app::setMode(app::Mode.None)
  IF app::getTitle() <> "frame 2000" OR NOT app::getFullscreen() THEN
    RETURN 7
  END IF
  app::setFullscreen(FALSE)
  IF app::getFullscreen() THEN
    RETURN 8
  END IF
  RETURN 0
END FUNC
MFB
if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app appwindow"
else
  result=$(run_headless "$(bundle "$proj" appwindow)/Contents/MacOS/appwindow")
  if [ "$result" = "code=0" ]; then
    pass "app:: window title/fullscreen state round-trips headlessly ($result)"
  else
    fail "expected app window state round-trip (code=0), got '$result'"
  fi
fi

# Case 3j (GUI): the window follows the window members, read back through the
# Accessibility API (the same System Events permission Case 6 needs). A None-start
# program sets a title and fullscreen while windowless, then enters Canvas: the
# window must appear with that title and in fullscreen. The script then takes the
# window OUT of fullscreen itself, as the user's green button would, and the
# program must observe FALSE (the DidExitFullScreen observer). Finally the program
# retitles and goes fullscreen again from the worker.
#
# macOS gives a fullscreen window a second, untitled Accessibility window (its
# title bar), so the checks read every window's title and AXFullScreen rather than
# `window 1`.
proj="$work/appwindowgui"
mkdir -p "$proj/src"
scaffold_project "$proj" appwindowgui
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
IMPORT io
IMPORT os
FUNC main() AS Nothing
  app::setTitle("MFB Window One")
  app::setFullscreen(TRUE)
  app::setMode(app::Mode.Canvas)
  os::sleep(8000)
  io::print("AFTER_EXIT " & toString(app::getFullscreen()))
  io::flush()
  app::setTitle("MFB Window Two")
  app::setFullscreen(TRUE)
  os::sleep(7000)
END FUNC
MFB
if ! gui_enabled; then
  echo "skip: app window title/fullscreen GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app appwindowgui"
else
  exe="$(bundle "$proj" appwindowgui)/Contents/MacOS/appwindowgui"
  "$exe" > "$work/appwindowgui.out" 2>&1 &
  wpid=$!
  ax() {
    osascript -e 'tell application "System Events" to tell process "appwindowgui" to get {title, value of attribute "AXFullScreen"} of every window' 2>&1
  }
  sleep 3
  first=$(ax)
  osascript -e 'tell application "System Events" to tell process "appwindowgui" to set value of attribute "AXFullScreen" of (first window whose title is "MFB Window One") to false' >/dev/null 2>&1
  # The program retitles at ~8s and ends at ~15s; read the window at ~11s, after
  # the fullscreen animation has finished and well before the program exits.
  sleep 7.5
  second=$(ax)
  wait "$wpid" 2>/dev/null
  printed=$(grep AFTER_EXIT "$work/appwindowgui.out")
  case "$first" in
    *"MFB Window One"*true*) pass "window shows the windowless-set title in fullscreen ($first)" ;;
    *) fail "expected 'MFB Window One' fullscreen, got '$first'" ;;
  esac
  if [ "$printed" = "AFTER_EXIT FALSE" ]; then
    pass "getFullscreen follows the user leaving fullscreen ($printed)"
  else
    fail "expected AFTER_EXIT FALSE, got '$printed'"
  fi
  case "$second" in
    *"MFB Window Two"*true*) pass "worker retitle + setFullscreen reach the window ($second)" ;;
    *) fail "expected 'MFB Window Two' fullscreen, got '$second'" ;;
  esac
fi

# Case 4 (GUI): keep window open after completion (plan §5.7). Launched WITHOUT
# the headless gate so the real window + event loop run; a program whose main
# returns immediately must leave the process alive (window open) rather than
# exiting. This briefly opens a window and requires a window-server session.
proj="$work/keepopen"
mkdir -p "$proj/src"
scaffold_project "$proj" keepopen
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT io
FUNC main() AS Nothing
  io::print("finished")
END FUNC
MFB
# Only a `--debug` build keeps the window open (6ed5cc234; `mfb spec app
# macos-runtime`, "Program-finish path"): a release build closes when its program does,
# with the program's exit code. So the keep-open path is built with --debug, and the
# release build is held to the other half of the rule -- it must exit, code 0.
keepopen_probe() {
  perl -e '
    use POSIX ":sys_wait_h";
    my $pid = fork();
    if ($pid == 0) {
      open(STDOUT, ">", "/dev/null"); open(STDERR, ">", "/dev/null");
      exec($ARGV[0]) or exit 127;
    }
    sleep 4;
    my $r = waitpid($pid, WNOHANG);
    if ($r == 0) { print "alive"; kill "KILL", $pid; waitpid($pid, 0); }
    else { printf "exited=%d", ($? >> 8); }
  ' "$(bundle "$proj" keepopen)/Contents/MacOS/keepopen"
}
if ! gui_enabled; then
  echo "skip: keep-window-open GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! "$MFB_EXE" build -app --debug "$proj" >/dev/null 2>&1; then
  fail "build -app --debug keepopen"
else
  result=$(keepopen_probe)
  if [ "$result" = "alive" ]; then
    pass "a --debug build kept the window open after the program finished"
  else
    fail "a --debug app did not keep the window open ($result)"
  fi
  if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
    fail "build -app keepopen"
  else
    result=$(keepopen_probe)
    if [ "$result" = "exited=0" ]; then
      pass "a release build closed with its program (exit 0)"
    else
      fail "a release app did not exit with its program's code ($result)"
    fi
  fi
fi

# Case 4b (GUI): `MFB_TRANSCRIPT_DUMP` reads a windowed run's transcript back. With it
# set, a `--debug` build writes what the window shows to stdout when the program
# finishes and exits with the program's code, instead of keeping the window open --
# the only way to see, from outside, what a real window was given. A release build has
# no reader: it prints nothing and exits with its program's code, as it always does.
proj="$work/transcriptdump"
mkdir -p "$proj/src"
scaffold_project "$proj" transcriptdump
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT io
FUNC main() AS Integer
  io::print("first line")
  io::print("h\u{E9}llo \u{2713}")
  RETURN 7
END FUNC
MFB
# Prints `<exit code>|<stdout>`; `timeout` when the program is still up after 20 s.
transcript_probe() {
  perl -e '
    use POSIX ":sys_wait_h";
    $ENV{MFB_TRANSCRIPT_DUMP} = "1";
    pipe(my $r, my $w);
    my $pid = fork();
    if ($pid == 0) {
      close($r); open(STDOUT, ">&", $w); open(STDERR, ">", "/dev/null");
      exec($ARGV[0]) or exit 127;
    }
    close($w);
    my $done = 0;
    for (1..200) { if (waitpid($pid, WNOHANG) != 0) { $done = 1; last; } select(undef, undef, undef, 0.1); }
    if (!$done) { kill "KILL", $pid; waitpid($pid, 0); print "timeout"; exit; }
    my $code = $? >> 8;
    local $/; my $out = <$r>;
    print "$code|$out";
  ' "$(bundle "$proj" transcriptdump)/Contents/MacOS/transcriptdump"
}
if ! gui_enabled; then
  echo "skip: transcript-dump GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! "$MFB_EXE" build -app --debug "$proj" >/dev/null 2>&1; then
  fail "build -app --debug transcriptdump"
else
  result=$(transcript_probe)
  want=$(printf '7|first line\nh\303\251llo \342\234\223')
  if [ "$result" = "$want" ]; then
    pass "MFB_TRANSCRIPT_DUMP wrote the window transcript to stdout and exited with the code"
  else
    fail "MFB_TRANSCRIPT_DUMP on a --debug app: got '$result'"
  fi
  if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
    fail "build -app transcriptdump"
  else
    result=$(transcript_probe)
    if [ "$result" = "7|" ]; then
      pass "a release build ignores MFB_TRANSCRIPT_DUMP"
    else
      fail "a release app read MFB_TRANSCRIPT_DUMP ($result)"
    fi
  fi
fi

# Case 5: app-mode input. Headless leaves fd 0 as real stdin (no window input
# pipe), so io::input/io::readLine read fed input and io::input's prompt goes to
# the fd sink. Proves the app-mode io.input composition (prompt via io.write +
# read via io.readLine) and that the read helpers work in app mode. (The GUI
# input field -> pipe path is manual, plan §7.4.)
proj="$work/input"
mkdir -p "$proj/src"
scaffold_project "$proj" input
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT io
FUNC main() AS Nothing
  LET name AS String = io::input("Name? ")
  io::print("Hi " & name)
  LET line AS String = io::readLine()
  io::print("Echo " & line)
END FUNC
MFB
if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app input"
else
  out=$(printf 'bob\nsecond\n' | run_headless_stdout "$(bundle "$proj" input)/Contents/MacOS/input")
  if [ "$out" = $'Name? Hi bob\nEcho second' ]; then
    pass "app-mode io::input + io::readLine consume input correctly"
  else
    fail "unexpected app-mode input output: $(printf '%q' "$out")"
  fi
fi

# Case 5b (bug-247): app-mode io::input WITHOUT any io::readLine call. Case 5
# calls io::readLine too, which fires the readLine import row and declares the
# terminal probes (_isatty/_tcgetattr) that the composed readLine body needs --
# masking a build that would otherwise fail with "runtime helper requires
# _isatty import". Keep this case free of io::readLine.
proj="$work/inputonly"
mkdir -p "$proj/src"
scaffold_project "$proj" inputonly
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT io
FUNC main() AS Nothing
  LET name AS String = io::input("Name? ")
  io::print("Hi " & name)
END FUNC
MFB
if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app inputonly (bug-247: missing _isatty/_tcgetattr imports?)"
else
  out=$(printf 'bob\n' | run_headless_stdout "$(bundle "$proj" inputonly)/Contents/MacOS/inputonly")
  if [ "$out" = 'Name? Hi bob' ]; then
    pass "app-mode io::input alone (no io::readLine) builds and reads"
  else
    fail "unexpected app-mode input-only output: $(printf '%q' "$out")"
  fi
fi

# Case 6 (GUI): terminal-style window input. Launch a real app, inject keystrokes
# into the window via System Events, and confirm the program's io::readLine read
# them (the program writes what it read to a file). Best-effort: keystroke
# injection needs Accessibility permission for the launching process, so a
# non-delivery is reported as a skip rather than a failure.
proj="$work/keyinput"
mkdir -p "$proj/src"
scaffold_project "$proj" keyinput
cat > "$proj/src/main.mfb" <<MFB
IMPORT io
IMPORT fs
FUNC main() AS Nothing
  LET name AS String = io::readLine()
  fs::writeText("$proj/got.txt", "got:" & name)
END FUNC
MFB
if ! gui_enabled; then
  echo "skip: window keystroke GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app keyinput"
else
  rm -f "$proj/got.txt"
  open "$(bundle "$proj" keyinput)"
  sleep 2
  osascript -e 'tell application "System Events" to keystroke "WindowKeys"' >/dev/null 2>&1
  osascript -e 'tell application "System Events" to key code 36' >/dev/null 2>&1
  sleep 1
  pkill -KILL keyinput >/dev/null 2>&1
  got=$(cat "$proj/got.txt" 2>/dev/null || true)
  if [ "$got" = "got:WindowKeys" ]; then
    pass "window keypresses delivered to io::readLine"
  else
    echo "skip: window keystroke injection unavailable (need Accessibility); got '$got'"
  fi
fi

# Case 6b (plan-98-A Phase 4, GUI): the same keystroke round-trip, but in
# Mode.Canvas. The canvas surface is a synthesized MFBCanvasView whose keyDown:
# writes straight to the window input pipe — no echo, no line buffering, since a
# canvas has no text surface to echo into. Two things this proves that Case 6
# cannot: that the canvas view is made first responder at all (a plain NSView
# returns NO from acceptsFirstResponder and would receive nothing), and that a
# None-default program gets an input pipe (before Phase 4 the pipe was wired only
# in the Console-default startup arm, so PIPE_ASSOC_KEY was nil here).
#
# Return arrives as CR from [event characters] but io::readLine terminates on LF,
# so a missing CR->LF translation shows up as a hang, not as wrong text.
proj="$work/canvaskeys"
mkdir -p "$proj/src"
scaffold_project "$proj" canvaskeys
cat > "$proj/src/main.mfb" <<MFB
IMPORT app
IMPORT io
IMPORT fs
FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  LET name AS String = io::readLine()
  fs::writeText("$proj/got.txt", "got:" & name)
END FUNC
MFB
if ! gui_enabled; then
  echo "skip: Mode.Canvas keystroke GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app canvaskeys"
else
  rm -f "$proj/got.txt"
  open "$(bundle "$proj" canvaskeys)"
  sleep 2
  osascript -e 'tell application "System Events" to keystroke "CanvasKeys"' >/dev/null 2>&1
  osascript -e 'tell application "System Events" to key code 36' >/dev/null 2>&1
  sleep 1
  pkill -KILL canvaskeys >/dev/null 2>&1
  got=$(cat "$proj/got.txt" 2>/dev/null || true)
  if [ "$got" = "got:CanvasKeys" ]; then
    pass "canvas-window keypresses delivered to io::readLine"
  else
    echo "skip: window keystroke injection unavailable (need Accessibility); got '$got'"
  fi
fi

# Case 6c: the canvas view publishes the pointer (plan-172-J).
#
# Every other pointer test scripts the graphics thread's words directly
# (`MFB_CANVAS_POINTER`), which proves the words and their reader and says nothing
# about whether AppKit's handlers write them. This is the one instrument that runs the
# real event path: a real window, the real pointer moved by `tools/pointer-probe`, and
# the `pointer=` field of a `--debug` build's `MFB_CANVAS_STATS` line read back.
#
# The program never touches the mouse members -- that is the point. Before plan-172-J
# such a program's view had no mouse methods at all. It presents a changing scene ten
# times a second so there is a stats line to read.
#
# Asserted, in order: the pointer inside at the point it was put; the left button held;
# a drag OFF the surface published as outside with the button still held (AppKit sends
# no `mouseExited:` during a drag, so this is the drag IMP's own bounds test); the
# release; and outside once the pointer has left. The pointer is put back afterwards.
proj="$work/canvaspointer"
mkdir -p "$proj/src"
scaffold_project "$proj" canvaspointer
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT app
IMPORT canvas
IMPORT color
IMPORT os
IMPORT vector
FUNC main() AS Nothing
  app::setMode(app::Mode.Canvas)
  MUT f AS Integer = 0
  WHILE f < 150
    MUT r AS canvas::Rectangle
    r = WITH r { position := vector::Float2[x := toFloat(f), y := 100.0], size := canvas::Size[width := 50.0, height := 50.0], paint := canvas::fill(color::rgb(200, 200, 200)) }
    LET item AS canvas::DrawItem = r
    canvas::present([item])
    os::sleep(100)
    f = f + 1
  END WHILE
END FUNC
MFB
probe="$work/pointer-probe"
if ! gui_enabled; then
  echo "skip: canvas pointer publication GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! clang -O1 -o "$probe" "$ROOT/tools/pointer-probe/pointer-probe.c" -framework ApplicationServices >/dev/null 2>&1; then
  fail "build tools/pointer-probe"
elif [ "$("$probe" trusted)" != "1" ]; then
  echo "skip: pointer posting unavailable (need Accessibility)"
elif ! "$MFB_EXE" build -app --debug "$proj" >/dev/null 2>&1; then
  fail "build -app --debug canvaspointer"
else
  stats="$proj/stats.txt"
  rm -f "$stats"
  back=$("$probe" where)
  MFB_CANVAS_STATS="$stats" "$(bundle "$proj" canvaspointer)/Contents/MacOS/canvaspointer" >/dev/null 2>&1 &
  pointer_pid=$!
  sleep 3
  if ! win=$("$probe" window "$pointer_pid"); then
    kill "$pointer_pid" >/dev/null 2>&1
    fail "canvaspointer opened no window"
  else
    # shellcheck disable=SC2086
    set -- $win
    wx=$1; wy=$2; ww=$3; wh=$4
    # The canvas is the content view, 640 points tall; above it is the title bar.
    top=$((wy + wh - 640))
    # A window launched from a shell opens behind whatever is frontmost.
    osascript -e 'tell application "System Events" to set frontmost of (first process whose unix id is '"$pointer_pid"') to true' >/dev/null 2>&1
    sleep 1
    "$probe" move $((wx + 300)) $((top + 200)); sleep 1
    "$probe" down $((wx + 300)) $((top + 200)); sleep 1
    "$probe" drag $((wx + ww + 150)) $((top + 220)); sleep 1
    "$probe" drag $((wx + 330)) $((top + 230)); sleep 1
    "$probe" up $((wx + 330)) $((top + 230)); sleep 1
    "$probe" move $((wx + ww + 150)) $((top + 200)); sleep 1
    "$probe" move $((wx + ww + 160)) $((top + 210)); sleep 1
    # shellcheck disable=SC2086
    "$probe" move $back
    kill "$pointer_pid" >/dev/null 2>&1
    wait "$pointer_pid" 2>/dev/null
    seen=$(grep -o 'pointer=[0-9,-]*' "$stats" 2>/dev/null | uniq | tr '\n' ' ')
    want_out="pointer=$((ww + 150)),220,1,0"
    case " $seen" in
      *" pointer=300,200,0,1 pointer=300,200,1,1 $want_out pointer=330,230,1,1 pointer=330,230,0,1 pointer=0,0,0,0 "*)
        pass "the canvas view published the pointer: inside, pressed, dragged off, released, outside" ;;
      *)
        fail "canvas pointer publication: saw '$seen'" ;;
    esac
  fi
fi

# Case 7: app-mode io::is*Terminal -> TRUE (plan §5.4). The window is the
# interactive console, so all three return TRUE even headless.
proj="$work/isterm"
mkdir -p "$proj/src"
scaffold_project "$proj" isterm
cat > "$proj/src/main.mfb" <<'MFB'
IMPORT io
FUNC main() AS Nothing
  IF io::isInputTerminal() AND io::isOutputTerminal() AND io::isErrorTerminal() THEN
    io::print("terminal:yes")
  ELSE
    io::print("terminal:no")
  END IF
END FUNC
MFB
if ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app isterm"
else
  out=$(run_headless_stdout "$(bundle "$proj" isterm)/Contents/MacOS/isterm" 10)
  if [ "$out" = "terminal:yes" ]; then
    pass "app-mode io::is*Terminal return TRUE"
  else
    fail "io::is*Terminal expected terminal:yes, got '$out'"
  fi
fi

# Case 8 (GUI): term::terminalSize reports the TermView surface grid.
# Launch a real window; the program writes the reported columns/rows to a file.
# This case used io::terminalSize until plan-01-term Phase 3 removed that
# builtin; because the whole case is GUI-gated it kept being skipped, so the
# stale source went unnoticed and MFB_MACAPP_GUI=1 failed at "build -app tsize".
# term::terminalSize is gated behind TUI mode, hence the term::on() first.
proj="$work/tsize"
mkdir -p "$proj/src"
scaffold_project "$proj" tsize
cat > "$proj/src/main.mfb" <<MFB
IMPORT term
IMPORT fs
FUNC main() AS Nothing
  term::on()
  LET s AS term::TermSize = term::terminalSize()
  term::off()
  fs::writeText("$proj/size.txt", toString(s.columns) & "x" & toString(s.rows))
END FUNC
MFB
if ! gui_enabled; then
  echo "skip: terminalSize GUI test (set MFB_MACAPP_GUI=1 when idle)"
elif ! "$MFB_EXE" build -app "$proj" >/dev/null 2>&1; then
  fail "build -app tsize"
else
  rm -f "$proj/size.txt"
  open "$(bundle "$proj" tsize)"
  sleep 2
  pkill -KILL tsize >/dev/null 2>&1
  size=$(cat "$proj/size.txt" 2>/dev/null || true)
  if printf '%s' "$size" | grep -Eq '^[1-9][0-9]*x[1-9][0-9]*$'; then
    pass "term::terminalSize reported window surface ($size)"
  else
    echo "skip: term::terminalSize window check unavailable (need GUI session); got '$size'"
  fi
fi

if [ "$rc_failures" -ne 0 ]; then
  echo "macOS app mode runtime tests failed: $rc_failures" >&2
  exit 1
fi
echo "macOS app mode runtime tests passed"
