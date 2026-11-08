//! macOS app-mode (`mfb build -app`) runtime bootstrap codegen.
//!
//! Implements the macOS app-mode runtime (see src/docs/spec/app/01_macos-runtime.md): emit the app-mode `_main`
//! AppKit bootstrap and the pthread worker shim. `_main` runs on the process
//! main thread (AppKit's required home), creates the `NSApplication` and a
//! window via the Objective-C runtime, spawns a worker thread that runs the
//! standard MFBASIC program entry ([`crate::codegen::error::constants::MACAPP_PROGRAM_SYMBOL`]), then runs
//! the AppKit event loop.
//!
//! All Objective-C interaction goes through the public runtime functions
//! `objc_msgSend`/`sel_registerName`; classes are obtained by referencing the
//! `_OBJC_CLASS_$_*` data symbols through the GOT (which also force-loads
//! AppKit/Foundation). No private API is used (plan §4.4).

mod app_io;
mod bootstrap;
mod display;
mod keys;
pub(crate) use display::{CLASS_NS_SCREEN, NS_WINDOW_DID_CHANGE_SCREEN};
mod metal;
mod mouse_view;
// plan-98-E: the plan declares these as canvas-gated imports, so they have to
// leave this module.
pub(crate) use metal::{
    CLASS_CA_METAL_LAYER, CLASS_CA_TRANSACTION, CLASS_MTL_RENDER_PASS_DESCRIPTOR,
    CLASS_MTL_RENDER_PIPELINE_DESCRIPTOR, CLASS_MTL_TEXTURE_DESCRIPTOR, LIB_QUARTZCORE,
};
mod term_view;
mod window;
pub(crate) use window::{
    emit_window_sync_seam, window_data_objects, CLASS_NS_NOTIFICATION_CENTER,
    NS_WINDOW_DID_ENTER_FULL_SCREEN, NS_WINDOW_DID_EXIT_FULL_SCREEN,
};

pub(crate) use app_io::*;
use bootstrap::*;
use term_view::*;

use crate::arch::aarch64::abi;
use crate::codegen::engine::types::AppEntrySpec;
use crate::codegen::engine::types::CodeDataObject;
use crate::codegen::engine::types::CodeFrame;
use crate::codegen::engine::types::CodeFunction;
use crate::codegen::engine::types::CodeInstruction;
use crate::codegen::engine::types::CodeRelocation;
use crate::codegen::engine::types::PresentationMode;
use crate::codegen::engine::types::RelocIntent;
use crate::target::shared::abi::Reg;

const MAIN_SYMBOL: &str = "_main";
const WORKER_SYMBOL: &str = "_mfb_macapp_worker";

/// NSApplicationActivationPolicyRegular.
const ACTIVATION_POLICY_REGULAR: &str = "0";
/// NSWindowStyleMask: Titled(1) | Closable(2) | Miniaturizable(4) | Resizable(8).
const WINDOW_STYLE_MASK: &str = "15";
/// NSBackingStoreBuffered.
const BACKING_BUFFERED: &str = "2";

// Read-only C-string data symbols referenced by the bootstrap.
const SEL_SHARED_APPLICATION: (&str, &str) =
    ("_mfb_macapp_sel_sharedApplication", "sharedApplication");
const SEL_SET_ACTIVATION_POLICY: (&str, &str) = (
    "_mfb_macapp_sel_setActivationPolicy",
    "setActivationPolicy:",
);
const SEL_ALLOC: (&str, &str) = ("_mfb_macapp_sel_alloc", "alloc");
/// `release` — sent to owned Cocoa objects (created via `alloc`/`init…`) on the
/// worker-thread write paths once their consuming call has copied them, so
/// output-heavy app-mode programs do not leak an NSString/NSAttributedString per
/// write (bug-53).
const SEL_RELEASE: (&str, &str) = ("_mfb_macapp_sel_release", "release");
const SEL_INIT_WINDOW: (&str, &str) = (
    "_mfb_macapp_sel_initWindow",
    "initWithContentRect:styleMask:backing:defer:",
);
const SEL_STRING_WITH_UTF8: (&str, &str) = (
    "_mfb_macapp_sel_stringWithUTF8String",
    "stringWithUTF8String:",
);
const SEL_SET_TITLE: (&str, &str) = ("_mfb_macapp_sel_setTitle", "setTitle:");
const SEL_MAKE_KEY_AND_ORDER_FRONT: (&str, &str) = (
    "_mfb_macapp_sel_makeKeyAndOrderFront",
    "makeKeyAndOrderFront:",
);
const SEL_ACTIVATE: (&str, &str) = (
    "_mfb_macapp_sel_activateIgnoringOtherApps",
    "activateIgnoringOtherApps:",
);
const SEL_RUN: (&str, &str) = ("_mfb_macapp_sel_run", "run");
const STR_TITLE: (&str, &str) = ("_mfb_macapp_str_title", DEFAULT_WINDOW_TITLE);
/// The title the bootstrap and the reconcile build give the window — what
/// `app::getTitle` returns before the first `app::setTitle`.
pub(crate) const DEFAULT_WINDOW_TITLE: &str = "MFBASIC App";
/// When this environment variable is set the bootstrap skips showing the window
/// and the AppKit event loop, spawning the worker headlessly. This drives the
/// automated runtime tests (plan §7.2 Strategy A) through the same construction
/// and worker code the GUI path uses.
const STR_HEADLESS_ENV: (&str, &str) = ("_mfb_macapp_str_headless", "MFB_HEADLESS");

// Transcript view selectors (Phase 4 output path, plan §5.5).
const SEL_CONTENT_VIEW: (&str, &str) = ("_mfb_macapp_sel_contentView", "contentView");
const SEL_INIT_FRAME: (&str, &str) = ("_mfb_macapp_sel_initWithFrame", "initWithFrame:");
const SEL_SET_EDITABLE: (&str, &str) = ("_mfb_macapp_sel_setEditable", "setEditable:");
const SEL_SET_SELECTABLE: (&str, &str) = ("_mfb_macapp_sel_setSelectable", "setSelectable:");
const SEL_SET_DOCUMENT_VIEW: (&str, &str) = ("_mfb_macapp_sel_setDocumentView", "setDocumentView:");
const SEL_SET_HAS_VSCROLLER: (&str, &str) = (
    "_mfb_macapp_sel_setHasVerticalScroller",
    "setHasVerticalScroller:",
);
const SEL_SET_AUTORESIZING_MASK: (&str, &str) = (
    "_mfb_macapp_sel_setAutoresizingMask",
    "setAutoresizingMask:",
);
const SEL_ADD_SUBVIEW: (&str, &str) = ("_mfb_macapp_sel_addSubview", "addSubview:");

/// NSViewWidthSizable(2) | NSViewHeightSizable(16): the scroll view tracks the
/// window's content view on resize.
const AUTORESIZE_WIDTH_HEIGHT: &str = "18";
/// NSViewWidthSizable(2): the transcript text view widens with the scroll view.
const AUTORESIZE_WIDTH: &str = "2";
// Transcript append selectors.
const SEL_TEXT_STORAGE: (&str, &str) = ("_mfb_macapp_sel_textStorage", "textStorage");
const SEL_APPEND_ATTRIBUTED: (&str, &str) = (
    "_mfb_macapp_sel_appendAttributed",
    "appendAttributedString:",
);
const SEL_DICTIONARY_WITH_OBJECT: (&str, &str) = (
    "_mfb_macapp_sel_dictWithObject",
    "dictionaryWithObject:forKey:",
);
const SEL_INIT_WITH_STRING_ATTRS: (&str, &str) = (
    "_mfb_macapp_sel_initWithStringAttrs",
    "initWithString:attributes:",
);
const SEL_PERFORM_ON_MAIN: (&str, &str) = (
    "_mfb_macapp_sel_performOnMain",
    "performSelectorOnMainThread:withObject:waitUntilDone:",
);
const SEL_INIT_WITH_BYTES: (&str, &str) = (
    "_mfb_macapp_sel_initWithBytes",
    "initWithBytes:length:encoding:",
);
const STR_STDERR_PREFIX: (&str, &str) = ("_mfb_macapp_str_stderr_prefix", "[stderr] ");
const STR_NEWLINE: (&str, &str) = ("_mfb_macapp_str_newline", "\n");
/// The address of this 1-byte read-only symbol is the unique key under which the
/// transcript NSTextView is stored as an associated object on the shared
/// NSApplication (objc-runtime-managed per-process storage; avoids needing a
/// writable data segment). A nil result means "no window" (headless) -> fd sink.
const ASSOC_KEY: &str = "_mfb_macapp_textview_key";

// Phase 4a shutdown (plan §5.7): app delegate + completion status line.
const SEL_INIT: (&str, &str) = ("_mfb_macapp_sel_init", "init");
const SEL_SET_DELEGATE: (&str, &str) = ("_mfb_macapp_sel_setDelegate", "setDelegate:");
const SEL_APP_SHOULD_TERMINATE: (&str, &str) = (
    "_mfb_macapp_sel_appShouldTerminate",
    "applicationShouldTerminateAfterLastWindowClosed:",
);
/// bug-972: asked by `-[NSApplication terminate:]` before it quits.
const SEL_APP_SHOULD_QUIT: (&str, &str) = (
    "_mfb_macapp_sel_appShouldQuit",
    "applicationShouldTerminate:",
);
/// bug-972: asked of the window's delegate by the close button (`performClose:`).
const SEL_WINDOW_SHOULD_CLOSE: (&str, &str) =
    ("_mfb_macapp_sel_windowShouldClose", "windowShouldClose:");
/// Objective-C method type encoding for
/// `NSApplicationTerminateReply (id self, SEL _cmd, NSApplication *sender)`.
const STR_QUIT_REPLY_TYPES: (&str, &str) = ("_mfb_macapp_str_quitReplyTypes", "Q@:@");
const STR_DELEGATE_CLASS: (&str, &str) = ("_mfb_macapp_str_delegateClass", "MFBAppDelegate");
/// Objective-C method type encoding for `BOOL (id self, SEL _cmd, id sender)`.
const STR_DELEGATE_TYPES: (&str, &str) = ("_mfb_macapp_str_delegateTypes", "c@:@");
/// `applicationDidFinishLaunching:` — fired on the main thread once AppKit has
/// finished launching the app. The GUI worker thread is spawned from here (not
/// inline before `[NSApp run]`) so it never runs concurrently with
/// `-[NSApplication finishLaunching]`; touching AppKit/the Obj-C runtime from the
/// worker during launch corrupts the runtime and aborts (plan-01-term.md §6.4).
const SEL_APP_DID_FINISH_LAUNCHING: (&str, &str) = (
    "_mfb_macapp_sel_appDidFinishLaunching",
    "applicationDidFinishLaunching:",
);
/// IMP for the delegate's `applicationDidFinishLaunching:` (spawns the worker).
const DID_FINISH_LAUNCHING_SYMBOL: &str = "_mfb_macapp_did_finish_launching";
/// Associated-object key (its address) under which the bootstrap stashes the
/// `{argc, argv}` block pointer so the launch handler can pass it to the worker.
const ARG_ASSOC_KEY: &str = "_mfb_macapp_argblock_key";
const STR_EXIT_PREFIX: (&str, &str) = ("_mfb_macapp_str_exitPrefix", "\nProgram exited with code ");

// Monospaced transcript font (plan §5.5).
const SEL_USER_FIXED_FONT: (&str, &str) =
    ("_mfb_macapp_sel_userFixedFont", "userFixedPitchFontOfSize:");
/// Preferred fixed-pitch font. `userFixedPitchFontOfSize:` resolves to Monaco on
/// current macOS, whose box-drawing glyphs are drawn short (the `│` ink fills only
/// ~11 of the 17pt cell), so bordered TUI panels render with dashed borders / gaps
/// between rows. Menlo's box glyphs fill the cell and tile cleanly; we request it
/// by name and fall back to `userFixedPitchFontOfSize:` if it is ever absent.
const SEL_FONT_WITH_NAME: (&str, &str) = ("_mfb_macapp_sel_fontWithName", "fontWithName:size:");
const STR_MENLO_FONT: (&str, &str) = ("_mfb_macapp_str_menlo", "Menlo-Regular");
const SEL_SET_FONT: (&str, &str) = ("_mfb_macapp_sel_setFont", "setFont:");
/// Point size for the fixed-pitch transcript font.
const TRANSCRIPT_FONT_SIZE: u32 = 13;
/// `NSFontAttributeName` — the attributed-string key carrying the transcript
/// font. Referenced as external data (an AppKit NSString global) via the GOT.
const NS_FONT_ATTRIBUTE_NAME: &str = "_NSFontAttributeName";

// Application menu with the standard Quit item.
const SEL_ADD_ITEM: (&str, &str) = ("_mfb_macapp_sel_addItem", "addItem:");
const SEL_SET_ACTION: (&str, &str) = ("_mfb_macapp_sel_setAction", "setAction:");
const SEL_SET_KEY_EQUIVALENT: (&str, &str) =
    ("_mfb_macapp_sel_setKeyEquivalent", "setKeyEquivalent:");
const SEL_SET_SUBMENU: (&str, &str) = ("_mfb_macapp_sel_setSubmenu", "setSubmenu:");
const SEL_SET_MAIN_MENU: (&str, &str) = ("_mfb_macapp_sel_setMainMenu", "setMainMenu:");
/// The standard NSApplication `terminate:` action wired to the Quit item.
const SEL_TERMINATE: (&str, &str) = ("_mfb_macapp_sel_terminate", "terminate:");
const STR_QUIT: (&str, &str) = ("_mfb_macapp_str_quit", "Quit");
const STR_QUIT_KEY: (&str, &str) = ("_mfb_macapp_str_quitKey", "q");

// Terminal-style input (plan §5.6): the transcript view (an MFBTextView subclass
// overriding keyDown:) receives typed keys directly. Line mode accumulates keys
// in a buffer until Return writes the buffered line to a pipe whose read end is
// dup2'd onto fd 0. Raw mode writes each key event's UTF-8 bytes to that pipe
// immediately so the keystroke readers (`io::readKey`, …) do not wait for Return.
const SEL_UTF8_STRING: (&str, &str) = ("_mfb_macapp_sel_UTF8String", "UTF8String");
const SEL_MAKE_FIRST_RESPONDER: (&str, &str) =
    ("_mfb_macapp_sel_makeFirstResponder", "makeFirstResponder:");
const SEL_KEY_DOWN: (&str, &str) = ("_mfb_macapp_sel_keyDown", "keyDown:");
const SEL_CHARACTERS: (&str, &str) = ("_mfb_macapp_sel_characters", "characters");
const SEL_LENGTH: (&str, &str) = ("_mfb_macapp_sel_length", "length");
const SEL_CHAR_AT_INDEX: (&str, &str) = ("_mfb_macapp_sel_characterAtIndex", "characterAtIndex:");
// plan-70-D Phase 2: AppKit's own extended-grapheme-cluster segmentation. Returns
// the NSRange of the composed character sequence (grapheme cluster) at an index —
// groups a base + combining marks and emoji ZWJ sequences into one cluster.
const SEL_RANGE_COMPOSED: (&str, &str) = (
    "_mfb_macapp_sel_rangeOfComposedCharacterSequenceAtIndex",
    "rangeOfComposedCharacterSequenceAtIndex:",
);
// Copy a range of UTF-16 units into a caller buffer (for pooling a cluster).
const SEL_GET_CHARACTERS: (&str, &str) =
    ("_mfb_macapp_sel_getCharactersRange", "getCharacters:range:");
const SEL_APPEND_STRING: (&str, &str) = ("_mfb_macapp_sel_appendString", "appendString:");
const SEL_SET_STRING: (&str, &str) = ("_mfb_macapp_sel_setString", "setString:");
const SEL_DELETE_RANGE: (&str, &str) = (
    "_mfb_macapp_sel_deleteCharsInRange",
    "deleteCharactersInRange:",
);
const SEL_STRING: (&str, &str) = ("_mfb_macapp_sel_string", "string");
const STR_TEXTVIEW_CLASS: (&str, &str) = ("_mfb_macapp_str_textviewClass", "MFBTextView");
/// Objective-C method type encoding for `void (id self, SEL _cmd, id arg)`.
const STR_INPUT_TYPES: (&str, &str) = ("_mfb_macapp_str_inputTypes", "v@:@");
const STR_EMPTY: (&str, &str) = ("_mfb_macapp_str_empty", "");
/// IMP for the transcript view's `keyDown:` override.
const KEY_DOWN_SYMBOL: &str = "_mfb_macapp_key_down";
/// Associated-object key (its address) for the input pipe's write fd on NSApp.
const PIPE_ASSOC_KEY: &str = "_mfb_macapp_pipe_key";
/// Associated-object key (its address) for the input-line NSMutableString buffer.
const INPUT_LINE_KEY: &str = "_mfb_macapp_inputline_key";
/// Associated-object key (its address) for the app input mode on NSApp.
const INPUT_MODE_KEY: &str = "_mfb_macapp_inputmode_key";
const INPUT_MODE_LINE_ECHO: &str = "1";
const INPUT_MODE_RAW_NO_ECHO: &str = "2";

/// NSUTF8StringEncoding.
const NS_UTF8_ENCODING: &str = "4";
/// The transcript NSTextView append helper emitted alongside the bootstrap.
const APPEND_SYMBOL: &str = "_mfb_macapp_append";
/// `void _mfb_macapp_transcript_dump(void *view)`: a `--debug` build's
/// `MFB_TRANSCRIPT_DUMP` readback, run on the main thread by the finish helper.
const TRANSCRIPT_DUMP_SYMBOL: &str = "_mfb_macapp_transcript_dump";
/// The name of the variable that asks a `--debug` build to write the window
/// transcript to stdout when the program finishes.
const STR_TRANSCRIPT_DUMP_ENV: (&str, &str) =
    ("_mfb_macapp_str_transcriptDump", "MFB_TRANSCRIPT_DUMP");
/// libdispatch's main queue object (`dispatch_get_main_queue()` is `&_dispatch_main_q`).
const DISPATCH_MAIN_QUEUE: &str = "__dispatch_main_q";
/// Console io.write / io.readLine runtime helpers that app-mode `io.input`
/// composes (force-emitted in app mode when io.input is used).
const IO_WRITE_SYMBOL: &str = "_mfb_rt_io_io_write";
const IO_READ_LINE_SYMBOL: &str = "_mfb_rt_io_io_readLine";

// io.terminalSize (plan §5.4): viewport columns/rows from the scroll view's
// content size and the monospaced font metrics.
const SEL_ENCLOSING_SCROLL_VIEW: (&str, &str) =
    ("_mfb_macapp_sel_enclosingScrollView", "enclosingScrollView");
const SEL_CONTENT_SIZE: (&str, &str) = ("_mfb_macapp_sel_contentSize", "contentSize");
const SEL_MAX_ADVANCEMENT: (&str, &str) =
    ("_mfb_macapp_sel_maximumAdvancement", "maximumAdvancement");
const SEL_LAYOUT_MANAGER: (&str, &str) = ("_mfb_macapp_sel_layoutManager", "layoutManager");
const SEL_DEFAULT_LINE_HEIGHT: (&str, &str) = (
    "_mfb_macapp_sel_defaultLineHeight",
    "defaultLineHeightForFont:",
);
/// The arena allocator (`lower_arena_alloc`): size in x0, align in x1; returns a
/// result tag in x0 and the block pointer in x1.
// Consumed by the app-mode terminal-size / TermView helpers
// (`emit_app_terminal_size`, `app_io.rs`).
const ARENA_ALLOC_SYMBOL: &str = "_mfb_arena_alloc";
/// Program-completion handler (plan §5.7): runs on the worker thread when the
/// MFBASIC program finishes. macOS `emit_program_exit` routes the worker
/// program's exit through this instead of `_exit` so the window can stay open.
pub(crate) const FINISH_SYMBOL: &str = "_mfb_macapp_program_finish";
/// IMP for the synthesized app delegate's
/// `applicationShouldTerminateAfterLastWindowClosed:` (returns YES so closing
/// the window quits the app).
const SHOULD_TERMINATE_SYMBOL: &str = "_mfb_macapp_should_terminate";
/// bug-972: the IMP for both close paths of a running program, the delegate's
/// `applicationShouldTerminate:` (Cmd-Q, the app menu's Quit, the Dock) and the
/// window delegate's `windowShouldClose:` (the close button). It records the request
/// in `APP_CLOSE_SYMBOL` and refuses it; once the program has finished it allows it.
const CLOSE_REQUEST_SYMBOL: &str = "_mfb_macapp_close_request";

// `term::` macOS app backend (plan-01-term.md §6.3, Phase 4). A synthesized
// `TermView : NSView` grid surface, swapped in as the window content view while
// TUI mode is active and restored to the transcript scroll view on `term::off`.
const SEL_DRAW_RECT: (&str, &str) = ("_mfb_macapp_sel_drawRect", "drawRect:");
const SEL_IS_FLIPPED: (&str, &str) = ("_mfb_macapp_sel_isFlipped", "isFlipped");
const SEL_SET_CONTENT_VIEW: (&str, &str) = ("_mfb_macapp_sel_setContentView", "setContentView:");
const SEL_COLOR_WITH_RGBA: (&str, &str) = (
    "_mfb_macapp_sel_colorWithRGBA",
    "colorWithCalibratedRed:green:blue:alpha:",
);
const SEL_SET: (&str, &str) = ("_mfb_macapp_sel_set", "set");
const SEL_WHITE_COLOR: (&str, &str) = ("_mfb_macapp_sel_whiteColor", "whiteColor");
const SEL_BLACK_COLOR: (&str, &str) = ("_mfb_macapp_sel_blackColor", "blackColor");
const SEL_DRAW_AT_POINT: (&str, &str) =
    ("_mfb_macapp_sel_drawAtPoint", "drawAtPoint:withAttributes:");
const SEL_STRING_WITH_CHARS: (&str, &str) = (
    "_mfb_macapp_sel_stringWithChars",
    "stringWithCharacters:length:",
);
const SEL_DICTIONARY: (&str, &str) = ("_mfb_macapp_sel_dictionary", "dictionary");
const SEL_SET_OBJECT_FOR_KEY: (&str, &str) =
    ("_mfb_macapp_sel_setObjectForKey", "setObject:forKey:");
const SEL_REMOVE_OBJECT_FOR_KEY: (&str, &str) =
    ("_mfb_macapp_sel_removeObjectForKey", "removeObjectForKey:");
const SEL_NUMBER_WITH_INT: (&str, &str) = ("_mfb_macapp_sel_numberWithInt", "numberWithInt:");
const SEL_NUMBER_WITH_DOUBLE: (&str, &str) =
    ("_mfb_macapp_sel_numberWithDouble", "numberWithDouble:");
/// `NSUnderlineStyleAttributeName` (value `@(NSUnderlineStyleSingle)`) and
/// `NSStrokeWidthAttributeName` (a negative value = faux-bold fill stroke) — the
/// attributed-string keys used to render per-cell underline/bold (plan §4.3).
const NS_UNDERLINE_STYLE_ATTRIBUTE_NAME: &str = "_NSUnderlineStyleAttributeName";
const NS_STROKE_WIDTH_ATTRIBUTE_NAME: &str = "_NSStrokeWidthAttributeName";
const SEL_SET_NEEDS_DISPLAY: (&str, &str) = ("_mfb_macapp_sel_setNeedsDisplay", "setNeedsDisplay:");
/// `display` — force the TermView to draw synchronously (marks the whole view
/// dirty and redraws immediately). Used for `term::off`'s final present so the
/// last drawn frame is shown before the content view is swapped back to the
/// transcript (plan-35-D §3).
const SEL_DISPLAY: (&str, &str) = ("_mfb_macapp_sel_display", "display");
/// `setFrameSize:` — overridden on the synthesized TermView so live window
/// resizes recompute the grid geometry (rows/cols) and realloc the cell buffer
/// (plan-35-D Phase 2).
const SEL_SET_FRAME_SIZE: (&str, &str) = ("_mfb_macapp_sel_setFrameSize", "setFrameSize:");
const SEL_MFB_WRITE_STRING: (&str, &str) = ("_mfb_macapp_sel_mfbWriteString", "mfbWriteString:");

// --- plan-94-C: mouse input ------------------------------------------------
//
// `locationInWindow` and `convertPoint:fromView:` both traffic in `NSPoint`,
// which AArch64 passes and returns in the float registers (d0/d1) rather than
// through memory — a two-double homogeneous aggregate. `modifierFlags` and
// `deltaY` are ordinary integer and double returns.
const SEL_LOCATION_IN_WINDOW: (&str, &str) =
    ("_mfb_macapp_sel_locationInWindow", "locationInWindow");
const SEL_CONVERT_POINT_FROM_VIEW: (&str, &str) = (
    "_mfb_macapp_sel_convertPointFromView",
    "convertPoint:fromView:",
);
// `modifierFlags` is shared with the key translator, which owns the selector
// string (`keys::KEY_SELECTORS`, emitted for every app program).
use keys::SEL_MODIFIER_FLAGS;
const SEL_DELTA_Y: (&str, &str) = ("_mfb_macapp_sel_deltaY", "deltaY");
const SEL_MOUSE_DOWN: (&str, &str) = ("_mfb_macapp_sel_mouseDown", "mouseDown:");
const SEL_MOUSE_UP: (&str, &str) = ("_mfb_macapp_sel_mouseUp", "mouseUp:");
const SEL_MOUSE_DRAGGED: (&str, &str) = ("_mfb_macapp_sel_mouseDragged", "mouseDragged:");
const SEL_RIGHT_MOUSE_DOWN: (&str, &str) = ("_mfb_macapp_sel_rightMouseDown", "rightMouseDown:");
const SEL_RIGHT_MOUSE_UP: (&str, &str) = ("_mfb_macapp_sel_rightMouseUp", "rightMouseUp:");
const SEL_RIGHT_MOUSE_DRAGGED: (&str, &str) =
    ("_mfb_macapp_sel_rightMouseDragged", "rightMouseDragged:");
const SEL_OTHER_MOUSE_DOWN: (&str, &str) = ("_mfb_macapp_sel_otherMouseDown", "otherMouseDown:");
const SEL_OTHER_MOUSE_UP: (&str, &str) = ("_mfb_macapp_sel_otherMouseUp", "otherMouseUp:");
const SEL_OTHER_MOUSE_DRAGGED: (&str, &str) =
    ("_mfb_macapp_sel_otherMouseDragged", "otherMouseDragged:");
const SEL_MOUSE_MOVED: (&str, &str) = ("_mfb_macapp_sel_mouseMoved", "mouseMoved:");
const SEL_SCROLL_WHEEL: (&str, &str) = ("_mfb_macapp_sel_scrollWheel", "scrollWheel:");
/// `mouseEntered:`/`mouseExited:` are overridden on the canvas view only, and only to
/// PUBLISH the pointer to the graphics state (plan-172-J): the graphics thread has to
/// know the pointer left the surface, and AppKit says so nowhere else. They report
/// nothing to the program — the mouse surface says where the pointer IS, and there is
/// no enter or leave `MouseKind`.
const SEL_MOUSE_ENTERED: (&str, &str) = ("_mfb_macapp_sel_mouseEntered", "mouseEntered:");
const SEL_MOUSE_EXITED: (&str, &str) = ("_mfb_macapp_sel_mouseExited", "mouseExited:");
/// `+[NSEvent pressedMouseButtons]` — the buttons held now, as a bit mask (left,
/// right, other).
const SEL_PRESSED_MOUSE_BUTTONS: (&str, &str) =
    ("_mfb_macapp_sel_pressedMouseButtons", "pressedMouseButtons");
const SEL_INIT_TRACKING: (&str, &str) = (
    "_mfb_macapp_sel_initTrackingArea",
    "initWithRect:options:owner:userInfo:",
);
const SEL_ADD_TRACKING_AREA: (&str, &str) = ("_mfb_macapp_sel_addTrackingArea", "addTrackingArea:");
/// `mfbClear:` — the main-thread grid-clear entry point. `term::clear` mutates
/// the cell buffer, which the main thread's `setFrameSize:` can realloc/free
/// concurrently, so the clear must be marshaled onto the main thread like
/// `mfbWriteString:` rather than run on the worker (bug-165). Its IMP is the
/// existing [`TERM_CLEAR_SYMBOL`] helper (reads only `self`, ignores `_cmd`/obj).
const SEL_MFB_CLEAR: (&str, &str) = ("_mfb_macapp_sel_mfbClear", "mfbClear:");
/// `mfbPresent:` — the main-thread present for `term::sync` / `io::flush`: copy
/// the drawn grid into the front buffer, then `setNeedsDisplay:`. See
/// [`TV_FRONT_CELLS_OFFSET`].
const SEL_MFB_PRESENT: (&str, &str) = ("_mfb_macapp_sel_mfbPresent", "mfbPresent:");
/// `mfbDrawLine:` — the main-thread grid draw-line entry point for
/// `term::drawHLine`/`drawVLine`. Like `mfbClear:`, the cell buffer it mutates can
/// be realloc'd by `setFrameSize:` on the main thread, so the draw is marshaled
/// there (bug-165). Its IMP ([`MFB_DRAW_LINE_SYMBOL`]) reads the draw parameters
/// the worker parked in the TermView state and ignores the object argument (nil).
const SEL_MFB_DRAW_LINE: (&str, &str) = ("_mfb_macapp_sel_mfbDrawLine", "mfbDrawLine:");
/// IMP for the TermView `mfbDrawLine:` main-thread draw-line entry point.
const MFB_DRAW_LINE_SYMBOL: &str = "_mfb_macapp_term_drawLine";
/// `mfbDrawBox:` — the main-thread grid draw-box entry point for `term::drawBox`.
/// Like `mfbDrawLine:`, marshaled onto the main thread (bug-165); reads the six
/// box glyphs + two points the worker parked in the TermView state.
const SEL_MFB_DRAW_BOX: (&str, &str) = ("_mfb_macapp_sel_mfbDrawBox", "mfbDrawBox:");
/// IMP for the TermView `mfbDrawBox:` main-thread draw-box entry point.
const MFB_DRAW_BOX_SYMBOL: &str = "_mfb_macapp_term_drawBox";
/// `mfbFillRect:` — the main-thread grid fill-rectangle entry point for
/// `term::fillRect`. Marshaled like `mfbDrawBox:`; reads the fill glyph + two
/// points the worker parked in the TermView state.
const SEL_MFB_FILL_RECT: (&str, &str) = ("_mfb_macapp_sel_mfbFillRect", "mfbFillRect:");
/// IMP for the TermView `mfbFillRect:` main-thread fill-rectangle entry point.
const MFB_FILL_RECT_SYMBOL: &str = "_mfb_macapp_term_fillRect";
/// `mfbDrawGlyph:` / `mfbDrawText:` — main-thread single-glyph and positioned-text
/// entry points for `term::drawGlyph` / `term::drawText`. `mfbDrawText:` takes the
/// text as its NSString `withObject:` argument (like `mfbWriteString:`); both read
/// the target cell from the parked TV state.
const SEL_MFB_DRAW_GLYPH: (&str, &str) = ("_mfb_macapp_sel_mfbDrawGlyph", "mfbDrawGlyph:");
const MFB_DRAW_GLYPH_SYMBOL: &str = "_mfb_macapp_term_drawGlyph";
const SEL_MFB_DRAW_TEXT: (&str, &str) = ("_mfb_macapp_sel_mfbDrawText", "mfbDrawText:");
const MFB_DRAW_TEXT_SYMBOL: &str = "_mfb_macapp_term_drawText";
// plan-62-C Phase 2: the runtime `app::setMode` reconcile. The worker marshals
// `mfbReconcile:` onto the main thread (via the app delegate) to build or tear down
// the window surface to match the new presentation mode.
const SEL_ORDER_OUT: (&str, &str) = ("_mfb_macapp_sel_orderOut", "orderOut:");
const SEL_INT_VALUE: (&str, &str) = ("_mfb_macapp_sel_intValue", "intValue");
const SEL_DELEGATE: (&str, &str) = ("_mfb_macapp_sel_delegate", "delegate");
const SEL_MFB_RECONCILE: (&str, &str) = ("_mfb_macapp_sel_mfbReconcile", "mfbReconcile:");
/// IMP for the delegate's `mfbReconcile:` — runs on the main thread and builds or
/// tears down the transcript window to match the presentation mode.
const RECONCILE_SYMBOL: &str = "_mfb_macapp_reconcile";
/// Worker-side helper the `app::setMode` seam tail-calls: boxes the new mode and
/// marshals `mfbReconcile:` onto the main thread (`waitUntilDone:YES`). A no-op
/// when there is no app delegate (headless — no run loop to drain the perform, so
/// `waitUntilDone:YES` would deadlock).
const RECONCILE_MARSHAL_SYMBOL: &str = "_mfb_macapp_reconcile_marshal";
/// plan-98-C Phase 3: the canvas frame blit.
///
/// `mfbBlit:` carries a `CGImageRef` boxed in an `NSNumber`, because
/// `performSelectorOnMainThread:withObject:` takes an object and a `CGImageRef` is
/// not one. Boxing the pointer rather than wrapping it in an `NSValue` keeps the
/// unboxing to a single `longLongValue` send.
///
/// The box is built with `alloc`/`initWithLongLong:` and explicitly `release`d
/// rather than with the autoreleasing `numberWithLongLong:`. The graphics thread has
/// no autorelease pool — and giving it one would only defer the problem, since a
/// per-frame autoreleased object on a thread-lifetime pool grows without bound. An
/// unpooled autorelease also does not merely leak: the thread-exit TSD cleanup
/// drains it and aborts in libmalloc, which is what it did.
const SEL_MFB_BLIT: (&str, &str) = ("_mfb_macapp_sel_mfbBlit", "mfbBlit:");
const SEL_INIT_WITH_LONG_LONG: (&str, &str) =
    ("_mfb_macapp_sel_initWithLongLong", "initWithLongLong:");
const SEL_LONG_LONG_VALUE: (&str, &str) = ("_mfb_macapp_sel_longLongValue", "longLongValue");
const SEL_SET_CONTENTS: (&str, &str) = ("_mfb_macapp_sel_setContents", "setContents:");
/// Worker-side helper `canvas::blitSurface` calls: wraps the frame in a `CGImage`
/// and marshals `mfbBlit:` onto the main thread (`waitUntilDone:YES`), then releases
/// its reference. A no-op when there is no app delegate — headless, where there is
/// no run loop to drain the perform and `waitUntilDone:YES` would deadlock, and
/// where the frame has nowhere to go anyway.
const CANVAS_BLIT_SYMBOL: &str = "_mfb_macapp_canvas_blit";
/// The app delegate, published by the bootstrap on the main thread.
///
/// The blit runs on the graphics thread and must reach the delegate to marshal to
/// it. It cannot get there the obvious way: `[NSApplication sharedApplication]` is
/// main-thread-only, and calling it from a background thread is both unsanctioned
/// and — measured — enough to leave that thread with an Obj-C thread-local the exit
/// cleanup then aborts on ("pointer being freed was not allocated" inside
/// `_pthread_tsd_cleanup`). Reading a plain pointer touches no Obj-C at all.
const DELEGATE_GLOBAL_SYM: &str = "_mfb_macapp_delegate";
/// IMP for the delegate's `mfbBlit:` — runs on the main thread and sets the boxed
/// `CGImage` as the canvas layer's contents.
const CANVAS_BLIT_APPLY_SYMBOL: &str = "_mfb_macapp_canvas_blit_apply";
/// IMP for `MFBCanvasView setFrameSize:` — publishes the new surface size and asks
/// for a repaint (plan-98-D Phase 3).
const CANVAS_SET_FRAME_SIZE_SYMBOL: &str = "_mfb_macapp_canvas_setFrameSize";
/// The emitted `canvas::signalRedraw` runtime helper, by its derived symbol name.
const CANVAS_SIGNAL_REDRAW_SYMBOL: &str = "_mfb_rt_canvas_canvas_signalRedraw";
const LIB_COREGRAPHICS: &str = "CoreGraphics";
/// Main-thread helper the reconcile IMP calls to build a fresh transcript window
/// on the first `None`→`Console` switch (a `None`-start program has no startup
/// window). Returns the new window in `x0` and stashes the window + transcript
/// under `WINDOW_ASSOC_KEY` / `ASSOC_KEY` / `RECONCILE_TV_KEY`.
const RECONCILE_BUILD_SYMBOL: &str = "_mfb_macapp_reconcile_build";
/// Assoc key stashing the reconcile-built transcript view, so a later
/// `None`→`Console` re-points `ASSOC_KEY` (the io-routing key) at it without
/// rebuilding the window. Only reconcile-built (None-start) windows use it.
const RECONCILE_TV_KEY: &str = "_mfb_macapp_reconcile_tv_key";
/// bug-963: assoc key on NSApp, set (to NSApp itself, ASSIGN) while the PROGRAM has
/// hidden its window with `setMode(None)` and cleared by every windowed arm. The
/// delegate's `applicationShouldTerminateAfterLastWindowClosed:` answers NO while it
/// is set, so ordering the window out does not end the program; a user closing a
/// shown window still finds it clear and quits. Only None-start programs emit it.
const PROGRAM_HIDDEN_KEY: &str = "_mfb_macapp_program_hidden_key";
/// bug-699: the `MFBTextView` class a `None`-start bootstrap registers, stashed
/// for the reconcile's builder to instantiate on the first `setMode(Console)`.
const RECONCILE_TV_CLASS_KEY: &str = "_mfb_macapp_reconcile_tv_class_key";
// plan-98-A Phase 3: the `Mode.Canvas` arm of the reconcile. Canvas swaps the
// window's content view for a bare layer-backed `NSView` — a substitute for the
// transcript / TermView, not a second window — so plan-98-E can later attach a
// `CAMetalLayer` to it. No renderer, no GPU, no drawing here.
/// Main-thread helper the reconcile IMP calls for the `Canvas` arm: ensures the
/// window exists (reusing [`RECONCILE_BUILD_SYMBOL`] when it does not), ensures the
/// layer-backed canvas view exists, installs it as the content view, and clears
/// `ASSOC_KEY` so `io::` writes degrade to the fd sink. Returns the window in `x0`.
const RECONCILE_CANVAS_SYMBOL: &str = "_mfb_macapp_reconcile_canvas";
/// Assoc key stashing the canvas view. Held with `OBJC_ASSOCIATION_ASSIGN`, exactly
/// like [`RECONCILE_TV_KEY`]: the view is kept alive by the `alloc` reference the
/// build deliberately never releases (the window's own retain is the second), so
/// swapping the content view away on mode exit drops it back to one rather than
/// deallocating it. That is what makes enter → exit → re-enter allocate exactly one
/// canvas view and leave no dangling associated pointer.
const CANVAS_VIEW_ASSOC_KEY: &str = "_mfb_macapp_canvas_view_key";
/// `setWantsLayer:` — makes the plain `NSView` layer-backed, which is the whole
/// point of the canvas surface: `[view layer]` is then non-nil and can be replaced
/// by (or host) a `CAMetalLayer` in plan-98-E.
const SEL_SET_WANTS_LAYER: (&str, &str) = ("_mfb_macapp_sel_setWantsLayer", "setWantsLayer:");
/// `layer` — reads the backing layer back, proving `setWantsLayer:` took effect.
const SEL_LAYER: (&str, &str) = ("_mfb_macapp_sel_layer", "layer");
/// `setBackgroundColor:` — what the canvas layer shows where its contents do not.
///
/// A layer-backed `NSView` with no background is transparent, so before the first
/// frame lands — and anywhere a frame does not cover — the *window* shows through.
/// The software surface is opaque black (`canvas::newSurface`) and both GPU backends
/// now clear to opaque black, so the layer under them is the last place the canvas
/// could be some other colour.
const SEL_SET_BACKGROUND_COLOR: (&str, &str) =
    ("_mfb_macapp_sel_setBackgroundColor", "setBackgroundColor:");
// plan-98-A Phase 4: canvas keyboard input. The canvas surface is a synthesized
// `MFBCanvasView : NSView` rather than a bare `NSView`, purely so it can override
// `keyDown:` and `acceptsFirstResponder` — the same two overrides `TermView` adds
// for `term::` input, and reaching the same window input pipe.
/// Runtime class name of the synthesized canvas view.
const STR_CANVASVIEW_CLASS: (&str, &str) = ("_mfb_macapp_str_canvasviewClass", "MFBCanvasView");
/// IMP for `MFBCanvasView acceptsFirstResponder` (returns YES) — without it the
/// view can never become first responder and `keyDown:` is never called.
const CANVAS_ACCEPTS_FR_SYMBOL: &str = "_mfb_macapp_canvas_acceptsFR";
/// IMP for `MFBCanvasView keyDown:` — writes the key's UTF-8 straight to the window
/// input pipe, with no echo and no line buffering. Canvas mode has no text surface
/// to echo into (a canvas draws its own UI), so raw delivery is the whole contract.
const CANVAS_KEY_DOWN_SYMBOL: &str = "_mfb_macapp_canvas_keyDown";
/// `NSForegroundColorAttributeName` — attributed-string key for the glyph colour.
const NS_FOREGROUND_COLOR_ATTRIBUTE_NAME: &str = "_NSForegroundColorAttributeName";
/// IMP for the TermView `mfbWriteString:` main-thread write entry point.
const MFB_WRITE_STRING_SYMBOL: &str = "_mfb_macapp_term_writeString";
/// `acceptsFirstResponder` — TermView must return YES so it can become the
/// window's first responder and receive `keyDown:` while TUI mode is active.
const SEL_ACCEPTS_FIRST_RESPONDER: (&str, &str) = (
    "_mfb_macapp_sel_acceptsFirstResponder",
    "acceptsFirstResponder",
);
/// IMP for TermView `acceptsFirstResponder` (returns YES).
const TERM_ACCEPTS_FR_SYMBOL: &str = "_mfb_macapp_term_acceptsFR";
/// IMP for TermView `keyDown:` (routes typed keys to the window input pipe).
const TERM_KEY_DOWN_SYMBOL: &str = "_mfb_macapp_term_keyDown";
/// Obj-C method type encoding for `void (id, SEL, id)`.
const STR_WRITE_STRING_TYPES: (&str, &str) = ("_mfb_macapp_str_writeStringTypes", "v@:@");
/// Class names for the synthesized surface and the AppKit drawing primitives it
/// uses.
const CLASS_NS_VIEW: &str = "_OBJC_CLASS_$_NSView";
/// plan-94-C: the class whose instances make a view receive `mouseMoved:` at all.
const CLASS_NS_TRACKING_AREA: &str = "_OBJC_CLASS_$_NSTrackingArea";
/// plan-172-J: the class `pressedMouseButtons` is sent to.
const CLASS_NS_EVENT: &str = "_OBJC_CLASS_$_NSEvent";

// The 22 mouse IMP symbols — eleven per synthesized view. Named per view rather
// than shared because `class_addMethod` installs an IMP address, and the two
// views' bodies differ in the mode value they gate on and in how a point becomes
// a coordinate (cells divide by the cached metrics and are rejected off-grid;
// pixels flip Y and clamp to the published extent).
const TERM_MOUSE_DOWN_SYMBOL: &str = "_mfb_macapp_term_mouseDown";
const TERM_MOUSE_UP_SYMBOL: &str = "_mfb_macapp_term_mouseUp";
const TERM_MOUSE_DRAGGED_SYMBOL: &str = "_mfb_macapp_term_mouseDragged";
const TERM_RMOUSE_DOWN_SYMBOL: &str = "_mfb_macapp_term_rightMouseDown";
const TERM_RMOUSE_UP_SYMBOL: &str = "_mfb_macapp_term_rightMouseUp";
const TERM_RMOUSE_DRAGGED_SYMBOL: &str = "_mfb_macapp_term_rightMouseDragged";
const TERM_OMOUSE_DOWN_SYMBOL: &str = "_mfb_macapp_term_otherMouseDown";
const TERM_OMOUSE_UP_SYMBOL: &str = "_mfb_macapp_term_otherMouseUp";
const TERM_OMOUSE_DRAGGED_SYMBOL: &str = "_mfb_macapp_term_otherMouseDragged";
const TERM_MOUSE_MOVED_SYMBOL: &str = "_mfb_macapp_term_mouseMoved";
const TERM_SCROLL_WHEEL_SYMBOL: &str = "_mfb_macapp_term_scrollWheel";
const CANVAS_MOUSE_DOWN_SYMBOL: &str = "_mfb_macapp_canvas_mouseDown";
const CANVAS_MOUSE_UP_SYMBOL: &str = "_mfb_macapp_canvas_mouseUp";
const CANVAS_MOUSE_DRAGGED_SYMBOL: &str = "_mfb_macapp_canvas_mouseDragged";
const CANVAS_RMOUSE_DOWN_SYMBOL: &str = "_mfb_macapp_canvas_rightMouseDown";
const CANVAS_RMOUSE_UP_SYMBOL: &str = "_mfb_macapp_canvas_rightMouseUp";
const CANVAS_RMOUSE_DRAGGED_SYMBOL: &str = "_mfb_macapp_canvas_rightMouseDragged";
const CANVAS_OMOUSE_DOWN_SYMBOL: &str = "_mfb_macapp_canvas_otherMouseDown";
const CANVAS_OMOUSE_UP_SYMBOL: &str = "_mfb_macapp_canvas_otherMouseUp";
const CANVAS_OMOUSE_DRAGGED_SYMBOL: &str = "_mfb_macapp_canvas_otherMouseDragged";
const CANVAS_MOUSE_MOVED_SYMBOL: &str = "_mfb_macapp_canvas_mouseMoved";
const CANVAS_SCROLL_SYMBOL: &str = "_mfb_macapp_canvas_scrollWheel";
/// plan-172-J: the canvas view's two publish-only IMPs. `TermView` has neither.
const CANVAS_MOUSE_ENTERED_SYMBOL: &str = "_mfb_macapp_canvas_mouseEntered";
const CANVAS_MOUSE_EXITED_SYMBOL: &str = "_mfb_macapp_canvas_mouseExited";
const CLASS_NS_COLOR: &str = "_OBJC_CLASS_$_NSColor";
const CLASS_NS_MUTABLE_DICTIONARY: &str = "_OBJC_CLASS_$_NSMutableDictionary";
const CLASS_NS_NUMBER: &str = "_OBJC_CLASS_$_NSNumber";
const CLASS_NS_LAYOUT_MANAGER: &str = "_OBJC_CLASS_$_NSLayoutManager";
/// `void NSRectFill(NSRect)` — fills the rect (passed in d0..d3) with the current
/// graphics-context colour. An AppKit C function, not an Obj-C method.
const NS_RECT_FILL: &str = "_NSRectFill";
/// `void NSRectClip(NSRect)` — intersects the graphics context's clip with the rect
/// (d0..d3). `drawRect:` bounds every cell it paints to the grid with it (bug-1332).
const NS_RECT_CLIP: &str = "_NSRectClip";
const STR_TERMVIEW_CLASS_NAME: (&str, &str) = ("_mfb_macapp_str_termviewClassName", "TermView");
/// Obj-C method type encodings: `drawRect:` is `void (id, SEL, NSRect)`,
/// `isFlipped` is `BOOL (id, SEL)`.
const STR_DRAW_RECT_TYPES: (&str, &str) = ("_mfb_macapp_str_drawRectTypes", "v@:{CGRect=dddd}");
const STR_IS_FLIPPED_TYPES: (&str, &str) = ("_mfb_macapp_str_isFlippedTypes", "c@:");
/// Obj-C method type encoding for `void (id, SEL, NSSize)` — the `setFrameSize:`
/// resize hook (NSSize = two doubles).
const STR_SET_FRAME_SIZE_TYPES: (&str, &str) =
    ("_mfb_macapp_str_setFrameSizeTypes", "v@:{CGSize=dd}");

/// Associated-object keys (their unique addresses) under which the bootstrap
/// stashes the window, the transcript scroll view, and the TermView on NSApp so
/// the worker-thread `term::` helpers can reach them (plan-01-term.md §6.3).
const WINDOW_ASSOC_KEY: &str = "_mfb_macapp_window_key";
const SCROLLVIEW_ASSOC_KEY: &str = "_mfb_macapp_scrollview_key";
const TERMVIEW_ASSOC_KEY: &str = "_mfb_macapp_termview_key";
/// Associated-object key (its address) under which the TermView's `calloc`'d
/// grid-state struct is attached to the view (OBJC_ASSOCIATION_ASSIGN — the
/// runtime never messages it, it is a plain C buffer). This avoids the
/// `objc_allocateClassPair` extra-bytes / `object_getIndexedIvars` path, whose
/// storage is not reliably backed for these runtime-synthesized classes.
const TVSTATE_ASSOC_KEY: &str = "_mfb_macapp_termstate_key";

/// TermView grid-state struct (a `calloc`'d buffer attached via
/// [`TVSTATE_ASSOC_KEY`]). Twelve 8-byte fields = 96 bytes.
const TV_CELLS_OFFSET: usize = 0; // TermCell* heap grid (rows*cols cells)
const TV_ROWS_OFFSET: usize = 8; // i64 row count
const TV_COLS_OFFSET: usize = 16; // i64 column count
const TV_CURSOR_ROW_OFFSET: usize = 24; // i64 cursor row (0-based)
const TV_CURSOR_COL_OFFSET: usize = 32; // i64 cursor column (0-based)
const TV_CELL_W_OFFSET: usize = 40; // f64 cell width in points
const TV_CELL_H_OFFSET: usize = 48; // f64 cell height in points
const TV_CURSOR_VISIBLE_OFFSET: usize = 56; // i64 cursor-visible flag
                                            // Current attributes applied to cells as they are written (the app-mode mirror of
                                            // the term-state global; readable from the main-thread write/draw path).
const TV_CUR_FG_OFFSET: usize = 64; // u32 packed r|g<<8|b<<16 (default white)
const TV_CUR_BG_OFFSET: usize = 72; // u32 packed (default black = 0)
const TV_CUR_BOLD_OFFSET: usize = 80; // i64 bold flag
const TV_CUR_UNDERLINE_OFFSET: usize = 88; // i64 underline flag
                                           // Draw-line parameters (term::drawHLine/drawVLine). The worker resolves the
                                           // LineStyle ordinal to a `unichar` glyph and parks these here before marshaling
                                           // `mfbDrawLine:` onto the main thread, which reads them, clamps the span to the
                                           // current grid, and stamps the glyph. Safe from the worker: only the scalar
                                           // fields are written (not the realloc-able `cells` pointer), and the
                                           // `waitUntilDone:YES` marshal serialises them with the main-thread read.
const TV_DRAW_GLYPH_OFFSET: usize = 96; // u32 unichar (resolved by the worker)
const TV_DRAW_FIXED_OFFSET: usize = 104; // i64 fixed line coordinate (raw)
const TV_DRAW_LO_OFFSET: usize = 112; // i64 span endpoint A (raw, either order)
const TV_DRAW_HI_OFFSET: usize = 120; // i64 span endpoint B (raw, either order)
const TV_DRAW_HORIZ_OFFSET: usize = 128; // i64 1 = horizontal, 0 = vertical
                                         // term::drawBox parameters. The worker resolves the LineStyle ordinal to the six
                                         // box glyphs (edges + corners, as unichars) and parks them plus the two raw
                                         // corner points here before marshaling mfbDrawBox:; the main-thread IMP
                                         // normalises the points, clamps each edge/corner to the grid, and stamps.
const TV_BOX_HG_OFFSET: usize = 136; // u32 horizontal edge glyph
const TV_BOX_VG_OFFSET: usize = 144; // u32 vertical edge glyph
const TV_BOX_CTL_OFFSET: usize = 152; // u32 top-left corner
const TV_BOX_CTR_OFFSET: usize = 160; // u32 top-right corner
const TV_BOX_CBL_OFFSET: usize = 168; // u32 bottom-left corner
const TV_BOX_CBR_OFFSET: usize = 176; // u32 bottom-right corner
const TV_BOX_X1_OFFSET: usize = 184; // i64 point 1 column (raw)
const TV_BOX_Y1_OFFSET: usize = 192; // i64 point 1 row (raw)
const TV_BOX_X2_OFFSET: usize = 200; // i64 point 2 column (raw)
const TV_BOX_Y2_OFFSET: usize = 208; // i64 point 2 row (raw)
                                     // term::fillRect parameters. The worker resolves the FillStyle ordinal to the
                                     // block/shade glyph (unichar) and parks it plus the two raw corner points here
                                     // before marshaling mfbFillRect:; the IMP normalises/clamps and fills.
const TV_FILL_GLYPH_OFFSET: usize = 216; // u32 fill glyph
const TV_FILL_X1_OFFSET: usize = 224; // i64 point 1 column (raw)
const TV_FILL_Y1_OFFSET: usize = 232; // i64 point 1 row (raw)
const TV_FILL_X2_OFFSET: usize = 240; // i64 point 2 column (raw)
const TV_FILL_Y2_OFFSET: usize = 248; // i64 point 2 row (raw)
                                      // term::drawGlyph parameters: the code point (unichar) and its cell.
const TV_GLYPH_G_OFFSET: usize = 256; // u32 unichar
const TV_GLYPH_X_OFFSET: usize = 264; // i64 column
const TV_GLYPH_Y_OFFSET: usize = 272; // i64 row
                                      // term::drawText parameters: the start cell (the text itself is passed as the
                                      // NSString `withObject:` argument, like mfbWriteString:).
const TV_TEXT_X_OFFSET: usize = 280; // i64 start column
const TV_TEXT_Y_OFFSET: usize = 288; // i64 row
                                     // plan-70-D Phase 2: per-cell EGC pool base (a calloc'd byte arena, rows*cols
                                     // slots of APP_POOL_BYTES_PER_CELL each; cell i's slot = base + i*POOL). 0 when
                                     // unallocated. Position-indexed like the console pool, so scroll/resize shift it
                                     // in lockstep with the cells.
const TV_POOL_OFFSET: usize = 296; // TermCell-parallel EGC pool base (u8* heap)
/// planning/term.md #11: cached "window was resized" flag. Set to 1 by the
/// `setFrameSize:` IMP on a genuine grid-dimension change and read-and-cleared by
/// `term::didResize()`. calloc-zeroed with the rest of TVSTATE, so it reads false
/// until the first real resize.
const TV_DID_RESIZE_OFFSET: usize = 304; // i64 did-resize flag
                                         // The front buffer: the last PRESENTED frame, which is all `drawRect:` ever paints.
                                         // The program draws into `TV_CELLS`/`TV_POOL` one marshaled call at a time, and
                                         // AppKit may run a display pass between any two of them — painting that grid
                                         // directly showed every `term::clear` of a redraw loop as a blank frame. So
                                         // `mfbPresent:` (the `term::sync` / `io::flush` present) copies the back grid
                                         // here on the main thread and only then requests the redraw: the surface's
                                         // retained, double-buffered contract, as the console backend keeps it. The front
                                         // carries its own dimensions because `setFrameSize:` resizes the back grid
                                         // between presents; `drawRect:` keeps painting the old frame until the next one.
const TV_FRONT_CELLS_OFFSET: usize = 312; // TermCell* last presented grid (0 = none yet)
const TV_FRONT_POOL_OFFSET: usize = 320; // EGC pool of the last presented grid
const TV_FRONT_ROWS_OFFSET: usize = 328; // i64 rows of the front grid
const TV_FRONT_COLS_OFFSET: usize = 336; // i64 columns of the front grid
const TV_STATE_SIZE: usize = 344;
// A multi-scalar grapheme cluster (combining sequence, ZWJ emoji family, flag)
// whose UTF-8 exceeds the 3 bytes that fit... no: the cell glyph is a u32
// codepoint, so a cluster of >1 scalar is stored in the cell's pool slot. 64
// covers a base + long combining run / a 4-emoji ZWJ family (25 bytes UTF-8).
const APP_POOL_BYTES_PER_CELL: usize = 64;
// Glyph-word tag for a pooled cell: top byte 0xC0, low 24 bits the UTF-8 byte
// length in the slot. A codepoint is <= U+10FFFF (top byte <= 0x10), so 0xC0 never
// collides; APP_WIDE_TRAIL (0xFFFF_FFFF) is distinct and handled first.
const APP_GLYPH_POOLED_TAG: &str = "3221225472"; // 0xC000_0000
const APP_GLYPH_POOLED_LEN_MASK: &str = "16777215"; // 0x00FF_FFFF
/// Default foreground packed value (white), shared by term_init and the helpers.
const TERM_DEFAULT_FG_PACKED: &str = "16777215";

/// TermCell layout (16 bytes): a unichar glyph plus packed fg/bg colours and the
/// bold/underline flags. Mirrors the reference `.m` cell (plan §6.3).
const CELL_SIZE: usize = 16;
// Cell field offsets, consumed by the TermView write/render path
// (`term_view.rs`).
const CELL_GLYPH_OFFSET: usize = 0; // u32 Unicode scalar (0 / space = blank; plan-70-D: astral-capable)
const CELL_FG_OFFSET: usize = 4; // u32 packed r|g<<8|b<<16
const CELL_BG_OFFSET: usize = 8; // u32 packed r|g<<8|b<<16
const CELL_BOLD_OFFSET: usize = 12; // u8
const CELL_UNDERLINE_OFFSET: usize = 13; // u8
                                         // plan-70-D: display width (0/1/2) of the cell's scalar, from A's charwidth table.
const CELL_WIDTH_OFFSET: usize = 14; // u8
                                     // A wide scalar occupies its primary cell (width 2) plus this wide-trailing
                                     // sentinel in the next column; drawRect skips it. 0xFFFF_FFFF is not a valid
                                     // Unicode scalar (max U+10FFFF), so it never collides with a real glyph.
const APP_WIDE_TRAIL: &str = "4294967295";

/// Initial TermView frame (matches the window content rect set in the bootstrap).
const TERM_VIEW_WIDTH: u32 = 900;
const TERM_VIEW_HEIGHT: u32 = 640;

// Term-state global: the writable TUI-mode slots in the worker's program-entry
// frame, reached off the pinned arena-state register (plan-01-term.md §6.2). The
// app `term::on`/`term::off` helpers update the same slots the console backend
// does so `isOn`, the §4.2.1 gate, and auto-restore stay backend-uniform.
const TERM_ARENA_STATE_REG: Reg = abi::LOCAL[0];
/// Internal helper symbols for the synthesized surface.
const TERM_VIEW_DRAW_RECT_SYMBOL: &str = "_mfb_macapp_term_drawRect";
const TERM_VIEW_IS_FLIPPED_SYMBOL: &str = "_mfb_macapp_term_isFlipped";
const TERM_INIT_SYMBOL: &str = "_mfb_macapp_term_init";
const TERM_CLEAR_SYMBOL: &str = "_mfb_macapp_term_clear";
/// IMP for the TermView `mfbPresent:` main-thread present.
const TERM_PRESENT_SYMBOL: &str = "_mfb_macapp_term_present";
const TERM_SCROLL_SYMBOL: &str = "_mfb_macapp_term_scroll";
/// IMP for the TermView `setFrameSize:` override (grid resize on window resize).
const TERM_SET_FRAME_SIZE_SYMBOL: &str = "_mfb_macapp_term_setFrameSize";

const CLASS_NS_OBJECT: &str = "_OBJC_CLASS_$_NSObject";
const CLASS_NS_APPLICATION: &str = "_OBJC_CLASS_$_NSApplication";
const CLASS_NS_WINDOW: &str = "_OBJC_CLASS_$_NSWindow";
const CLASS_NS_STRING: &str = "_OBJC_CLASS_$_NSString";
const CLASS_NS_MUTABLE_STRING: &str = "_OBJC_CLASS_$_NSMutableString";
const CLASS_NS_DICTIONARY: &str = "_OBJC_CLASS_$_NSDictionary";
const CLASS_NS_ATTRIBUTED_STRING: &str = "_OBJC_CLASS_$_NSAttributedString";
const CLASS_NS_SCROLL_VIEW: &str = "_OBJC_CLASS_$_NSScrollView";
const CLASS_NS_TEXT_VIEW: &str = "_OBJC_CLASS_$_NSTextView";
const CLASS_NS_FONT: &str = "_OBJC_CLASS_$_NSFont";
const CLASS_NS_MENU: &str = "_OBJC_CLASS_$_NSMenu";
const CLASS_NS_MENU_ITEM: &str = "_OBJC_CLASS_$_NSMenuItem";

const LIB_OBJC: &str = "libobjc";
const LIB_APPKIT: &str = "AppKit";
const LIB_FOUNDATION: &str = "Foundation";
const LIB_SYSTEM: &str = "libSystem";

/// Persistent (callee-saved) registers held across the external calls in `_main`.
const REG_APP: Reg = abi::LOCAL[0]; // NSApplication instance
const REG_WINDOW: Reg = abi::LOCAL[1]; // NSWindow instance
const REG_SCRATCH_OBJ: Reg = abi::LOCAL[2]; // transient object (class / NSString)
const REG_HEADLESS: Reg = abi::LOCAL[3]; // getenv("MFB_HEADLESS") result

// `_main` stack frame: [sp+0]=argc, [sp+8]=argv (worker arg block),
// [sp+16]=pthread_t, [sp+24..32]=input pipe fds (read, write),
// [sp+32..96]=the program thread's `pthread_attr_t` (bug-803).
const FRAME_SIZE: usize = 96;
const OFF_ARGC: usize = 0;
const OFF_ARGV: usize = 8;
const OFF_TID: usize = 16;
const OFF_PIPE: usize = 24;
const OFF_ATTR: usize = 32;

/// Small instruction/relocation accumulator that records every relocation under
/// a single `from` symbol, keeping the objc_msgSend boilerplate compact.
struct Asm {
    from: String,
    ins: Vec<CodeInstruction>,
    rel: Vec<CodeRelocation>,
}

impl Asm {
    fn new(from: &str) -> Self {
        Asm {
            from: from.to_string(),
            ins: Vec::new(),
            rel: Vec::new(),
        }
    }

    fn push(&mut self, instruction: CodeInstruction) {
        self.ins.push(instruction);
    }

    /// `bl <symbol>` to an external (imported) function.
    fn call_external(&mut self, symbol: &str, library: &str) {
        self.ins.push(abi::branch_link(symbol));
        self.rel.push(CodeRelocation {
            from: self.from.clone(),
            to: symbol.to_string(),
            kind: RelocIntent::Call,
            binding: "external".to_string(),
            library: Some(library.to_string()),
        });
    }

    /// `bl <symbol>` to an internal text symbol.
    fn call_internal(&mut self, symbol: &str) {
        self.ins.push(abi::branch_link(symbol));
        self.rel.push(CodeRelocation {
            from: self.from.clone(),
            to: symbol.to_string(),
            kind: RelocIntent::Call,
            binding: "internal".to_string(),
            library: None,
        });
    }

    /// Load the address of an internal data (or text) symbol into `dst`
    /// (`adrp`/`add`). The linker resolves the symbol's own vmaddr.
    fn local_address(&mut self, dst: impl Into<Reg>, symbol: &str) {
        let dst = dst.into();
        self.ins.push(
            CodeInstruction::new("adrp")
                .field("dst", &dst)
                .field("symbol", symbol),
        );
        self.ins.push(
            CodeInstruction::new("add_pageoff")
                .field("dst", &dst)
                .field("src", &dst)
                .field("symbol", symbol),
        );
        for kind in [RelocIntent::DataAddrHi, RelocIntent::DataAddrLo] {
            self.rel.push(CodeRelocation {
                from: self.from.clone(),
                to: symbol.to_string(),
                kind,
                binding: "data".to_string(),
                library: None,
            });
        }
    }

    /// Load an external data symbol's value into `dst`: `adrp`/`add` resolves the
    /// symbol's GOT slot address, then `ldr` dereferences it. Used for the
    /// `_OBJC_CLASS_$_*` class pointers (binds + force-loads the framework).
    fn external_data(&mut self, dst: impl Into<Reg>, symbol: &str, library: &str) {
        let dst = dst.into();
        self.ins.push(
            CodeInstruction::new("adrp")
                .field("dst", &dst)
                .field("symbol", symbol),
        );
        self.ins.push(
            CodeInstruction::new("add_pageoff")
                .field("dst", &dst)
                .field("src", &dst)
                .field("symbol", symbol),
        );
        for kind in [RelocIntent::GotLoadHi, RelocIntent::GotLoadLo] {
            self.rel.push(CodeRelocation {
                from: self.from.clone(),
                to: symbol.to_string(),
                kind,
                binding: "external".to_string(),
                library: Some(library.to_string()),
            });
        }
        self.ins.push(abi::load_u64(&dst, &dst, 0));
    }

    /// Resolve `selector_symbol`'s SEL via `sel_registerName`, leaving it in the
    /// second argument register (`x1`). Clobbers the first (`x0`). Spelled with
    /// role tokens (realized x0/x1 at the selection seam) because some callers'
    /// sequences are injected into shared helper bodies, which the plan-34-D
    /// stream guard requires to be token-pure.
    fn load_selector(&mut self, selector_symbol: &str) {
        self.local_address(abi::mfb_arg(0), selector_symbol);
        self.call_external("_sel_registerName", LIB_OBJC);
        self.push(abi::move_register(abi::mfb_arg(1), abi::mfb_return(0)));
    }
}

/// Emit the macOS app-mode `_main` bootstrap plus the worker shim. The standard
/// program entry is emitted separately by the shared lowering under
/// [`crate::codegen::error::constants::MACAPP_PROGRAM_SYMBOL`].
pub(crate) fn emit_app_program_entry(spec: &AppEntrySpec) -> Result<Vec<CodeFunction>, String> {
    let mut functions = vec![
        emit_main_bootstrap(
            spec.initial_mode,
            spec.uses_canvas,
            spec.uses_mouse,
            spec.uses_window,
        ),
        emit_worker_shim(spec),
        emit_append_helper(),
        emit_finish_helper(spec.uses_term, spec.debug_hooks),
    ];
    if spec.debug_hooks {
        functions.push(emit_transcript_dump_helper());
    }
    functions.extend([
        emit_should_terminate_helper(spec.initial_mode == PresentationMode::None),
        emit_close_request_helper(),
        emit_did_finish_launching_helper(),
        emit_key_down_helper(),
        // bug-699: the shared key translator and the raw-mode keyUp: IMP.
        keys::emit_key_inject_helper(),
        keys::emit_key_up_helper(),
        // term:: synthesized TermView surface (plan-01-term.md §6.3, Phase 4-5).
        emit_term_view_is_flipped(),
        emit_term_view_draw_rect(),
        emit_term_init_helper(),
        emit_term_clear_helper(),
        emit_term_present_helper(),
        emit_term_scroll_helper(),
        emit_term_write_string_helper(spec.uses_term),
        emit_term_draw_line_helper(),
        emit_term_draw_box_helper(),
        emit_term_fill_rect_helper(),
        emit_term_draw_glyph_helper(spec.uses_term),
        emit_term_draw_text_helper(spec.uses_term),
        emit_term_accepts_first_responder(),
        emit_term_key_down_helper(),
        emit_term_set_frame_size_helper(),
    ]);
    // plan-94-C: the mouse IMPs. `TermView`'s eleven are emitted only for a program
    // that uses the mouse members — each body loads `_mfb_rt_mouse_mode`, which is
    // itself emitted only then, so installing them unconditionally would leave every
    // other app binary naming an undefined symbol.
    //
    // plan-172-J: `MFBCanvasView`'s thirteen are emitted for every canvas program,
    // because they publish the pointer to the graphics state whether or not the
    // program asked for mouse events. Without the mouse members they name no mode word:
    // they publish and return (`emit_mouse_imp`).
    if spec.uses_mouse || spec.uses_canvas {
        functions.extend(mouse_view::emit_mouse_imps(
            spec.uses_canvas,
            spec.uses_mouse,
        ));
    }
    // The `app` window members' sync, marshal and fullscreen-tracking IMPs. Gated:
    // each names the process-global window data, emitted only for such a program.
    if spec.uses_window {
        functions.extend(window::emit_window_functions());
    }
    // plan-62-C Phase 2: the runtime `setMode` reconcile helpers are emitted only
    // for a program that can change mode (its static default is `None`, i.e. it
    // references `app::setMode`). A `Console`-default program never reconciles, so
    // it keeps its exact function list and native goldens.
    if spec.initial_mode == PresentationMode::None {
        functions.push(emit_reconcile_marshal_helper());
        functions.push(emit_reconcile_build_helper());
        // plan-98-A Phase 3: the `Canvas` arm's surface builder. Emitted alongside
        // the other reconcile helpers rather than behind a "does this program use
        // canvas mode?" test — the mode is a runtime value, so there is no static
        // answer to that question.
        functions.push(emit_reconcile_canvas_helper(
            spec.uses_canvas,
            spec.uses_mouse,
        ));
        // plan-98-A Phase 4: the canvas view's two method IMPs. Referenced by
        // `class_addMethod` inside the canvas builder, so they are emitted with it.
        functions.push(emit_canvas_accepts_first_responder());
        functions.push(emit_canvas_key_down_helper());
        functions.push(keys::emit_canvas_key_up_helper());
        functions.push(emit_reconcile_helper(spec.uses_window));
    }
    // plan-98-C Phase 3: the frame blit's worker-side marshal and its main-thread
    // apply. Gated on the program *drawing*, not on its start mode: reaching
    // `Mode.Canvas` requires `app::setMode` and so forces a `None` start, but the
    // converse does not hold — a `Console`-start program that merely mentions
    // `canvas::` still emits `canvas::blitSurface`, which calls these.
    if spec.uses_canvas {
        functions.push(emit_canvas_blit_helper());
        functions.push(emit_canvas_blit_apply_helper());
        functions.push(emit_canvas_set_frame_size_helper());
        // plan-98-E Phase 1: the Metal device/queue/pipeline setup. Same gate as
        // the blit for the same reason — `MFB_CANVAS_GPU=1` is a runtime choice,
        // so any program that draws must carry the code that choice would run.
        functions.push(metal::emit_metal_init());
        // bug-1087: the thread `canvas::metalBuild(0)` starts to run that setup off the
        // frame path.
        functions.push(metal::emit_metal_builder());
        functions.push(metal::emit_metal_draw(spec.debug_hooks));
        // bug-686 Phase 4: the direct present's main-thread layer bookkeeping — the
        // graphics-thread hop and the `mfbMetalLayer:` IMP it lands in.
        functions.push(metal::emit_metal_layer_sync());
        functions.push(metal::emit_metal_layer_apply(spec.debug_hooks));
        // plan-155-A: the display-rate publish and its screen-change IMP.
        functions.extend(display::emit_display_functions());
    }
    Ok(functions)
}

/// plan-98-C Phase 3: the worker-side `canvas::blitSurface` seam.
///
/// The caller has already staged the frame pointer, width and height in the MFB
/// argument registers, which is exactly the calling convention
/// [`emit_canvas_blit_helper`] expects — so this is a plain call, with none of the
/// argument reloading the mode reconcile needs.
pub(crate) fn emit_canvas_blit_seam(
    from_symbol: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    instructions.push(abi::branch_link(CANVAS_BLIT_SYMBOL));
    relocations.push(CodeRelocation {
        from: from_symbol.to_string(),
        to: CANVAS_BLIT_SYMBOL.to_string(),
        kind: RelocIntent::Call,
        binding: "internal".to_string(),
        library: None,
    });
}

/// plan-98-E Phase 1: call the Metal setup, leaving 1/0 in `c_return(0)`.
///
/// A plain call: the caller (`canvas::metalBuild`) has put the place argument in
/// `c_arg(0)` (bug-1087), and `_mfb_macapp_metal_init` claims and starts the build at
/// most once, so a second call is a load.
pub(crate) fn emit_metal_init_seam(
    from_symbol: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    instructions.push(abi::branch_link(metal::METAL_INIT_SYMBOL));
    relocations.push(CodeRelocation {
        from: from_symbol.to_string(),
        to: metal::METAL_INIT_SYMBOL.to_string(),
        kind: RelocIntent::Call,
        binding: "internal".to_string(),
        library: None,
    });
}

/// plan-98-E Phase 1: call the Metal frame renderer.
///
/// The caller has already staged the surface payload, its dimensions, the geometry
/// payload, the draw-order offsets and their count in the MFB argument registers —
/// the same shape `canvas::blitSurface` uses, and for the same reason: the helper is
/// a plain function with a fixed contract, so the seam is one call.
pub(crate) fn emit_metal_draw_seam(
    from_symbol: &str,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    instructions.push(abi::branch_link(metal::METAL_DRAW_SYMBOL));
    relocations.push(CodeRelocation {
        from: from_symbol.to_string(),
        to: metal::METAL_DRAW_SYMBOL.to_string(),
        kind: RelocIntent::Call,
        binding: "internal".to_string(),
        library: None,
    });
}

/// plan-62-C Phase 2: the worker-side `app::setMode` reconcile seam. `setMode` has
/// already stored the new mode into the presentation slot; this reloads it into the
/// first argument register and calls the marshal helper (which hops to the main
/// thread to reconcile the window). Emitted into the `_mfb_rt_app_app_setMode`
/// helper body via `CodegenPlatform::emit_app_mode_reconcile`.
pub(crate) fn emit_reconcile_seam(
    from_symbol: &str,
    presentation_mode_offset: usize,
    instructions: &mut Vec<CodeInstruction>,
    relocations: &mut Vec<CodeRelocation>,
) {
    instructions.push(abi::load_u64(
        abi::mfb_arg(0),
        crate::codegen::error::constants::ARENA_STATE_REGISTER,
        presentation_mode_offset,
    ));
    instructions.push(abi::branch_link(RECONCILE_MARSHAL_SYMBOL));
    relocations.push(CodeRelocation {
        from: from_symbol.to_string(),
        to: RECONCILE_MARSHAL_SYMBOL.to_string(),
        kind: RelocIntent::Call,
        binding: "internal".to_string(),
        library: None,
    });
}

/// Build `[NSString stringWithUTF8String:<cstr>]` into `x0`. `class_tmp` is a
/// callee-saved scratch register (free at the call site) used for the class.
fn build_nsstring_from_cstring(asm: &mut Asm, class_tmp: Reg, cstr_symbol: &str) {
    asm.external_data(class_tmp, CLASS_NS_STRING, LIB_FOUNDATION);
    asm.load_selector(SEL_STRING_WITH_UTF8.0);
    asm.local_address(abi::c_arg(2), cstr_symbol);
    asm.push(abi::move_register(abi::c_arg(0), class_tmp));
    asm.call_external("_objc_msgSend", LIB_OBJC);
}

/// Vreg-body twin of [`build_nsstring_from_cstring`] (plan-101): the same
/// `[NSString stringWithUTF8String:<cstr>]` sequence with the result in
/// `mfb_return(0)`, spelled with role tokens so a vreg-finalized `abi_function`
/// body (io's `write`) can append it — raw `x0`/`x2` would trip the plan-34-D
/// stream guard. `class_tmp` is a scratch register the caller supplies (dead after
/// the call). The raw-register form stays for the standalone app bodies
/// (bootstrap / term_view / term-setter helpers), whose native goldens it keeps
/// byte-identical.
fn build_nsstring_from_cstring_vreg(asm: &mut Asm, class_tmp: impl Into<Reg>, cstr_symbol: &str) {
    let class_tmp = class_tmp.into();
    asm.external_data(&class_tmp, CLASS_NS_STRING, LIB_FOUNDATION);
    asm.load_selector(SEL_STRING_WITH_UTF8.0);
    asm.local_address(abi::mfb_arg(2), cstr_symbol);
    asm.push(abi::move_register(abi::mfb_arg(0), &class_tmp));
    asm.call_external("_objc_msgSend", LIB_OBJC);
}

/// Materialize a small non-negative integer as a double in `dst` (an FP
/// register): `movz` the value into a scratch GPR, then `scvtf`.
fn emit_double_immediate(asm: &mut Asm, dst: Reg, value: u32) {
    asm.push(abi::move_immediate(
        abi::SCRATCH[0],
        "Integer",
        &value.to_string(),
    ));
    asm.push(abi::signed_convert_to_float_d(dst, abi::SCRATCH[0]));
}

/// Read-only C-string data objects (selectors, window title, env-var name) the
/// bootstrap references. NUL-terminated raw bytes, mirroring the TLS helpers.
/// The always-emitted app-mode C strings (selectors, class names, type
/// encodings).
///
/// `uses_mouse` adds the nineteen plan-94-C mouse selectors. They are gated
/// rather than folded in for the reason the escape table was trimmed to two
/// entries (bug-326-A21): a data object nothing references still lands in the
/// binary, and nineteen dead strings in every app program that never touches the
/// mouse is exactly that bug again — which the app fixtures' goldens caught.
pub(crate) fn app_mode_data_objects(
    debug_hooks: bool,
    uses_mouse: bool,
    uses_canvas: bool,
) -> Vec<CodeDataObject> {
    let mut objects: Vec<CodeDataObject> = [
        SEL_SHARED_APPLICATION,
        SEL_SET_ACTIVATION_POLICY,
        SEL_ALLOC,
        SEL_RELEASE,
        SEL_INIT_WINDOW,
        SEL_STRING_WITH_UTF8,
        SEL_SET_TITLE,
        SEL_MAKE_KEY_AND_ORDER_FRONT,
        SEL_ACTIVATE,
        SEL_RUN,
        STR_TITLE,
        STR_HEADLESS_ENV,
        // Phase 4 transcript output.
        SEL_CONTENT_VIEW,
        SEL_INIT_FRAME,
        SEL_SET_EDITABLE,
        SEL_SET_SELECTABLE,
        SEL_SET_DOCUMENT_VIEW,
        SEL_SET_HAS_VSCROLLER,
        SEL_SET_AUTORESIZING_MASK,
        SEL_ADD_SUBVIEW,
        SEL_TEXT_STORAGE,
        SEL_APPEND_ATTRIBUTED,
        SEL_DICTIONARY_WITH_OBJECT,
        SEL_INIT_WITH_STRING_ATTRS,
        SEL_PERFORM_ON_MAIN,
        SEL_INIT_WITH_BYTES,
        STR_STDERR_PREFIX,
        STR_NEWLINE,
        // Phase 4a shutdown / app delegate.
        SEL_INIT,
        SEL_SET_DELEGATE,
        SEL_APP_SHOULD_TERMINATE,
        SEL_APP_SHOULD_QUIT,
        SEL_WINDOW_SHOULD_CLOSE,
        SEL_APP_DID_FINISH_LAUNCHING,
        STR_DELEGATE_CLASS,
        STR_DELEGATE_TYPES,
        STR_QUIT_REPLY_TYPES,
        STR_EXIT_PREFIX,
        // Monospaced font + application menu.
        SEL_USER_FIXED_FONT,
        SEL_FONT_WITH_NAME,
        STR_MENLO_FONT,
        SEL_SET_FONT,
        SEL_ADD_ITEM,
        SEL_SET_ACTION,
        SEL_SET_KEY_EQUIVALENT,
        SEL_SET_SUBMENU,
        SEL_SET_MAIN_MENU,
        SEL_TERMINATE,
        STR_QUIT,
        STR_QUIT_KEY,
        // Terminal-style input (keyDown: on the transcript view).
        SEL_UTF8_STRING,
        SEL_MAKE_FIRST_RESPONDER,
        SEL_KEY_DOWN,
        SEL_CHARACTERS,
        SEL_LENGTH,
        SEL_CHAR_AT_INDEX,
        SEL_RANGE_COMPOSED,
        SEL_GET_CHARACTERS,
        SEL_APPEND_STRING,
        SEL_SET_STRING,
        SEL_DELETE_RANGE,
        SEL_STRING,
        STR_TEXTVIEW_CLASS,
        STR_INPUT_TYPES,
        STR_EMPTY,
        keys::KEY_SELECTORS[0],
        keys::KEY_SELECTORS[1],
        keys::KEY_SELECTORS[2],
        keys::KEY_SELECTORS[3],
        // Terminal size (io.terminalSize).
        SEL_ENCLOSING_SCROLL_VIEW,
        SEL_CONTENT_SIZE,
        SEL_MAX_ADVANCEMENT,
        SEL_LAYOUT_MANAGER,
        SEL_DEFAULT_LINE_HEIGHT,
        // term:: synthesized TermView surface (plan-01-term.md §6.3, Phase 4-5).
        SEL_DRAW_RECT,
        SEL_IS_FLIPPED,
        SEL_SET_CONTENT_VIEW,
        SEL_COLOR_WITH_RGBA,
        SEL_SET,
        SEL_WHITE_COLOR,
        SEL_BLACK_COLOR,
        SEL_DRAW_AT_POINT,
        SEL_STRING_WITH_CHARS,
        SEL_DICTIONARY,
        SEL_SET_OBJECT_FOR_KEY,
        SEL_REMOVE_OBJECT_FOR_KEY,
        SEL_NUMBER_WITH_INT,
        SEL_NUMBER_WITH_DOUBLE,
        SEL_SET_NEEDS_DISPLAY,
        SEL_DISPLAY,
        SEL_SET_FRAME_SIZE,
        SEL_MFB_WRITE_STRING,
        SEL_MFB_CLEAR,
        SEL_MFB_PRESENT,
        SEL_MFB_DRAW_LINE,
        SEL_MFB_DRAW_BOX,
        SEL_MFB_FILL_RECT,
        SEL_MFB_DRAW_GLYPH,
        SEL_MFB_DRAW_TEXT,
        SEL_ACCEPTS_FIRST_RESPONDER,
        STR_TERMVIEW_CLASS_NAME,
        STR_DRAW_RECT_TYPES,
        STR_IS_FLIPPED_TYPES,
        STR_SET_FRAME_SIZE_TYPES,
        STR_WRITE_STRING_TYPES,
    ]
    .iter()
    .map(|(symbol, text)| CodeDataObject {
        symbol: (*symbol).to_string(),
        kind: "raw".to_string(),
        layout: "C string (NUL-terminated)".to_string(),
        align: 1,
        size: text.len() + 1,
        value: hex_cstring(text),
    })
    .collect();
    // A `--debug` build's transcript readback names its variable. A normal build has
    // no reader, so it has no name either.
    if debug_hooks {
        let (symbol, text) = STR_TRANSCRIPT_DUMP_ENV;
        objects.push(CodeDataObject {
            symbol: symbol.to_string(),
            kind: "raw".to_string(),
            layout: "C string (NUL-terminated)".to_string(),
            align: 1,
            size: text.len() + 1,
            value: hex_cstring(text),
        });
    }
    // A `--debug` build's Metal renderer profiles itself, and asks the command buffer
    // two things a normal build's never does.
    if debug_hooks && uses_canvas {
        for (symbol, text) in metal::metal_profile_data_objects() {
            objects.push(CodeDataObject {
                symbol: symbol.to_string(),
                kind: "raw".to_string(),
                layout: "C string (NUL-terminated)".to_string(),
                align: 1,
                size: text.len() + 1,
                value: hex_cstring(text),
            });
        }
    }
    // The transcript NSTextView is stored as an associated object on NSApp keyed
    // by the address of this 1-byte read-only symbol (objc-runtime-managed
    // per-process storage; see ASSOC_KEY).
    for key in [
        ASSOC_KEY,
        PIPE_ASSOC_KEY,
        INPUT_LINE_KEY,
        INPUT_MODE_KEY,
        WINDOW_ASSOC_KEY,
        SCROLLVIEW_ASSOC_KEY,
        TERMVIEW_ASSOC_KEY,
        TVSTATE_ASSOC_KEY,
        ARG_ASSOC_KEY,
    ] {
        objects.push(CodeDataObject {
            symbol: key.to_string(),
            kind: "raw".to_string(),
            layout: "associated-object key (unique address)".to_string(),
            align: 1,
            size: 1,
            value: "00".to_string(),
        });
    }
    // plan-98-D Phase 2: the delegate pointer the graphics thread reads instead of
    // asking `NSApp` (main-thread-only). Emitted with the always-on set because the
    // bootstrap *writes* it unconditionally — gating it on the canvas set left every
    // non-canvas app program storing into a symbol that was never emitted.
    objects.push(CodeDataObject {
        symbol: DELEGATE_GLOBAL_SYM.to_string(),
        kind: "raw".to_string(),
        layout: "mfb.macapp.delegate.v1 { u64 delegate }".to_string(),
        align: 8,
        size: 8,
        value: "0000000000000000".to_string(),
    });
    // plan-94-C: the mouse selectors, only for a program that installs the IMPs --
    // which since plan-172-J is one that uses the mouse members (`TermView`'s IMPs)
    // or the canvas (`MFBCanvasView`'s, which publish the pointer). Three lists,
    // because a string nothing names is still in the binary (bug-326-A21).
    let mut mouse_selectors: Vec<(&str, &str)> = Vec::new();
    if uses_mouse || uses_canvas {
        mouse_selectors.extend([
            SEL_LOCATION_IN_WINDOW,
            SEL_CONVERT_POINT_FROM_VIEW,
            // `SEL_MODIFIER_FLAGS` is not listed: `keys::KEY_SELECTORS` already
            // emits it for every app program, and a second copy would define
            // the symbol twice.
            SEL_MOUSE_DOWN,
            SEL_MOUSE_UP,
            SEL_MOUSE_DRAGGED,
            SEL_RIGHT_MOUSE_DOWN,
            SEL_RIGHT_MOUSE_UP,
            SEL_RIGHT_MOUSE_DRAGGED,
            SEL_OTHER_MOUSE_DOWN,
            SEL_OTHER_MOUSE_UP,
            SEL_OTHER_MOUSE_DRAGGED,
            SEL_MOUSE_MOVED,
            SEL_SCROLL_WHEEL,
            SEL_INIT_TRACKING,
            SEL_ADD_TRACKING_AREA,
        ]);
    }
    if uses_mouse {
        // Only a REPORTING wheel IMP reads the scroll delta.
        mouse_selectors.push(SEL_DELTA_Y);
    }
    if uses_canvas {
        mouse_selectors.extend([
            SEL_MOUSE_ENTERED,
            SEL_MOUSE_EXITED,
            SEL_PRESSED_MOUSE_BUTTONS,
        ]);
    }
    {
        for (symbol, text) in mouse_selectors {
            objects.push(CodeDataObject {
                symbol: symbol.to_string(),
                kind: "raw".to_string(),
                layout: "C string (NUL-terminated)".to_string(),
                align: 1,
                size: text.len() + 1,
                value: text
                    .bytes()
                    .chain(std::iter::once(0))
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
            });
        }
    }
    objects
}

/// plan-62-C Phase 2 / plan-98-A Phase 3: the selector strings and the
/// associated-object keys the runtime `setMode` reconcile needs. Emitted only for a
/// program whose static default is `None` (it references `app::setMode`, so its
/// reconcile helpers exist) — a `Console`-default program never reconciles and keeps
/// its exact data-object set unchanged.
pub(crate) fn app_mode_reconcile_data_objects() -> Vec<CodeDataObject> {
    let mut objects: Vec<CodeDataObject> = [
        SEL_ORDER_OUT,
        SEL_INT_VALUE,
        SEL_DELEGATE,
        SEL_MFB_RECONCILE,
        // plan-98-A Phase 3: the `Canvas` arm's layer-backing sends.
        SEL_SET_WANTS_LAYER,
        SEL_LAYER,
        SEL_SET_BACKGROUND_COLOR,
        // plan-98-A Phase 4: the synthesized canvas view's class name.
        STR_CANVASVIEW_CLASS,
        // plan-98-C Phase 3: the frame blit's marshal and its main-thread apply.
        SEL_MFB_BLIT,
        SEL_INIT_WITH_LONG_LONG,
        SEL_LONG_LONG_VALUE,
        SEL_SET_CONTENTS,
    ]
    .into_iter()
    .chain(metal::metal_data_objects())
    .chain(display::display_data_objects())
    .map(|(symbol, text)| CodeDataObject {
        symbol: symbol.to_string(),
        kind: "raw".to_string(),
        layout: "C string (NUL-terminated)".to_string(),
        align: 1,
        size: text.len() + 1,
        value: hex_cstring(text),
    })
    .collect();
    for key in [
        RECONCILE_TV_KEY,
        RECONCILE_TV_CLASS_KEY,
        CANVAS_VIEW_ASSOC_KEY,
        PROGRAM_HIDDEN_KEY,
    ] {
        objects.push(CodeDataObject {
            symbol: key.to_string(),
            kind: "raw".to_string(),
            layout: "associated-object key (unique address)".to_string(),
            align: 1,
            size: 1,
            value: "00".to_string(),
        });
    }
    objects
}

fn hex_cstring(text: &str) -> String {
    let mut hex = String::new();
    for byte in text.bytes() {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex.push_str("00");
    hex
}

#[cfg(test)]
/// The `-release` send path (originally filed as bug-53).
mod release_tests {
    use super::*;

    /// The write body as the macOS platform emits it, with the imports the io
    /// members carry (bug-799's fd loop resolves `_write`, its errno accessor and
    /// the SIGPIPE pair through them).
    fn emit_app_io_write(
        symbol: &str,
        stderr: bool,
        newline: bool,
        term_state_offset: Option<usize>,
        instructions: &mut Vec<CodeInstruction>,
        relocations: &mut Vec<CodeRelocation>,
    ) {
        let imports: std::collections::HashMap<String, String> =
            ["_write", "___error", "_signal", "_raise"]
                .into_iter()
                .map(|symbol| (symbol.to_string(), "libSystem".to_string()))
                .collect();
        super::emit_app_io_write(
            &crate::target::macos_aarch64::code::Platform,
            symbol,
            stderr,
            newline,
            term_state_offset,
            &imports,
            instructions,
            relocations,
        )
        .expect("macOS app write body");
    }

    /// A `-release` send is emitted by `load_selector(SEL_RELEASE)`, which lays
    /// down the `adrp/add` page pair for the selector C-string. That page pair
    /// contributes exactly one `DataAddrHi` relocation to `_mfb_macapp_sel_release`
    /// per send, so counting those Hi relocations counts the release sends.
    fn release_send_count(rel: &[CodeRelocation]) -> usize {
        rel.iter()
            .filter(|r| r.to.as_str() == SEL_RELEASE.0 && r.kind == RelocIntent::DataAddrHi)
            .count()
    }

    /// Every callee-saved register the canvas reconcile helper writes is one it saves.
    ///
    /// It is a hand-written frame, so nothing computes its save list for it — and the
    /// set grew when the canvas layer gained a background colour, which needs two values
    /// alive across a `load_selector` (that helper writes `x0` and then *calls*
    /// `sel_registerName`, so an argument register cannot hold either one).
    ///
    /// Writing a `LOCAL` without saving it does not crash here. It crashes in the
    /// CALLER, later, with this function nowhere in the trace — which is exactly how the
    /// first version of that background colour presented: `EXC_ARM_DA_ALIGN` inside
    /// `CFRetain`, four frames deep in CoreFoundation.
    #[test]
    fn the_canvas_reconcile_helper_saves_every_callee_saved_register_it_writes() {
        use crate::arch::ops::CodeOp;
        use std::collections::BTreeSet;
        let func = bootstrap::emit_reconcile_canvas_helper(true, false);
        let local = |name: Option<String>| -> Option<&'static str> {
            let name = name?;
            abi::LOCAL_SPELLINGS
                .iter()
                .find(|l| **l == name.as_str())
                .copied()
        };
        let written: BTreeSet<&str> = func
            .instructions
            .iter()
            .filter(|ins| ins.op != CodeOp::StrU64)
            .filter_map(|ins| local(ins.get("dst")))
            .collect();
        // Only stack traffic counts. A `str` of a LOCAL into a *global* is this helper
        // publishing a value, not preserving its caller's register — counting those was
        // enough to make an earlier version of this test pass with the saves deleted.
        let on_stack = |ins: &CodeInstruction| {
            ins.get("base").as_deref() == Some(abi::stack_pointer().to_string().as_str())
        };
        let saved: BTreeSet<&str> = func
            .instructions
            .iter()
            .filter(|ins| ins.op == CodeOp::StrU64 && on_stack(ins))
            .filter_map(|ins| local(ins.get("src")))
            .collect();
        let restored: BTreeSet<&str> = func
            .instructions
            .iter()
            .filter(|ins| ins.op == CodeOp::LdrU64 && on_stack(ins))
            .filter_map(|ins| local(ins.get("dst")))
            .collect();
        assert!(
            !written.is_empty(),
            "the helper writes no LOCAL at all — this test has stopped reaching it"
        );
        for register in &written {
            assert!(
                saved.contains(register),
                "the canvas reconcile helper writes the callee-saved {register} without \
                 saving it — the damage lands in its CALLER, with this function nowhere \
                 in the trace"
            );
            assert!(
                restored.contains(register),
                "the canvas reconcile helper saves the callee-saved {register} but never \
                 restores it"
            );
        }
    }

    /// bug-53: the transcript append helper allocates an owned `NSAttributedString`
    /// (`alloc` + `initWithString:attributes:`, retain count 1). `appendAttributedString:`
    /// copies it, so the helper must `-release` it or it leaks on every write.
    #[test]
    fn append_helper_releases_owned_attributed_string() {
        let func = emit_append_helper();
        assert_eq!(
            release_send_count(&func.relocations),
            1,
            "emit_append_helper must -release the owned NSAttributedString it \
             allocates (bug-53)"
        );
    }

    /// bug-53: each `io::print`/`io::write` write arm allocates an owned `NSString`
    /// (`alloc` + `initWithBytes:length:encoding:`, retain count 1) that its
    /// consuming call copies; each arm must `-release` it.
    #[test]
    fn write_helper_releases_owned_nsstring_in_both_arms() {
        // term_state_offset = Some => both the GUI transcript arm and the TUI
        // surface arm are emitted; each must release its owned NSString.
        let mut ins = Vec::new();
        let mut rel = Vec::new();
        emit_app_io_write(
            "_mfb_rt_io_io_print",
            false,
            true,
            Some(4096),
            &mut ins,
            &mut rel,
        );
        assert_eq!(
            release_send_count(&rel),
            2,
            "both write arms (GUI transcript + TUI surface) must -release their \
             owned NSString (bug-53)"
        );

        // No term:: => only the GUI transcript arm is emitted => one release.
        let mut ins_no_term = Vec::new();
        let mut rel_no_term = Vec::new();
        emit_app_io_write(
            "_mfb_rt_io_io_print",
            false,
            true,
            None,
            &mut ins_no_term,
            &mut rel_no_term,
        );
        assert_eq!(
            release_send_count(&rel_no_term),
            1,
            "the GUI transcript arm must -release its owned NSString (bug-53)"
        );
    }

    /// The `release` selector C-string must be emitted or the `-release`
    /// relocations added above would dangle at link time.
    #[test]
    fn release_selector_string_is_emitted() {
        assert!(
            app_mode_data_objects(false, false, false)
                .iter()
                .any(|d| d.symbol.as_str() == SEL_RELEASE.0),
            "the `release` selector C-string must be emitted (bug-53)"
        );
    }
}

#[cfg(test)]
/// plan-98-A Phase 3: the `Mode.Canvas` arm of the macOS reconcile.
///
/// These inspect the emitted code directly rather than running it, because the
/// reconcile IMP is **unreachable under `MFB_HEADLESS=1`**: headless installs
/// no app delegate (`emit_main_bootstrap` skips `emit_gui_delegate`), and
/// `_mfb_macapp_reconcile_marshal` no-ops when `[NSApp delegate]` is nil — it must,
/// since `waitUntilDone:YES` with no run loop to drain the perform would deadlock.
/// So a headless run proves the mode slot and the worker-side seam, but cannot
/// observe the surface at all. The real surface build/teardown is proven by the
/// GUI-gated `scripts/test-macapp.sh` case; these tests are what keeps the emitted
/// arm honest in `cargo test`.
mod canvas_reconcile_tests {
    use super::*;

    /// plan-98-C Phase 3: the blit checks for a delegate before allocating.
    ///
    /// Headless there is no delegate and no run loop, so `waitUntilDone:YES` would
    /// deadlock. Checking first also means a headless run — which is every golden
    /// test — builds no CoreGraphics objects at all rather than building an image it
    /// immediately has to release.
    ///
    /// The check reads `DELEGATE_GLOBAL_SYM`, not `[NSApp delegate]`: since
    /// plan-98-D Phase 2 the blit runs on the graphics thread, and `NSApp` is
    /// main-thread-only.
    #[test]
    fn canvas_blit_checks_for_a_delegate_before_building_an_image() {
        let func = emit_canvas_blit_helper();
        let order: Vec<&str> = func
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|name| *name == DELEGATE_GLOBAL_SYM || *name == "_CGColorSpaceCreateDeviceRGB")
            .collect();
        let delegate = order
            .iter()
            .position(|name| *name == DELEGATE_GLOBAL_SYM)
            .expect("the blit must check for an app delegate");
        let colour_space = order
            .iter()
            .position(|name| *name == "_CGColorSpaceCreateDeviceRGB")
            .expect("the blit must create a colour space for its bitmap context");
        assert!(
            delegate < colour_space,
            "the delegate check must precede any CoreGraphics allocation; got {order:?}"
        );
    }

    /// Every CoreGraphics object the blit creates is released.
    ///
    /// A leak here is one colour space, one context and one image *per frame* — at
    /// sixty frames a second the process would grow without bound. The image in
    /// particular can only be released because the perform waited: with
    /// `waitUntilDone:NO` the main thread might not have consumed it yet.
    #[test]
    fn canvas_blit_releases_every_core_graphics_object() {
        let func = emit_canvas_blit_helper();
        for (create, release) in [
            ("_CGColorSpaceCreateDeviceRGB", "_CGColorSpaceRelease"),
            ("_CGBitmapContextCreate", "_CGContextRelease"),
            ("_CGBitmapContextCreateImage", "_CGImageRelease"),
        ] {
            let created = func
                .relocations
                .iter()
                .filter(|r| r.to.as_str() == create)
                .count();
            let released = func
                .relocations
                .iter()
                .filter(|r| r.to.as_str() == release)
                .count();
            assert_eq!(
                created, released,
                "{create} is called {created} time(s) but {release} {released} — \
                 every frame would leak the difference"
            );
        }
    }

    /// The main-thread apply sets the image as the canvas layer's contents.
    ///
    /// Both lookups must be guarded: the program may have left canvas mode between
    /// the render and the perform, and `setContents:` on a nil layer would be a
    /// silent no-op that looks like a rasteriser bug.
    #[test]
    fn canvas_blit_apply_sets_the_layer_contents() {
        let func = emit_canvas_blit_apply_helper();
        let order: Vec<&str> = func
            .relocations
            .iter()
            .map(|r| r.to.as_str())
            .filter(|name| {
                *name == SEL_LONG_LONG_VALUE.0
                    || *name == CANVAS_VIEW_ASSOC_KEY
                    || *name == SEL_LAYER.0
                    || *name == SEL_SET_CONTENTS.0
            })
            // An address load is an adrp/add pair, so each symbol appears twice in a
            // row. Collapse runs — the question here is the order, not the count.
            .fold(Vec::new(), |mut seen: Vec<&str>, name| {
                if seen.last() != Some(&name) {
                    seen.push(name);
                }
                seen
            });
        assert_eq!(
            order,
            vec![
                SEL_LONG_LONG_VALUE.0,
                CANVAS_VIEW_ASSOC_KEY,
                SEL_LAYER.0,
                SEL_SET_CONTENTS.0,
            ],
            "unbox the image, find the canvas view, take its layer, then set the \
             contents; got {order:?}"
        );
    }

    /// The `mfbBlit:` method is installed on the delegate alongside `mfbReconcile:`.
    ///
    /// Without it `performSelectorOnMainThread:` raises an unrecognized-selector
    /// exception on the first present rather than drawing anything.
    #[test]
    fn delegate_gets_the_blit_selector() {
        let func = emit_main_bootstrap(PresentationMode::None, true, false, false);
        let names: Vec<&str> = func.relocations.iter().map(|r| r.to.as_str()).collect();
        assert!(
            names.contains(&SEL_MFB_BLIT.0),
            "the delegate must install mfbBlit: or the first present raises"
        );
        assert!(
            names.contains(&CANVAS_BLIT_APPLY_SYMBOL),
            "the mfbBlit: IMP must be referenced by class_addMethod"
        );
    }

    /// Count the sends of a given selector in a body: `load_selector` lays down an
    /// `adrp`/`add` page pair per send, contributing exactly one `DataAddrHi`
    /// relocation to that selector's C-string.
    fn selector_send_count(rel: &[CodeRelocation], selector: &str) -> usize {
        rel.iter()
            .filter(|r| r.to.as_str() == selector && r.kind == RelocIntent::DataAddrHi)
            .count()
    }

    fn calls(rel: &[CodeRelocation], target: &str) -> usize {
        rel.iter()
            .filter(|r| r.to.as_str() == target && r.kind == RelocIntent::Call)
            .count()
    }

    /// Calls to an imported libSystem/ObjC function, counted by its relocations.
    fn calls_external(func: &CodeFunction, name: &str) -> usize {
        func.relocations
            .iter()
            .filter(|r| r.to.as_str() == name && r.kind == RelocIntent::Call)
            .count()
    }

    /// The compare immediates the reconcile dispatch tests, in emitted order.
    fn compare_immediates(func: &CodeFunction) -> Vec<String> {
        func.instructions
            .iter()
            .filter(|i| i.op == crate::arch::ops::CodeOp::CmpImm)
            .filter_map(|i| {
                i.fields
                    .iter()
                    .find(|(name, _)| *name == "rhs")
                    .map(|(_, value)| value.to_string())
            })
            .collect()
    }

    /// The canvas surface is a *layer-backed* view: without `setWantsLayer:YES`,
    /// `[view layer]` is nil and plan-98-E has nothing to attach a `CAMetalLayer`
    /// to. Both sends must be there — the second forces the layer to exist
    /// eagerly, so the handle is retrievable the moment `setMode` returns.
    #[test]
    fn canvas_helper_makes_the_view_layer_backed() {
        let func = emit_reconcile_canvas_helper(true, false);
        assert_eq!(
            selector_send_count(&func.relocations, SEL_SET_WANTS_LAYER.0),
            1,
            "the canvas view must be sent setWantsLayer:"
        );
        assert_eq!(
            selector_send_count(&func.relocations, SEL_LAYER.0),
            1,
            "the canvas build must force the backing layer to exist"
        );
        assert_eq!(
            selector_send_count(&func.relocations, SEL_SET_CONTENT_VIEW.0),
            1,
            "the canvas view must be installed as the window's content view"
        );
    }

    /// The canvas view is `alloc`'d but deliberately never `-release`d, mirroring
    /// the transcript view: the window's retain plus the un-released `alloc`
    /// reference is what lets `setContentView:` swap it away on mode exit without
    /// deallocating it, so `CANVAS_VIEW_ASSOC_KEY` (a non-retaining ASSIGN key)
    /// stays valid and re-entry reuses the same view. A `-release` here would make
    /// the stash dangle on the first exit.
    #[test]
    fn canvas_view_is_not_released_so_the_assign_stash_cannot_dangle() {
        let func = emit_reconcile_canvas_helper(true, false);
        assert_eq!(
            selector_send_count(&func.relocations, SEL_RELEASE.0),
            0,
            "releasing the canvas view would leave CANVAS_VIEW_ASSOC_KEY dangling \
             after the first mode exit"
        );
    }

    /// A canvas-first program has never presented a surface, so no window exists
    /// yet — the canvas arm must be able to build one rather than messaging nil.
    #[test]
    fn canvas_helper_builds_a_window_when_none_exists() {
        let func = emit_reconcile_canvas_helper(true, false);
        assert_eq!(
            calls(&func.relocations, RECONCILE_BUILD_SYMBOL),
            1,
            "the canvas arm must fall back to the window builder when no window \
             has been created yet"
        );
    }

    /// The dispatch must test `Canvas` (2) *before* the old `Console`-or-not test.
    /// With a third variant "not Console" no longer implies `None`, so the old
    /// two-way shape would take the `None` arm for `Canvas` and order the window
    /// out the instant a program entered canvas mode.
    #[test]
    fn reconcile_dispatches_canvas_before_the_console_test() {
        let func = emit_reconcile_helper(false);
        let immediates = compare_immediates(&func);
        let canvas = immediates
            .iter()
            .position(|value| value == "2")
            .expect("reconcile must test for the Canvas discriminant");
        let console = immediates
            .iter()
            .position(|value| value == "0")
            .expect("reconcile must test for the Console discriminant");
        assert!(
            canvas < console,
            "Canvas (2) must be dispatched before the Console/not-Console test, \
             else Canvas falls into the None arm; got {immediates:?}"
        );
        assert_eq!(
            calls(&func.relocations, RECONCILE_CANVAS_SYMBOL),
            1,
            "the Canvas arm must call the canvas surface builder"
        );
    }

    /// Leaving canvas by *either* route must restore the transcript content view,
    /// so the canvas view is not left installed on a re-shown transcript window or
    /// on a hidden one. The teardown reads `CANVAS_VIEW_ASSOC_KEY` once per
    /// non-canvas arm; the canvas arm reaches the key through its own builder.
    #[test]
    fn both_non_canvas_arms_tear_the_canvas_view_down() {
        let func = emit_reconcile_helper(false);
        let key_reads = func
            .relocations
            .iter()
            .filter(|r| r.to.as_str() == CANVAS_VIEW_ASSOC_KEY && r.kind == RelocIntent::DataAddrHi)
            .count();
        assert_eq!(
            key_reads, 2,
            "the Console and None arms must each run the canvas teardown"
        );
    }

    /// Every symbol the arm references must be emitted, or the relocations added
    /// above dangle at link time.
    #[test]
    fn canvas_selectors_and_key_are_emitted() {
        let objects = app_mode_reconcile_data_objects();
        for symbol in [
            SEL_SET_WANTS_LAYER.0,
            SEL_LAYER.0,
            CANVAS_VIEW_ASSOC_KEY,
            STR_CANVASVIEW_CLASS.0,
        ] {
            assert!(
                objects.iter().any(|d| d.symbol.as_str() == symbol),
                "{symbol} must be emitted as a data object"
            );
        }
    }

    // --- plan-98-A Phase 4: canvas keyboard input ---

    /// The canvas surface is a synthesized `MFBCanvasView : NSView`, not a bare
    /// `NSView`, and each override earns its place:
    ///
    /// * `acceptsFirstResponder` — a plain `NSView` returns NO and so never becomes
    ///   first responder, and
    /// * `keyDown:` — without it window keys go nowhere and `io::readKey` in canvas
    ///   mode blocks forever. Those two are why the subclass exists at all.
    /// * `setFrameSize:` — plan-98-D Phase 3: a user drag becomes a new surface size
    ///   here.
    /// * `mfbScreenChanged:` — plan-155-A: the `NSWindowDidChangeScreenNotification`
    ///   observer's method, which republishes the display rate.
    ///
    /// Asserted by **selector**, not by counting `class_addMethod`: a count says
    /// nothing about *which* methods were installed, and it forces an unrelated edit
    /// every time a fourth one is added.
    #[test]
    fn canvas_view_overrides_the_two_methods_that_deliver_keys() {
        let func = emit_reconcile_canvas_helper(true, false);
        assert_eq!(
            calls_external(&func, "_objc_allocateClassPair"),
            1,
            "the canvas view must be a synthesized subclass, not a bare NSView"
        );
        let referenced: Vec<&str> = func.relocations.iter().map(|r| r.to.as_str()).collect();
        for (selector, why) in [
            (
                SEL_ACCEPTS_FIRST_RESPONDER.0,
                "a plain NSView returns NO and never becomes first responder",
            ),
            (SEL_KEY_DOWN.0, "without it window keys reach nothing"),
            (
                keys::SEL_KEY_UP.0,
                "bug-699: without it a key release is never reported",
            ),
            (
                SEL_SET_FRAME_SIZE.0,
                "without it a resize never reaches the renderer",
            ),
            (
                display::SEL_MFB_SCREEN_CHANGED.0,
                "plan-155-A: without it a move to another screen never republishes the \
                 display rate",
            ),
        ] {
            assert!(
                referenced.contains(&selector),
                "the canvas view must override {selector}: {why}"
            );
        }
        // plan-172-J: and the pointer methods, in EVERY canvas program -- this one uses
        // no mouse member (`uses_mouse` is false) and still gets all thirteen, because
        // they publish the pointer to the graphics state.
        for (selector, why) in [
            (
                SEL_MOUSE_MOVED.0,
                "without it the graphics thread never learns where the pointer is",
            ),
            (
                SEL_MOUSE_EXITED.0,
                "without it the pointer is never reported as having left the surface",
            ),
        ] {
            assert!(
                referenced.contains(&selector),
                "the canvas view must override {selector}: {why}"
            );
        }
        assert_eq!(
            calls_external(&func, "_class_addMethod"),
            5 + mouse_view::mouse_imps(mouse_view::MouseSurface::Pixels).len(),
            "one class_addMethod per override -- the five above and the pointer \
             methods -- and no more"
        );
        assert_eq!(
            mouse_view::mouse_imps(mouse_view::MouseSurface::Pixels).len(),
            13,
            "eleven that report, plus mouseEntered: and mouseExited:"
        );
        assert_eq!(
            calls_external(&func, "_objc_registerClassPair"),
            1,
            "an unregistered class pair cannot be instantiated"
        );
        for imp in [
            CANVAS_ACCEPTS_FR_SYMBOL,
            CANVAS_KEY_DOWN_SYMBOL,
            keys::CANVAS_KEY_UP_SYMBOL,
        ] {
            assert!(
                func.relocations.iter().any(|r| r.to.as_str() == imp),
                "{imp} must be installed as a method IMP"
            );
        }
    }

    /// `acceptsFirstResponder` only makes the view *eligible*. Without an explicit
    /// `makeFirstResponder:` the transcript view (or nothing) keeps focus and
    /// `keyDown:` is never delivered. It must be re-sent on every canvas entry, not
    /// just at build, because leaving canvas mode moves focus with the content view
    /// — so the send sits after the have-view join, outside the build-once branch.
    #[test]
    fn canvas_entry_makes_the_view_first_responder() {
        let func = emit_reconcile_canvas_helper(true, false);
        assert_eq!(
            selector_send_count(&func.relocations, SEL_MAKE_FIRST_RESPONDER.0),
            1,
            "the canvas view must be made first responder or it receives no keys"
        );
    }

    /// The canvas `keyDown:` writes to the same window input pipe the transcript and
    /// TermView handlers use — that is what makes the `io::` readers in canvas mode
    /// read the window's keys rather than a second, parallel channel. Since bug-699
    /// every view writes through the one key translator, so the pipe is reached
    /// there: the canvas IMP must call it, and it must write to the pipe.
    #[test]
    fn canvas_key_down_writes_to_the_window_input_pipe() {
        let func = emit_canvas_key_down_helper();
        assert!(
            func.relocations
                .iter()
                .any(|r| r.to.as_str() == keys::KEY_INJECT_SYMBOL),
            "the canvas keyDown: must hand the event to the key translator"
        );
        let inject = keys::emit_key_inject_helper();
        assert!(
            inject
                .relocations
                .iter()
                .any(|r| r.to.as_str() == PIPE_ASSOC_KEY),
            "the key translator must read the window input pipe's write end"
        );
        assert_eq!(
            calls_external(&inject, "_write"),
            1,
            "one write of the whole encoded event"
        );
    }

    /// Return must end a line in canvas mode. Before bug-699 the canvas handler
    /// translated `[event characters]`' CR to the LF `io::readLine` ends on; now
    /// every key is injected as a kitty key event, so Return (AppKit's U+000D, and
    /// the keypad's U+0003) must be a row of the translator's table that the input
    /// decoder reads back as `Enter` — the key `io::readLine` ends a line on.
    #[test]
    fn canvas_key_down_delivers_return_as_enter() {
        use crate::codegen::io::input::encode::{APPKIT_KEYS, EVENT_PRESS};
        for character in [0x0D_u64, 0x03] {
            let row = APPKIT_KEYS
                .iter()
                .find(|row| row.0 == character)
                .unwrap_or_else(|| panic!("no AppKit row for U+{character:04X}"));
            assert_eq!(
                (row.1, row.2),
                (13, b'u'),
                "U+{character:04X} must be kitty's Enter (CSI 13 u); press = {EVENT_PRESS}"
            );
        }
    }

    /// The two IMPs must be emitted for any program that can reconcile, or the
    /// `class_addMethod` relocations above dangle at link time.
    #[test]
    fn canvas_key_imps_are_emitted_with_the_reconcile_helpers() {
        let spec = AppEntrySpec {
            worker_passes_args: false,
            uses_term: false,
            initial_mode: PresentationMode::None,
            uses_canvas: true,
            uses_mouse: false,
            uses_window: false,
            debug_hooks: false,
        };
        let symbols: Vec<String> = emit_app_program_entry(&spec)
            .expect("app entry")
            .into_iter()
            .map(|f| f.symbol)
            .collect();
        for imp in [
            CANVAS_ACCEPTS_FR_SYMBOL,
            CANVAS_KEY_DOWN_SYMBOL,
            keys::CANVAS_KEY_UP_SYMBOL,
            keys::KEY_INJECT_SYMBOL,
        ] {
            assert!(
                symbols.iter().any(|s| s == imp),
                "{imp} must be emitted; got {symbols:?}"
            );
        }
    }

    /// bug-963: `setMode(None)` orders the window out, and AppKit answers "no
    /// visible window" by asking `applicationShouldTerminateAfterLastWindowClosed:`
    /// and then running `terminate:`, which ends the process with status 0 in the
    /// middle of the program. So for a program that can change mode, the delegate
    /// must tell a PROGRAM hiding the window from a USER closing it. The reconcile
    /// records the hide under `_mfb_macapp_program_hidden_key` on NSApp, and the
    /// delegate reads that key. A Console-default program cannot hide its window, so
    /// its delegate stays the constant YES and its bytes do not change.
    #[test]
    fn a_program_hiding_its_window_does_not_terminate_the_app() {
        const HIDDEN_KEY: &str = "_mfb_macapp_program_hidden_key";
        let spec = |initial_mode| AppEntrySpec {
            worker_passes_args: false,
            uses_term: false,
            initial_mode,
            uses_canvas: false,
            uses_mouse: false,
            uses_window: false,
            debug_hooks: false,
        };
        fn find<'a>(functions: &'a [CodeFunction], symbol: &str) -> &'a CodeFunction {
            functions
                .iter()
                .find(|f| f.symbol == symbol)
                .unwrap_or_else(|| panic!("{symbol} must be emitted"))
        }
        let reads_key = |func: &CodeFunction| {
            func.relocations
                .iter()
                .any(|r| r.to.as_str() == HIDDEN_KEY && r.kind == RelocIntent::DataAddrHi)
        };

        let none = emit_app_program_entry(&spec(PresentationMode::None)).expect("app entry");
        let terminate = find(&none, SHOULD_TERMINATE_SYMBOL);
        assert!(
            reads_key(terminate) && calls_external(terminate, "_objc_getAssociatedObject") == 1,
            "a None-default program's delegate must consult the program-hidden key"
        );
        let reconcile = find(&none, RECONCILE_SYMBOL);
        assert!(
            reads_key(reconcile),
            "the reconcile must record whether the program hid the window"
        );
        assert!(
            app_mode_reconcile_data_objects()
                .iter()
                .any(|d| d.symbol.as_str() == HIDDEN_KEY),
            "the key must be emitted with the reconcile data"
        );

        let console = emit_app_program_entry(&spec(PresentationMode::Console)).expect("app entry");
        let terminate = find(&console, SHOULD_TERMINATE_SYMBOL);
        assert!(
            terminate.relocations.is_empty(),
            "a Console-default program's delegate stays the constant YES"
        );
    }

    /// plan-98-A Phase 4: the window input pipe must be wired for a `None`-default
    /// program too. A `None` default means the program references `app::setMode`, so
    /// it is the only kind that can ever reach `Console` or `Canvas` — and in both
    /// the window is the input source. Wiring it only in the `Console`-default arm
    /// left `PIPE_ASSOC_KEY` nil, so a `keyDown:` handler would have written to fd 0
    /// (nil reads as 0), i.e. back into stdin.
    #[test]
    fn the_input_pipe_is_wired_for_a_none_default_program() {
        let none = emit_main_bootstrap(PresentationMode::None, false, false, false);
        assert!(
            none.relocations
                .iter()
                .any(|r| r.to.as_str() == PIPE_ASSOC_KEY),
            "a None-default bootstrap must wire the window input pipe"
        );
        assert_eq!(
            calls_external(&none, "_pipe"),
            1,
            "exactly one pipe, created before the worker spawns"
        );
        // Console-default keeps exactly one too — the extraction must not have
        // duplicated it into the branch it came from.
        let console = emit_main_bootstrap(PresentationMode::Console, false, false, false);
        assert_eq!(calls_external(&console, "_pipe"), 1);
    }
}
