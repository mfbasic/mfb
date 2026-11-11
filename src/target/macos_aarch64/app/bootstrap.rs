//! macOS app-mode bootstrap: `_main` AppKit setup, worker shim, and the
//! launch/terminate/append/finish delegate helpers (plan-11 split, pure relocation).

use super::*;
use crate::codegen::builtins::app::{APP_CLOSE_FINISHED, APP_CLOSE_REQUESTED, APP_CLOSE_SYMBOL};
use crate::codegen::engine::function::entry::{emit_reserve_standard_fds, DEV_NULL_PATH_SYMBOL};

/// Wire the window input pipe: `pipe(fds)`; `dup2(fds[0], 0)` so the console read
/// helpers consume window input; stash `fds[1]` (the write end) on `NSApp` under
/// [`PIPE_ASSOC_KEY`] for the `keyDown:` handlers.
///
/// Extracted in plan-98-A Phase 4 so the **windowless (`None`-default) startup path
/// runs it too**. Before that it lived only in the `Console`-default arm, so a
/// program that references `app::setMode` — which every canvas program does, since
/// that is exactly what makes its static default `None` — had no pipe at all:
/// `PIPE_ASSOC_KEY` was nil, and a `keyDown:` handler writing to it would have
/// written to fd 0 (nil reads as 0), i.e. back into stdin.
///
/// It must run at **startup**, not lazily on entering canvas mode: `dup2`ing onto
/// fd 0 after the worker has already blocked in `read(0, …)` leaves that read
/// waiting on the old file description forever. Doing it before the worker spawns
/// gives the `None`-default program the same timing the `Console`-default one
/// already had.
///
/// Both call sites are inside the non-headless branch. Headless deliberately leaves
/// fd 0 as the real stdin — that is how the headless tests feed input.
///
/// `label` is the local label for the "pipe wired" join point; the two call sites
/// need distinct names because they land in one function.
fn emit_input_pipe_wiring(asm: &mut Asm, label: &str) {
    asm.push(abi::add_immediate(
        abi::c_arg(0),
        abi::stack_pointer(),
        OFF_PIPE,
    ));
    asm.call_external("_pipe", LIB_SYSTEM);
    // Make the pipe write end (fds[1]) non-blocking so the keyDown: commit
    // write() returns -1/EAGAIN instead of blocking the UI thread forever when
    // the worker stops draining stdin and the 64 KiB pipe fills (bug-114). The
    // third `fcntl` argument is variadic, so on Apple AArch64 it is passed on
    // the stack (mirrors emit_variadic_external_call).
    asm.push(abi::load_u32(
        abi::c_arg(0),
        abi::stack_pointer(),
        OFF_PIPE + 4,
    )); // fds[1] (write)
    asm.push(abi::move_immediate(abi::c_arg(1), "Integer", "4")); // F_SETFL
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "4")); // O_NONBLOCK (0x0004 on Darwin)
    asm.push(abi::subtract_stack(16));
    asm.push(abi::store_u64(abi::c_arg(2), abi::stack_pointer(), 0));
    asm.call_external("_fcntl", LIB_SYSTEM);
    asm.push(abi::add_stack(16));
    asm.push(abi::load_u32(abi::c_arg(0), abi::stack_pointer(), OFF_PIPE)); // fds[0] (read)
    asm.push(abi::move_immediate(abi::c_arg(1), "Integer", "0")); // newfd: stdin
    asm.call_external("_dup2", LIB_SYSTEM);
    // fd 0 now names the read end, so the original fds[0] is a redundant
    // duplicate that would otherwise stay open for the process lifetime
    // (bug-241). Two cases must NOT close it: a failed dup2 (fds[0] is then the
    // only read end), and fds[0] already being fd 0 (only reachable if stdin was
    // closed before `pipe`, which makes dup2 a no-op — closing would leave the
    // program with no stdin at all).
    asm.push(abi::compare_immediate(abi::c_arg(0), "0"));
    asm.push(abi::branch_lt(label));
    asm.push(abi::load_u32(abi::c_arg(0), abi::stack_pointer(), OFF_PIPE)); // fds[0] (read)
    asm.push(abi::compare_immediate(abi::c_arg(0), "0"));
    asm.push(abi::branch_eq(label));
    asm.call_external("_close", LIB_SYSTEM);
    asm.push(abi::label(label));
    asm.push(abi::load_u32(
        abi::c_arg(2),
        abi::stack_pointer(),
        OFF_PIPE + 4,
    )); // fds[1] (write)
    asm.push(abi::move_register(abi::c_arg(0), REG_APP));
    asm.local_address(abi::c_arg(1), PIPE_ASSOC_KEY);
    asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0")); // OBJC_ASSOCIATION_ASSIGN
    asm.call_external("_objc_setAssociatedObject", LIB_OBJC);
}

pub(super) fn emit_main_bootstrap(
    initial_mode: PresentationMode,
    uses_canvas: bool,
    uses_mouse: bool,
    uses_window: bool,
) -> CodeFunction {
    let mut asm = Asm::new(MAIN_SYMBOL);
    asm.push(abi::label("entry"));
    // Reserve the frame and stash argc/argv (passed in x0/x1 by the kernel) before
    // any external call clobbers them; the worker reads them from this block.
    asm.push(abi::subtract_stack(FRAME_SIZE));
    asm.push(abi::store_u64(
        abi::c_arg(0),
        abi::stack_pointer(),
        OFF_ARGC,
    ));
    asm.push(abi::store_u64(
        abi::c_arg(1),
        abi::stack_pointer(),
        OFF_ARGV,
    ));

    // bug-902: reserve every standard descriptor the process was started without,
    // before AppKit or the window pipe opens anything that would otherwise be
    // numbered 0, 1 or 2 and receive the program's console I/O. The program entry,
    // called later on the worker, leaves this to the bootstrap.
    let reserved = emit_reserve_standard_fds(
        MAIN_SYMBOL,
        &mut asm.ins,
        &mut asm.rel,
        &mut |ins, rel, dst| {
            let mut call = Asm::new(MAIN_SYMBOL);
            call.local_address(dst, DEV_NULL_PATH_SYMBOL);
            ins.extend(call.ins);
            rel.extend(call.rel);
        },
        &mut |ins, rel, base| {
            let mut call = Asm::new(MAIN_SYMBOL);
            call.call_external(&format!("_{base}"), LIB_SYSTEM);
            ins.extend(call.ins);
            rel.extend(call.rel);
            Ok(())
        },
    );
    // The two closures above cannot fail, so neither can the emitter.
    debug_assert!(reserved.is_ok());

    // app = [NSApplication sharedApplication]
    asm.external_data(REG_APP, CLASS_NS_APPLICATION, LIB_APPKIT);
    asm.load_selector(SEL_SHARED_APPLICATION.0);
    asm.push(abi::move_register(abi::c_arg(0), REG_APP));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(REG_APP, abi::c_arg(0)));

    // [app setActivationPolicy:NSApplicationActivationPolicyRegular]
    asm.load_selector(SEL_SET_ACTIVATION_POLICY.0);
    asm.push(abi::move_immediate(
        abi::c_arg(2),
        "Integer",
        ACTIVATION_POLICY_REGULAR,
    ));
    asm.push(abi::move_register(abi::c_arg(0), REG_APP));
    asm.call_external("_objc_msgSend", LIB_OBJC);

    // plan-62-C: a `Console`-default program builds the full window + transcript
    // surface (emitted byte-for-byte as before, so a program that never touches
    // `app::` is unchanged). A `None`-default program starts windowless — it skips
    // the surface but still synthesizes the app delegate (so the worker spawns from
    // `applicationDidFinishLaunching:`) and enters the real `[NSApp run]` loop,
    // staying alive with no window (see the `else` arm below).
    if initial_mode == PresentationMode::Console {
        // window = [[NSWindow alloc] initWithContentRect:styleMask:backing:defer:]
        asm.external_data(REG_WINDOW, CLASS_NS_WINDOW, LIB_APPKIT);
        asm.load_selector(SEL_ALLOC.0);
        asm.push(abi::move_register(abi::c_arg(0), REG_WINDOW));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(REG_WINDOW, abi::c_arg(0)));

        asm.load_selector(SEL_INIT_WINDOW.0);
        // contentRect = NSMakeRect(100, 100, 900, 640) -> d0..d3 (HFA of 4 doubles).
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[0], 100);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[1], 100);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[2], 900);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[3], 640);
        asm.push(abi::move_immediate(
            abi::c_arg(2),
            "Integer",
            WINDOW_STYLE_MASK,
        ));
        asm.push(abi::move_immediate(
            abi::c_arg(3),
            "Integer",
            BACKING_BUFFERED,
        ));
        asm.push(abi::move_immediate(abi::c_arg(4), "Integer", "0")); // defer: NO
        asm.push(abi::move_register(abi::c_arg(0), REG_WINDOW));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(REG_WINDOW, abi::c_arg(0)));

        // title = [NSString stringWithUTF8String:"MFBASIC App"]; [window setTitle:title]
        asm.external_data(REG_SCRATCH_OBJ, CLASS_NS_STRING, LIB_FOUNDATION);
        asm.load_selector(SEL_STRING_WITH_UTF8.0);
        asm.local_address(abi::c_arg(2), STR_TITLE.0);
        asm.push(abi::move_register(abi::c_arg(0), REG_SCRATCH_OBJ));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(REG_SCRATCH_OBJ, abi::c_arg(0)));
        asm.load_selector(SEL_SET_TITLE.0);
        asm.push(abi::move_register(abi::c_arg(2), REG_SCRATCH_OBJ));
        asm.push(abi::move_register(abi::c_arg(0), REG_WINDOW));
        asm.call_external("_objc_msgSend", LIB_OBJC);

        // headless = getenv("MFB_HEADLESS")
        asm.local_address(abi::c_arg(0), STR_HEADLESS_ENV.0);
        asm.call_external("_getenv", LIB_SYSTEM);
        asm.push(abi::move_register(REG_HEADLESS, abi::c_arg(0)));

        // In GUI mode, build the transcript view + show/activate the window. Headless
        // test mode skips all of this, leaving no associated NSTextView so the io
        // helpers fall back to the file descriptor sink (plan §7.2 Strategy A).
        asm.push(abi::compare_immediate(REG_HEADLESS, "0"));
        asm.push(abi::branch_ne("after_show"));

        // content = [window contentView]
        asm.load_selector(SEL_CONTENT_VIEW.0);
        asm.push(abi::move_register(abi::c_arg(0), REG_WINDOW));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[5], abi::c_arg(0))); // content view (callee-saved)

        // scroll = [[NSScrollView alloc] initWithFrame:NSMakeRect(0,0,900,640)]
        asm.external_data(abi::LOCAL[4], CLASS_NS_SCROLL_VIEW, LIB_APPKIT);
        asm.load_selector(SEL_ALLOC.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[4], abi::c_arg(0)));
        asm.load_selector(SEL_INIT_FRAME.0);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[0], 0);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[1], 0);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[2], 900);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[3], 640);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[4], abi::c_arg(0))); // scroll view
                                                                    // [scroll setAutoresizingMask:NSViewWidthSizable|NSViewHeightSizable] -- track
                                                                    // the window content view so the transcript fills the window on resize.
        asm.load_selector(SEL_SET_AUTORESIZING_MASK.0);
        asm.push(abi::move_immediate(
            abi::c_arg(2),
            "Integer",
            AUTORESIZE_WIDTH_HEIGHT,
        ));
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_objc_msgSend", LIB_OBJC);

        emit_textview_class(&mut asm);
        // tv = [[MFBTextView alloc] initWithFrame:NSMakeRect(0,0,900,640)]
        asm.load_selector(SEL_ALLOC.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(REG_SCRATCH_OBJ, abi::c_arg(0)));
        asm.load_selector(SEL_INIT_FRAME.0);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[0], 0);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[1], 0);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[2], 900);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[3], 640);
        asm.push(abi::move_register(abi::c_arg(0), REG_SCRATCH_OBJ));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(REG_SCRATCH_OBJ, abi::c_arg(0))); // transcript text view (x21)

        // [tv setAutoresizingMask:NSViewWidthSizable] -- widen with the scroll view.
        asm.load_selector(SEL_SET_AUTORESIZING_MASK.0);
        asm.push(abi::move_immediate(
            abi::c_arg(2),
            "Integer",
            AUTORESIZE_WIDTH,
        ));
        asm.push(abi::move_register(abi::c_arg(0), REG_SCRATCH_OBJ));
        asm.call_external("_objc_msgSend", LIB_OBJC);

        // [tv setFont:[NSFont userFixedPitchFontOfSize:13]] -- monospaced (plan §5.5)
        asm.external_data(abi::LOCAL[6], CLASS_NS_FONT, LIB_APPKIT);
        asm.load_selector(SEL_USER_FIXED_FONT.0);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[0], TRANSCRIPT_FONT_SIZE);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[6], abi::c_arg(0))); // fixed-pitch font
        asm.load_selector(SEL_SET_FONT.0);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[6]));
        asm.push(abi::move_register(abi::c_arg(0), REG_SCRATCH_OBJ));
        asm.call_external("_objc_msgSend", LIB_OBJC);

        // [tv setEditable:NO]; [tv setSelectable:YES]
        asm.load_selector(SEL_SET_EDITABLE.0);
        asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0"));
        asm.push(abi::move_register(abi::c_arg(0), REG_SCRATCH_OBJ));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.load_selector(SEL_SET_SELECTABLE.0);
        asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "1"));
        asm.push(abi::move_register(abi::c_arg(0), REG_SCRATCH_OBJ));
        asm.call_external("_objc_msgSend", LIB_OBJC);

        // [scroll setDocumentView:tv]; [scroll setHasVerticalScroller:YES]
        asm.load_selector(SEL_SET_DOCUMENT_VIEW.0);
        asm.push(abi::move_register(abi::c_arg(2), REG_SCRATCH_OBJ));
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.load_selector(SEL_SET_HAS_VSCROLLER.0);
        asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "1"));
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_objc_msgSend", LIB_OBJC);

        // [content addSubview:scroll]
        asm.load_selector(SEL_ADD_SUBVIEW.0);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[4]));
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[5]));
        asm.call_external("_objc_msgSend", LIB_OBJC);

        // Stash the text view on NSApp so the io helpers (worker thread) can reach it:
        // objc_setAssociatedObject(app, &ASSOC_KEY, tv, OBJC_ASSOCIATION_ASSIGN)
        asm.push(abi::move_register(abi::c_arg(0), REG_APP));
        asm.local_address(abi::c_arg(1), ASSOC_KEY);
        asm.push(abi::move_register(abi::c_arg(2), REG_SCRATCH_OBJ));
        asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0"));
        asm.call_external("_objc_setAssociatedObject", LIB_OBJC);

        // --- term:: TermView surface (plan-01-term.md §6.3, Phase 4) ------------
        // Stash the window + transcript scroll view on NSApp so the worker-thread
        // term:: helpers can swap the content view in/out and restore it.
        asm.push(abi::move_register(abi::c_arg(0), REG_APP));
        asm.local_address(abi::c_arg(1), WINDOW_ASSOC_KEY);
        asm.push(abi::move_register(abi::c_arg(2), REG_WINDOW));
        asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0")); // OBJC_ASSOCIATION_ASSIGN
        asm.call_external("_objc_setAssociatedObject", LIB_OBJC);
        asm.push(abi::move_register(abi::c_arg(0), REG_APP));
        asm.local_address(abi::c_arg(1), SCROLLVIEW_ASSOC_KEY);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[4])); // scroll view
        asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0"));
        asm.call_external("_objc_setAssociatedObject", LIB_OBJC);

        emit_termview_surface(&mut asm, uses_mouse);
        // --- end term:: TermView surface ---------------------------------------

        // Synthesize + install the NSApplication delegate (worker spawn + quit-on-close).
        // Extracted so the windowless `None` path can install it too (plan-62-C). A
        // Console-default program never reconciles, so it installs no `mfbReconcile:`.
        emit_gui_delegate(&mut asm, false, uses_canvas, uses_window, Some(REG_WINDOW));

        emit_input_line_buffer(&mut asm);

        emit_input_pipe_wiring(&mut asm, "input_pipe_wired");

        // Application menu with the standard Quit item (Cmd-Q -> [NSApp terminate:]):
        //   mainMenu -> appMenuItem -> appMenu -> "Quit" item.
        // mainMenu = [[NSMenu alloc] init]
        asm.external_data(abi::LOCAL[4], CLASS_NS_MENU, LIB_APPKIT);
        asm.load_selector(SEL_ALLOC.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[4], abi::c_arg(0)));
        asm.load_selector(SEL_INIT.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[4], abi::c_arg(0))); // main menu
                                                                    // appMenuItem = [[NSMenuItem alloc] init]
        asm.external_data(abi::LOCAL[5], CLASS_NS_MENU_ITEM, LIB_APPKIT);
        asm.load_selector(SEL_ALLOC.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[5]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[5], abi::c_arg(0)));
        asm.load_selector(SEL_INIT.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[5]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[5], abi::c_arg(0))); // app menu item
                                                                    // [mainMenu addItem:appMenuItem]
        asm.load_selector(SEL_ADD_ITEM.0);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[5]));
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        // appMenu = [[NSMenu alloc] init]
        asm.external_data(abi::LOCAL[6], CLASS_NS_MENU, LIB_APPKIT);
        asm.load_selector(SEL_ALLOC.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[6], abi::c_arg(0)));
        asm.load_selector(SEL_INIT.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[6], abi::c_arg(0))); // app submenu
                                                                    // quitItem = [[NSMenuItem alloc] init]
        asm.external_data(abi::LOCAL[7], CLASS_NS_MENU_ITEM, LIB_APPKIT);
        asm.load_selector(SEL_ALLOC.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[7]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[7], abi::c_arg(0)));
        asm.load_selector(SEL_INIT.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[7]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[7], abi::c_arg(0))); // quit item
                                                                    // [quitItem setTitle:@"Quit"]
        build_nsstring_from_cstring(&mut asm, abi::LOCAL[8], STR_QUIT.0);
        asm.push(abi::move_register(abi::LOCAL[8], abi::c_arg(0)));
        asm.load_selector(SEL_SET_TITLE.0);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[8]));
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[7]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        // [quitItem setAction:@selector(terminate:)]
        asm.load_selector(SEL_TERMINATE.0);
        asm.push(abi::move_register(abi::LOCAL[8], abi::c_arg(1))); // terminate: SEL
        asm.load_selector(SEL_SET_ACTION.0);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[8]));
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[7]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        // [quitItem setKeyEquivalent:@"q"]
        build_nsstring_from_cstring(&mut asm, abi::LOCAL[8], STR_QUIT_KEY.0);
        asm.push(abi::move_register(abi::LOCAL[8], abi::c_arg(0)));
        asm.load_selector(SEL_SET_KEY_EQUIVALENT.0);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[8]));
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[7]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        // [appMenu addItem:quitItem]
        asm.load_selector(SEL_ADD_ITEM.0);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[7]));
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        // [appMenuItem setSubmenu:appMenu]
        asm.load_selector(SEL_SET_SUBMENU.0);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[6]));
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[5]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        // [app setMainMenu:mainMenu]
        asm.load_selector(SEL_SET_MAIN_MENU.0);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[4]));
        asm.push(abi::move_register(abi::c_arg(0), REG_APP));
        asm.call_external("_objc_msgSend", LIB_OBJC);

        asm.load_selector(SEL_MAKE_KEY_AND_ORDER_FRONT.0);
        asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0"));
        asm.push(abi::move_register(abi::c_arg(0), REG_WINDOW));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.load_selector(SEL_ACTIVATE.0);
        asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "1")); // ignoreOtherApps: YES
        asm.push(abi::move_register(abi::c_arg(0), REG_APP));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        // [window makeFirstResponder:textview] -- keypresses go to the transcript.
        asm.load_selector(SEL_MAKE_FIRST_RESPONDER.0);
        asm.push(abi::move_register(abi::c_arg(2), REG_SCRATCH_OBJ)); // transcript text view
        asm.push(abi::move_register(abi::c_arg(0), REG_WINDOW));
        asm.call_external("_objc_msgSend", LIB_OBJC);
    } else {
        // plan-62-C: `None`-default program — no window/transcript surface. Read the
        // headless env var (the worker/run split below needs it), then, in the GUI
        // (non-headless) case, install the app delegate so the worker still spawns
        // from `applicationDidFinishLaunching:` under the real `[NSApp run]` loop —
        // the app stays alive windowless. Headless skips the delegate (it spawns the
        // worker inline and `pause()`s, with no run loop to fire the delegate).
        asm.local_address(abi::c_arg(0), STR_HEADLESS_ENV.0);
        asm.call_external("_getenv", LIB_SYSTEM);
        asm.push(abi::move_register(REG_HEADLESS, abi::c_arg(0)));
        asm.push(abi::compare_immediate(REG_HEADLESS, "0"));
        asm.push(abi::branch_ne("after_show"));
        // plan-98-A Phase 4: wire the window input pipe here too. A `None`-default
        // program is exactly a program that references `app::setMode`, so it is the
        // only kind that can ever reach `Console` or `Canvas` through the reconcile
        // — and in both of those the window is the input source. Without this the
        // reconcile-built surface had no pipe to deliver keys into.
        emit_input_pipe_wiring(&mut asm, "input_pipe_wired_none");
        // bug-699: the keyboard surfaces a `Console` start builds, so the first
        // `setMode(Console)` gets a transcript that takes keys and `term::on` gets a
        // TermView. The transcript class is stashed for the reconcile's builder,
        // which creates the window and view only when a surface is first shown.
        emit_textview_class(&mut asm);
        asm.push(abi::move_register(abi::c_arg(0), REG_APP));
        asm.local_address(abi::c_arg(1), RECONCILE_TV_CLASS_KEY);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[6]));
        asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0")); // ASSIGN: classes are never freed
        asm.call_external("_objc_setAssociatedObject", LIB_OBJC);
        emit_termview_surface(&mut asm, uses_mouse);
        emit_input_line_buffer(&mut asm);
        // A None-default program references setMode, so it reconciles: install
        // `mfbReconcile:` (its IMP is emitted for this program).
        emit_gui_delegate(&mut asm, true, uses_canvas, uses_window, None);
    }
    asm.push(abi::label("after_show"));

    // The GUI worker must NOT run during -[NSApplication finishLaunching]:
    // touching AppKit / the Obj-C runtime from the worker while the main thread
    // is still launching (e.g. lazily loading category-bearing frameworks)
    // corrupts the runtime and aborts (plan-01-term.md §6.4). So in GUI mode the
    // worker is spawned from applicationDidFinishLaunching: instead of here;
    // stash the {argc, argv} block pointer for that handler. Headless has no run
    // loop / delegate callback, so it spawns the worker inline.
    asm.push(abi::compare_immediate(REG_HEADLESS, "0"));
    asm.push(abi::branch_eq("gui_defer_worker"));

    // Headless: start the program thread (&argblock as its argument), then spin
    // while the worker runs the program and exits the process.
    emit_spawn_program_thread(&mut asm, OFF_TID, OFF_ATTR, |asm| {
        asm.push(abi::add_immediate(
            abi::c_arg(3),
            abi::stack_pointer(),
            OFF_ARGC,
        ));
    });
    // Park the main thread (block in pause() forever) instead of busy-spinning at
    // 100% CPU; the worker runs the program and exits the process.
    asm.push(abi::label("spin"));
    asm.call_external("_pause", LIB_SYSTEM);
    asm.push(abi::branch("spin"));

    // GUI: stash &argblock so applicationDidFinishLaunching: can spawn the worker
    // once launch is complete. _main blocks forever in [NSApp run], so this stack
    // pointer stays valid for the lifetime of the process.
    asm.push(abi::label("gui_defer_worker"));
    asm.push(abi::move_register(abi::c_arg(0), REG_APP));
    asm.local_address(abi::c_arg(1), ARG_ASSOC_KEY);
    asm.push(abi::add_immediate(
        abi::c_arg(2),
        abi::stack_pointer(),
        OFF_ARGC,
    ));
    asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0")); // OBJC_ASSOCIATION_ASSIGN
    asm.call_external("_objc_setAssociatedObject", LIB_OBJC);

    // GUI: run the AppKit event loop on the main thread. [NSApp run] does not
    // return under normal operation; if it ever does, exit cleanly.
    asm.push(abi::label("run_event_loop"));
    asm.load_selector(SEL_RUN.0);
    asm.push(abi::move_register(abi::c_arg(0), REG_APP));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_immediate(abi::c_arg(0), "Integer", "0"));
    asm.call_external("_exit", LIB_SYSTEM);
    asm.push(abi::branch_self());
    asm.push(abi::return_());

    CodeFunction {
        name: "macapp.bootstrap".to_string(),
        symbol: MAIN_SYMBOL.to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        stack_slots: Vec::new(),
        instructions: asm.ins,
        relocations: asm.rel,
    }
}

/// Synthesize and register `MFBTextView : NSTextView` with the transcript's
/// `keyDown:` IMP, leaving the class in `abi::LOCAL[6]`. Both start modes build
/// it: the `Console` start instantiates it at once, the `None` start stashes it
/// for the reconcile to instantiate on the first `setMode(Console)` (bug-699 —
/// without it a mode-switching program's transcript took no keys).
fn emit_textview_class(asm: &mut Asm) {
    // Synthesize MFBTextView : NSTextView overriding keyDown: so the transcript
    // view itself receives typed keys (terminal-style input echoed into the
    // view), instead of a separate input field.
    // cls = objc_allocateClassPair(NSTextView, "MFBTextView", 0)
    asm.external_data(abi::LOCAL[6], CLASS_NS_TEXT_VIEW, LIB_APPKIT);
    asm.local_address(abi::c_arg(1), STR_TEXTVIEW_CLASS.0);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0"));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_objc_allocateClassPair", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[6], abi::c_arg(0))); // new class
                                                                // class_addMethod(cls, @selector(keyDown:), imp, "v@:@")
    asm.load_selector(SEL_KEY_DOWN.0);
    asm.local_address(abi::c_arg(2), KEY_DOWN_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_INPUT_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // bug-699: keyUp: reports the release in raw input mode.
    super::keys::emit_install_key_up(asm, abi::LOCAL[6], super::keys::KEY_UP_SYMBOL);
    // objc_registerClassPair(cls)
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_objc_registerClassPair", LIB_OBJC);
}

/// Synthesize `TermView : NSView`, create the one instance `term::` draws on, and
/// stash it under `TERMVIEW_ASSOC_KEY` (plan-01-term.md §6.3). Needs `REG_APP`;
/// clobbers `abi::LOCAL[6]`/`[7]`. Both start modes build it, so `term::on` in a
/// program that calls `app::setMode` has a surface to show (bug-699).
fn emit_termview_surface(asm: &mut Asm, uses_mouse: bool) {
    // Synthesize TermView : NSView. The grid-state struct is calloc'd and
    // attached as an associated object (see term_init), so the class needs no
    // extra instance bytes.
    // cls = objc_allocateClassPair(NSView, "TermView", 0)
    asm.external_data(abi::LOCAL[6], CLASS_NS_VIEW, LIB_APPKIT);
    asm.local_address(abi::c_arg(1), STR_TERMVIEW_CLASS_NAME.0);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0"));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_objc_allocateClassPair", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[6], abi::c_arg(0))); // new class
                                                                // class_addMethod(cls, @selector(drawRect:), imp, "v@:{CGRect=dddd}")
    asm.load_selector(SEL_DRAW_RECT.0);
    asm.local_address(abi::c_arg(2), TERM_VIEW_DRAW_RECT_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_DRAW_RECT_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(isFlipped), imp, "c@:")
    asm.load_selector(SEL_IS_FLIPPED.0);
    asm.local_address(abi::c_arg(2), TERM_VIEW_IS_FLIPPED_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_IS_FLIPPED_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(mfbWriteString:), imp, "v@:@")
    asm.load_selector(SEL_MFB_WRITE_STRING.0);
    asm.local_address(abi::c_arg(2), MFB_WRITE_STRING_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_WRITE_STRING_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(mfbClear:), imp, "v@:@") — main-thread grid
    // clear (bug-165). The IMP is the existing TERM_CLEAR_SYMBOL helper, which
    // reads only `self` (x0 = the TermView) and ignores `_cmd`/the object arg.
    asm.load_selector(SEL_MFB_CLEAR.0);
    asm.local_address(abi::c_arg(2), TERM_CLEAR_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_WRITE_STRING_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(mfbPresent:), imp, "v@:@") — the
    // main-thread present that publishes the drawn grid to the front buffer.
    asm.load_selector(SEL_MFB_PRESENT.0);
    asm.local_address(abi::c_arg(2), TERM_PRESENT_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_WRITE_STRING_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(mfbDrawLine:), imp, "v@:@") — main-thread
    // draw-line (term::drawHLine/drawVLine). Like mfbClear:, the IMP mutates the
    // cell buffer, so it runs on the main thread; it reads the draw parameters the
    // worker parked in the TermView state and ignores the object arg.
    asm.load_selector(SEL_MFB_DRAW_LINE.0);
    asm.local_address(abi::c_arg(2), MFB_DRAW_LINE_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_WRITE_STRING_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(mfbDrawBox:), imp, "v@:@") — main-thread
    // draw-box (term::drawBox); reads the parked box glyphs + points from state.
    asm.load_selector(SEL_MFB_DRAW_BOX.0);
    asm.local_address(abi::c_arg(2), MFB_DRAW_BOX_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_WRITE_STRING_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(mfbFillRect:), imp, "v@:@") — main-thread
    // fill-rectangle (term::fillRect); reads the parked fill glyph + points.
    asm.load_selector(SEL_MFB_FILL_RECT.0);
    asm.local_address(abi::c_arg(2), MFB_FILL_RECT_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_WRITE_STRING_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(mfbDrawGlyph:), imp, "v@:@") — main-thread
    // single-glyph draw (term::drawGlyph); reads the parked glyph + cell.
    asm.load_selector(SEL_MFB_DRAW_GLYPH.0);
    asm.local_address(abi::c_arg(2), MFB_DRAW_GLYPH_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_WRITE_STRING_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(mfbDrawText:), imp, "v@:@") — main-thread
    // positioned text (term::drawText); the NSString is the object argument.
    asm.load_selector(SEL_MFB_DRAW_TEXT.0);
    asm.local_address(abi::c_arg(2), MFB_DRAW_TEXT_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_WRITE_STRING_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(acceptsFirstResponder), imp, "c@:") — so the
    // TermView can become first responder and receive keyDown: in TUI mode.
    asm.load_selector(SEL_ACCEPTS_FIRST_RESPONDER.0);
    asm.local_address(abi::c_arg(2), TERM_ACCEPTS_FR_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_IS_FLIPPED_TYPES.0); // "c@:"
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(keyDown:), imp, "v@:@")
    asm.load_selector(SEL_KEY_DOWN.0);
    asm.local_address(abi::c_arg(2), TERM_KEY_DOWN_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_INPUT_TYPES.0); // "v@:@"
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // bug-699: keyUp: reports the release in raw input mode.
    super::keys::emit_install_key_up(asm, abi::LOCAL[6], super::keys::KEY_UP_SYMBOL);
    // class_addMethod(cls, @selector(setFrameSize:), imp, "v@:{CGSize=dd}") — the
    // live-window-resize hook: recompute rows/cols and realloc the grid (plan-35-D).
    asm.load_selector(SEL_SET_FRAME_SIZE.0);
    asm.local_address(abi::c_arg(2), TERM_SET_FRAME_SIZE_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_SET_FRAME_SIZE_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // plan-94-C: the eleven cell-coordinate mouse IMPs. Added before the class
    // pair is registered, because `class_addMethod` on a registered class is
    // not the supported way to add a method.
    if uses_mouse {
        mouse_view::emit_install_mouse_imps(asm, abi::LOCAL[6], mouse_view::MouseSurface::Cells);
    }
    // objc_registerClassPair(cls)
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_objc_registerClassPair", LIB_OBJC);
    // tv = [[TermView alloc] initWithFrame:NSMakeRect(0,0,W,H)]
    asm.load_selector(SEL_ALLOC.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[6]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[7], abi::c_arg(0)));
    asm.load_selector(SEL_INIT_FRAME.0);
    emit_double_immediate(asm, abi::FP_SCRATCH[0], 0);
    emit_double_immediate(asm, abi::FP_SCRATCH[1], 0);
    emit_double_immediate(asm, abi::FP_SCRATCH[2], TERM_VIEW_WIDTH);
    emit_double_immediate(asm, abi::FP_SCRATCH[3], TERM_VIEW_HEIGHT);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[7]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[7], abi::c_arg(0))); // TermView instance
                                                                // plan-94-C: without a tracking area the `mouseMoved:` IMP is installed and
                                                                // never called — drags would report and plain motion would not, silently.
    if uses_mouse {
        mouse_view::emit_install_tracking_area(asm, abi::LOCAL[7], false);
    }
    // [tv setAutoresizingMask:NSViewWidthSizable|NSViewHeightSizable]
    asm.load_selector(SEL_SET_AUTORESIZING_MASK.0);
    asm.push(abi::move_immediate(
        abi::c_arg(2),
        "Integer",
        AUTORESIZE_WIDTH_HEIGHT,
    ));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[7]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    // Size + allocate the cell grid from the font metrics.
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[7]));
    asm.call_internal(TERM_INIT_SYMBOL);
    // Stash the TermView on NSApp (its alloc +1 keeps it alive; ASSIGN).
    asm.push(abi::move_register(abi::c_arg(0), REG_APP));
    asm.local_address(abi::c_arg(1), TERMVIEW_ASSOC_KEY);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[7]));
    asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0"));
    asm.call_external("_objc_setAssociatedObject", LIB_OBJC);
}

/// The input-line buffer: an NSMutableString accumulating typed characters until
/// Return, stashed (retained) on NSApp so the `keyDown:` handlers can reach it.
/// Needs `REG_APP`; clobbers `abi::LOCAL[4]`.
fn emit_input_line_buffer(asm: &mut Asm) {
    // Input-line buffer: an NSMutableString accumulating typed characters until
    // Return; stashed (retained) on NSApp so the keyDown: handler can reach it.
    asm.external_data(abi::LOCAL[4], CLASS_NS_MUTABLE_STRING, LIB_FOUNDATION);
    asm.load_selector(SEL_STRING.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[4], abi::c_arg(0))); // input line buffer
    asm.push(abi::move_register(abi::c_arg(0), REG_APP));
    asm.local_address(abi::c_arg(1), INPUT_LINE_KEY);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[4]));
    asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "1")); // OBJC_ASSOCIATION_RETAIN_NONATOMIC
    asm.call_external("_objc_setAssociatedObject", LIB_OBJC);
}

/// Synthesize and install the runtime `MFBAppDelegate : NSObject` on `REG_APP`
/// (plan §5.7, plan-01-term.md §6.4): `applicationShouldTerminateAfterLastWindowClosed:`
/// returns YES (quit on last window close) and `applicationDidFinishLaunching:`
/// spawns the worker thread once launch completes. Extracted from the bootstrap so
/// both the `Console` surface path and the windowless `None` path install it (a
/// `None` program has no window, so the terminate handler never fires — but the
/// launch handler is exactly what spawns its worker under `[NSApp run]`).
/// Requires `REG_APP` to hold the shared `NSApplication`; clobbers `abi::LOCAL[4]`.
fn emit_gui_delegate(
    asm: &mut Asm,
    with_reconcile: bool,
    uses_canvas: bool,
    uses_window: bool,
    window: Option<Reg>,
) {
    // cls = objc_allocateClassPair(NSObject, "MFBAppDelegate", 0)
    asm.external_data(abi::LOCAL[4], CLASS_NS_OBJECT, LIB_OBJC);
    asm.local_address(abi::c_arg(1), STR_DELEGATE_CLASS.0);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0"));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
    asm.call_external("_objc_allocateClassPair", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[4], abi::c_arg(0))); // new class
                                                                // class_addMethod(cls, @selector(applicationShouldTerminate...), imp, "c@:@")
    asm.load_selector(SEL_APP_SHOULD_TERMINATE.0);
    asm.local_address(abi::c_arg(2), SHOULD_TERMINATE_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_DELEGATE_TYPES.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(applicationDidFinishLaunching:), imp, "v@:@")
    // — spawns the worker once launch is complete (plan-01-term.md §6.4).
    asm.load_selector(SEL_APP_DID_FINISH_LAUNCHING.0);
    asm.local_address(abi::c_arg(2), DID_FINISH_LAUNCHING_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_INPUT_TYPES.0); // "v@:@"
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // bug-972: a close request reaches the program instead of ending it. One IMP for
    // both questions: `applicationShouldTerminate:` (Cmd-Q, Quit, the Dock; it answers
    // NSTerminateCancel 0 / NSTerminateNow 1) and, as the window's delegate,
    // `windowShouldClose:` (the close button; NO 0 / YES 1).
    for (selector, types) in [
        (SEL_APP_SHOULD_QUIT.0, STR_QUIT_REPLY_TYPES.0),
        (SEL_WINDOW_SHOULD_CLOSE.0, STR_DELEGATE_TYPES.0),
    ] {
        asm.load_selector(selector);
        asm.local_address(abi::c_arg(2), CLOSE_REQUEST_SYMBOL);
        asm.local_address(abi::c_arg(3), types);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_class_addMethod", LIB_OBJC);
    }
    // class_addMethod(cls, @selector(mfbReconcile:), imp, "v@:@") — plan-62-C
    // Phase 2: the main-thread presentation-mode reconcile the worker marshals to.
    // Only for a program that can change mode (its reconcile IMP is emitted only
    // then); a Console-default program never installs it, so it references no
    // undefined `_mfb_macapp_reconcile` symbol.
    if with_reconcile {
        asm.load_selector(SEL_MFB_RECONCILE.0);
        asm.local_address(abi::c_arg(2), RECONCILE_SYMBOL);
        asm.local_address(abi::c_arg(3), STR_INPUT_TYPES.0); // "v@:@"
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_class_addMethod", LIB_OBJC);
    }
    // class_addMethod(cls, @selector(mfbBlit:), imp, "v@:@") — plan-98-C Phase 3:
    // the main-thread frame blit the worker marshals to.
    //
    // Gated on the program *drawing*, NOT on `with_reconcile`. The two look like the
    // same question and are not: `mfbBlit:`'s IMP is emitted for a program that uses
    // `canvas::`, so installing the method for every `None`-default program left a
    // `class_addMethod` naming an IMP that was never emitted.
    if uses_canvas {
        asm.load_selector(SEL_MFB_BLIT.0);
        asm.local_address(abi::c_arg(2), CANVAS_BLIT_APPLY_SYMBOL);
        asm.local_address(abi::c_arg(3), STR_INPUT_TYPES.0); // "v@:@"
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_class_addMethod", LIB_OBJC);
        // bug-686 Phase 4: `mfbMetalLayer:`, the main-thread half of the direct
        // present — configures, sizes and shows the window's `CAMetalLayer`. Same gate
        // as `mfbBlit:` for the same reason: its IMP exists only for a drawing program.
        asm.load_selector(metal::SEL_MFB_METAL_LAYER.0);
        asm.local_address(abi::c_arg(2), metal::METAL_LAYER_APPLY_SYMBOL);
        asm.local_address(abi::c_arg(3), STR_INPUT_TYPES.0); // "v@:@"
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_class_addMethod", LIB_OBJC);
    }
    // The `app` window members: `mfbSyncWindow:` (the worker's title/fullscreen
    // marshal target) and the two fullscreen-notification IMPs. Gated like
    // `mfbBlit:` — the IMPs exist only for a program that uses a window member.
    if uses_window {
        window::emit_install_window_methods(asm, abi::LOCAL[4]);
    }
    // objc_registerClassPair(cls)
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
    asm.call_external("_objc_registerClassPair", LIB_OBJC);
    // delegate = [[cls alloc] init]; [app setDelegate:delegate]
    asm.load_selector(SEL_ALLOC.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[4], abi::c_arg(0)));
    asm.load_selector(SEL_INIT.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[4], abi::c_arg(0))); // delegate instance
                                                                // plan-98-D Phase 2: publish the delegate for the graphics thread, which cannot
                                                                // ask `NSApp` for it (main-thread-only).
    asm.local_address(abi::c_arg(2), DELEGATE_GLOBAL_SYM);
    asm.push(abi::store_u64(abi::LOCAL[4], abi::c_arg(2), 0));
    // Follow the user's own fullscreen changes into the fullscreen word.
    if uses_window {
        window::emit_observe_call(asm, abi::LOCAL[4]);
    }
    asm.load_selector(SEL_SET_DELEGATE.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[4]));
    asm.push(abi::move_register(abi::c_arg(0), REG_APP));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    // bug-972: and the startup window's delegate (a window the reconcile builds later
    // gets the same, `emit_set_window_delegate`).
    if let Some(window) = window {
        asm.load_selector(SEL_SET_DELEGATE.0);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[4]));
        asm.push(abi::move_register(abi::c_arg(0), window));
        asm.call_external("_objc_msgSend", LIB_OBJC);
    }
}

/// bug-972: `[window setDelegate:<the app delegate>]`, the delegate read from
/// `DELEGATE_GLOBAL_SYM` (main thread, after the bootstrap made it). Clobbers the
/// argument registers.
fn emit_set_window_delegate(asm: &mut Asm, window: Reg) {
    asm.load_selector(SEL_SET_DELEGATE.0);
    asm.local_address(abi::c_arg(2), DELEGATE_GLOBAL_SYM);
    asm.push(abi::load_u64(abi::c_arg(2), abi::c_arg(2), 0));
    asm.push(abi::move_register(abi::c_arg(0), window));
    asm.call_external("_objc_msgSend", LIB_OBJC);
}

/// bug-972: `_mfb_macapp_close_request(self, _cmd, sender)` (main thread), the IMP of
/// both `applicationShouldTerminate:` and `windowShouldClose:`. While the program
/// runs it stores 1 into the `requested` word of `APP_CLOSE_SYMBOL` and answers 0
/// (NSTerminateCancel / NO): the window stays, the process lives, and
/// `app::shouldClose` answers TRUE. A second request stores the same 1. Once the
/// worker reached the finish helper (`finished` is 1, a `--debug` window kept open on
/// the program's last output) it answers 1 (NSTerminateNow / YES), and the close
/// quits as it did before. A leaf: scratch registers only, no call.
pub(super) fn emit_close_request_helper() -> CodeFunction {
    let mut asm = Asm::new(CLOSE_REQUEST_SYMBOL);
    let allow = format!("{CLOSE_REQUEST_SYMBOL}_allow");
    asm.push(abi::label("entry"));
    asm.local_address(abi::SCRATCH[0], APP_CLOSE_SYMBOL);
    asm.push(abi::load_u64(
        abi::SCRATCH[1],
        abi::SCRATCH[0],
        APP_CLOSE_FINISHED,
    ));
    asm.push(abi::compare_immediate(abi::SCRATCH[1], "0"));
    asm.push(abi::branch_ne(&allow));
    asm.push(abi::move_immediate(abi::SCRATCH[1], "Integer", "1"));
    asm.push(abi::store_u64(
        abi::SCRATCH[1],
        abi::SCRATCH[0],
        APP_CLOSE_REQUESTED,
    ));
    asm.push(abi::move_immediate(abi::c_return(0), "Integer", "0"));
    asm.push(abi::return_());
    asm.push(abi::label(&allow));
    asm.push(abi::move_immediate(abi::c_return(0), "Integer", "1"));
    asm.push(abi::return_());
    CodeFunction {
        name: "macapp.closeRequest".to_string(),
        symbol: CLOSE_REQUEST_SYMBOL.to_string(),
        params: Vec::new(),
        returns: "Integer".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        stack_slots: Vec::new(),
        instructions: asm.ins,
        relocations: asm.rel,
    }
}

/// Build a `CodeFunction` from a finished `Asm` for the reconcile helpers (all
/// manual-framed, so `CodeFrame` carries no allocator-managed frame).
fn reconcile_code_function(symbol: &str, asm: Asm) -> CodeFunction {
    CodeFunction {
        name: symbol.to_string(),
        symbol: symbol.to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        stack_slots: Vec::new(),
        instructions: asm.ins,
        relocations: asm.rel,
    }
}

/// plan-62-C Phase 2 (worker side): `_mfb_macapp_reconcile_marshal`. `x0` = the new
/// presentation mode. Boxes it in an NSNumber and marshals `mfbReconcile:` onto the
/// main thread with `waitUntilDone:YES` (so a following `getMode`/io sees the
/// reconciled surface). A no-op when `[NSApp delegate]` is nil — that only happens
/// headless (the delegate is installed only on the `[NSApp run]` paths), where
/// there is no run loop to drain the perform and `waitUntilDone:YES` would deadlock.
pub(super) fn emit_reconcile_marshal_helper() -> CodeFunction {
    let mut asm = Asm::new(RECONCILE_MARSHAL_SYMBOL);
    let frame = 48;
    let skip = format!("{RECONCILE_MARSHAL_SYMBOL}_skip");
    asm.push(abi::label("entry"));
    asm.push(abi::subtract_stack(frame));
    asm.push(abi::store_u64(
        abi::link_register(),
        abi::stack_pointer(),
        0,
    ));
    asm.push(abi::store_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::store_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::store_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::store_u64(abi::LOCAL[3], abi::stack_pointer(), 40));
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0))); // mode (survives the calls)
                                                                // app = [NSApplication sharedApplication]
    asm.external_data(abi::LOCAL[0], CLASS_NS_APPLICATION, LIB_APPKIT);
    asm.load_selector(SEL_SHARED_APPLICATION.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0))); // app
                                                                // delegate = [app delegate]
    asm.load_selector(SEL_DELEGATE.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::compare_immediate(abi::c_arg(0), "0"));
    asm.push(abi::branch_eq(&skip)); // headless: no delegate, no run loop
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0))); // delegate
                                                                // number = [NSNumber numberWithInt:mode]
    asm.external_data(abi::LOCAL[1], CLASS_NS_NUMBER, LIB_FOUNDATION);
    asm.load_selector(SEL_NUMBER_WITH_INT.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[2])); // mode
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // number
                                                                // [delegate performSelectorOnMainThread:@selector(mfbReconcile:)
                                                                //                            withObject:number waitUntilDone:YES]
    asm.load_selector(SEL_MFB_RECONCILE.0);
    asm.push(abi::move_register(abi::LOCAL[3], abi::c_arg(1))); // mfbReconcile: sel
    asm.load_selector(SEL_PERFORM_ON_MAIN.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[3]));
    asm.push(abi::move_register(abi::c_arg(3), abi::LOCAL[1])); // number
    asm.push(abi::move_immediate(abi::c_arg(4), "Integer", "1")); // waitUntilDone: YES
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0])); // delegate
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::label(&skip));
    asm.push(abi::load_u64(abi::link_register(), abi::stack_pointer(), 0));
    asm.push(abi::load_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::load_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::load_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::load_u64(abi::LOCAL[3], abi::stack_pointer(), 40));
    asm.push(abi::add_stack(frame));
    asm.push(abi::return_());
    reconcile_code_function(RECONCILE_MARSHAL_SYMBOL, asm)
}

/// plan-98-C Phase 3 (worker side): `_mfb_macapp_canvas_blit`.
///
/// `x0` = the frame's first pixel, `x1` = width, `x2` = height. Wraps the RGBA8
/// block in a `CGImage` and marshals it to the main thread as `mfbBlit:`.
///
/// **Why a bitmap context rather than `CGImageCreate`.** The direct constructor
/// takes eleven arguments, three of which land on the stack with Apple's packed
/// AArch64 stack-argument rules (an 8-byte pointer, a 1-byte `bool`, then a 4-byte
/// enum) — a layout that is easy to get subtly wrong and whose failure mode is a
/// wrong image rather than a crash. `CGBitmapContextCreate` takes seven, all in
/// registers, and `CGBitmapContextCreateImage` takes one.
///
/// **Why the image outlives the caller's buffer.** `CGBitmapContextCreateImage` is
/// documented to return a *snapshot* — it copies the pixels — so the context can be
/// released immediately and the caller's block is free to become the next frame the
/// moment this returns. That is what makes it safe to pass the collection's payload
/// pointer directly instead of copying it first.
///
/// **Why `waitUntilDone:YES`.** The image is released here, right after the perform.
/// With `NO` the main thread might not have consumed it yet, and releasing it would
/// hand `setContents:` a dead image. Waiting also keeps frames in order, which a
/// renderer wants regardless.
///
/// The bitmap info is `kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big`
/// (`1 | 0x4000`), which is what makes CoreGraphics read the block as R, G, B, A in
/// memory order. The surface is opaque (alpha is always 255), so premultiplied and
/// straight alpha are the same bytes and the choice is free.
pub(super) fn emit_canvas_blit_helper() -> CodeFunction {
    let mut asm = Asm::new(CANVAS_BLIT_SYMBOL);
    let frame = 96;
    let skip = format!("{CANVAS_BLIT_SYMBOL}_skip");
    let no_context = format!("{CANVAS_BLIT_SYMBOL}_no_context");
    asm.push(abi::label("entry"));
    asm.push(abi::subtract_stack(frame));
    asm.push(abi::store_u64(
        abi::link_register(),
        abi::stack_pointer(),
        0,
    ));
    asm.push(abi::store_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::store_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::store_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    // bug-993: every LOCAL the body writes is saved, `LOCAL[3]`/`LOCAL[4]`
    // (`x22`/`x23`) included. They were once reloaded at the exit from slots
    // nothing had written, so each `blitSurface` returned stack garbage in two
    // registers the allocator lets a caller keep a value in across the call.
    asm.push(abi::store_u64(abi::LOCAL[3], abi::stack_pointer(), 32));
    asm.push(abi::store_u64(abi::LOCAL[4], abi::stack_pointer(), 40));
    asm.push(abi::store_u64(abi::LOCAL[5], abi::stack_pointer(), 48));
    // Park the three arguments before any call clobbers them.
    asm.push(abi::move_register(abi::LOCAL[3], abi::mfb_arg(0))); // pixels
    asm.push(abi::move_register(abi::LOCAL[4], abi::mfb_arg(1))); // width
    asm.push(abi::move_register(abi::LOCAL[5], abi::mfb_arg(2))); // height

    // Check for a delegate FIRST — a plain pointer load, no Obj-C. Headless there is
    // none, so this returns having touched nothing: no CoreGraphics objects built
    // and released for nothing, and no message send on a thread that may not make
    // them.
    asm.local_address(abi::LOCAL[0], DELEGATE_GLOBAL_SYM);
    asm.push(abi::load_u64(abi::LOCAL[0], abi::LOCAL[0], 0));
    asm.push(abi::compare_immediate(abi::LOCAL[0], "0"));
    asm.push(abi::branch_eq(&skip)); // delegate in LOCAL[0]

    // space = CGColorSpaceCreateDeviceRGB()
    asm.call_external("_CGColorSpaceCreateDeviceRGB", LIB_COREGRAPHICS);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // colour space

    // ctx = CGBitmapContextCreate(pixels, w, h, 8, w*4, space, 0x4001)
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[3]));
    asm.push(abi::move_register(abi::c_arg(1), abi::LOCAL[4]));
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[5]));
    asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "8"));
    asm.push(abi::move_immediate(abi::SCRATCH[0], "Integer", "4"));
    asm.push(abi::multiply_registers(
        abi::c_arg(4),
        abi::LOCAL[4],
        abi::SCRATCH[0],
    ));
    asm.push(abi::move_register(abi::c_arg(5), abi::LOCAL[1]));
    asm.push(abi::move_immediate(abi::c_arg(6), "Integer", "16385"));
    asm.call_external("_CGBitmapContextCreate", LIB_COREGRAPHICS);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0))); // context
    asm.push(abi::compare_immediate(abi::LOCAL[2], "0"));
    asm.push(abi::branch_eq(&no_context));

    // image = CGBitmapContextCreateImage(ctx) — a snapshot copy of the pixels.
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_CGBitmapContextCreateImage", LIB_COREGRAPHICS);
    asm.push(abi::move_register(abi::LOCAL[3], abi::c_arg(0))); // image (pixels are done with)
                                                                // CGContextRelease(ctx)
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_CGContextRelease", LIB_COREGRAPHICS);
    asm.push(abi::label(&no_context));
    // CGColorSpaceRelease(space)
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_CGColorSpaceRelease", LIB_COREGRAPHICS);
    asm.push(abi::compare_immediate(abi::LOCAL[3], "0"));
    asm.push(abi::branch_eq(&skip));

    // number = [[NSNumber alloc] initWithLongLong:image] — owned, not autoreleased.
    asm.external_data(abi::LOCAL[1], CLASS_NS_NUMBER, LIB_FOUNDATION);
    asm.load_selector(SEL_ALLOC.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0)));
    asm.load_selector(SEL_INIT_WITH_LONG_LONG.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[3]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // number

    // [delegate performSelectorOnMainThread:@selector(mfbBlit:)
    //                            withObject:number waitUntilDone:YES]
    asm.load_selector(SEL_MFB_BLIT.0);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(1))); // mfbBlit: sel
    asm.load_selector(SEL_PERFORM_ON_MAIN.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[2]));
    asm.push(abi::move_register(abi::c_arg(3), abi::LOCAL[1]));
    asm.push(abi::move_immediate(abi::c_arg(4), "Integer", "1"));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.call_external("_objc_msgSend", LIB_OBJC);

    // [number release] — the perform waited, so the main thread is done with it.
    asm.load_selector(SEL_RELEASE.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);

    // CGImageRelease(image) — safe now the main thread has consumed it, because the
    // perform waited. The layer retains whatever it kept.
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[3]));
    asm.call_external("_CGImageRelease", LIB_COREGRAPHICS);

    asm.push(abi::label(&skip));
    asm.push(abi::load_u64(abi::link_register(), abi::stack_pointer(), 0));
    asm.push(abi::load_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::load_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::load_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::load_u64(abi::LOCAL[3], abi::stack_pointer(), 32));
    asm.push(abi::load_u64(abi::LOCAL[4], abi::stack_pointer(), 40));
    asm.push(abi::load_u64(abi::LOCAL[5], abi::stack_pointer(), 48));
    asm.push(abi::add_stack(frame));
    asm.push(abi::return_());
    reconcile_code_function(CANVAS_BLIT_SYMBOL, asm)
}

/// plan-98-D Phase 3 (main thread): `MFBCanvasView setFrameSize:`.
///
/// The window's content view is resized by AppKit, so this is where a user drag
/// becomes a new surface size. It calls `super` to actually resize the view, then
/// publishes the size and signals a redraw — after which the graphics thread renders
/// at the new size with **no program involvement at all**. That is the guarantee
/// `term::` cannot give, and it holds even while the program is blocked in
/// `io::input`.
///
/// The size arrives as two doubles in `d0`/`d1` and is truncated to whole pixels: a
/// surface is an integer number of pixels, and the fractional part of a backing-scaled
/// size has nowhere to go.
pub(super) fn emit_canvas_set_frame_size_helper() -> CodeFunction {
    let mut asm = Asm::new(CANVAS_SET_FRAME_SIZE_SYMBOL);
    // lr@0, x19@8, x20@16, x21@24, x22@32, width bits@40, height bits@48,
    // objc_super{receiver@56, super_class@64}.
    let frame = 80;
    let (off_w, off_h) = (40, 48);
    let (off_super_recv, off_super_cls) = (56, 64);
    asm.push(abi::label("entry"));
    asm.push(abi::subtract_stack(frame));
    asm.push(abi::store_u64(
        abi::link_register(),
        abi::stack_pointer(),
        0,
    ));
    for (reg, off) in [
        (abi::LOCAL[0], 8usize),
        (abi::LOCAL[1], 16),
        (abi::LOCAL[2], 24),
        (abi::LOCAL[3], 32),
    ] {
        asm.push(abi::store_u64(reg, abi::stack_pointer(), off));
    }
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0))); // self

    // Spill the NSSize args; the super call clobbers them.
    asm.push(abi::float_move_x_from_d(
        abi::SCRATCH[0],
        abi::FP_SCRATCH[0],
    ));
    asm.push(abi::store_u64(abi::SCRATCH[0], abi::stack_pointer(), off_w));
    asm.push(abi::float_move_x_from_d(
        abi::SCRATCH[0],
        abi::FP_SCRATCH[1],
    ));
    asm.push(abi::store_u64(abi::SCRATCH[0], abi::stack_pointer(), off_h));

    // [super setFrameSize:newSize]
    asm.push(abi::store_u64(
        abi::LOCAL[0],
        abi::stack_pointer(),
        off_super_recv,
    ));
    asm.external_data(abi::SCRATCH[0], CLASS_NS_VIEW, LIB_APPKIT);
    asm.push(abi::store_u64(
        abi::SCRATCH[0],
        abi::stack_pointer(),
        off_super_cls,
    ));
    asm.load_selector(SEL_SET_FRAME_SIZE.0);
    asm.push(abi::add_immediate(
        abi::c_arg(0),
        abi::stack_pointer(),
        off_super_recv,
    ));
    asm.push(abi::load_u64(abi::SCRATCH[0], abi::stack_pointer(), off_w));
    asm.push(abi::float_move_d_from_x(
        abi::FP_SCRATCH[0],
        abi::SCRATCH[0],
    ));
    asm.push(abi::load_u64(abi::SCRATCH[0], abi::stack_pointer(), off_h));
    asm.push(abi::float_move_d_from_x(
        abi::FP_SCRATCH[1],
        abi::SCRATCH[0],
    ));
    asm.call_external("_objc_msgSendSuper", LIB_OBJC);

    // bug-686 Phase 4: the Metal sublayer follows the view — `[metal setFrame:{0, 0,
    // w, h}]`, in a transaction with actions disabled so it does not animate to the new
    // size behind a live drag. Its DRAWABLE size is the graphics thread's business and
    // follows at the next frame (`emit_metal_layer_apply`); until then the compositor
    // scales the old drawable into the new frame, as the software path's `CALayer`
    // stretches its old contents. No layer yet — the view's own `initWithFrame:` runs
    // this before the build creates one — is simply nothing to move.
    let no_metal_layer = format!("{CANVAS_SET_FRAME_SIZE_SYMBOL}_no_metal_layer");
    asm.local_address(
        abi::LOCAL[3],
        crate::codegen::runtime::canvas::GRAPHICS_STATE_SYMBOL,
    );
    asm.push(abi::load_u64(
        abi::LOCAL[3],
        abi::LOCAL[3],
        crate::codegen::runtime::canvas::GRAPHICS_OFFSET_MTL_LAYER,
    ));
    asm.push(abi::compare_immediate(abi::LOCAL[3], "0"));
    asm.push(abi::branch_eq(&no_metal_layer));
    metal::emit_transaction_begin(&mut asm);
    asm.load_selector(metal::SEL_SET_LAYER_FRAME.0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[0], 0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[1], 0);
    asm.push(abi::load_u64(abi::SCRATCH[0], abi::stack_pointer(), off_w));
    asm.push(abi::float_move_d_from_x(
        abi::FP_SCRATCH[2],
        abi::SCRATCH[0],
    ));
    asm.push(abi::load_u64(abi::SCRATCH[0], abi::stack_pointer(), off_h));
    asm.push(abi::float_move_d_from_x(
        abi::FP_SCRATCH[3],
        abi::SCRATCH[0],
    ));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[3]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    metal::emit_transaction_commit(&mut asm);
    asm.push(abi::label(&no_metal_layer));

    // width/height as whole pixels, into callee-saved registers the publish reads.
    asm.push(abi::load_u64(abi::SCRATCH[0], abi::stack_pointer(), off_w));
    asm.push(abi::float_move_d_from_x(
        abi::FP_SCRATCH[0],
        abi::SCRATCH[0],
    ));
    asm.push(abi::float_convert_to_signed_x(
        abi::LOCAL[1],
        abi::FP_SCRATCH[0],
    ));
    asm.push(abi::load_u64(abi::SCRATCH[0], abi::stack_pointer(), off_h));
    asm.push(abi::float_move_d_from_x(
        abi::FP_SCRATCH[0],
        abi::SCRATCH[0],
    ));
    asm.push(abi::float_convert_to_signed_x(
        abi::LOCAL[2],
        abi::FP_SCRATCH[0],
    ));

    // Publish the size, then ask for the repaint that uses it. Publishing without
    // signalling would leave the new size sitting unread until something else
    // happened to want a frame.
    crate::codegen::runtime::canvas::emit_publish_surface_size(
        CANVAS_SET_FRAME_SIZE_SYMBOL,
        abi::LOCAL[3],
        abi::LOCAL[1],
        abi::LOCAL[2],
        &mut asm.ins,
        &mut asm.rel,
    );
    // Call the emitted `canvas::signalRedraw` helper rather than re-emitting its
    // body: this is physical-register bootstrap code and that emitter expects a vreg
    // allocator. The symbol is the registry's derived name; a rename breaks the link
    // step loudly ("internal relocation target ... is not defined") rather than
    // silently dropping the repaint. Its argument is 0: a redraw that is owed, not a
    // pointer change (plan-172-K).
    asm.push(abi::move_immediate(abi::mfb_arg(0), "Integer", "0"));
    asm.call_internal(CANVAS_SIGNAL_REDRAW_SYMBOL);

    asm.push(abi::load_u64(abi::link_register(), abi::stack_pointer(), 0));
    for (reg, off) in [
        (abi::LOCAL[0], 8usize),
        (abi::LOCAL[1], 16),
        (abi::LOCAL[2], 24),
        (abi::LOCAL[3], 32),
    ] {
        asm.push(abi::load_u64(reg, abi::stack_pointer(), off));
    }
    asm.push(abi::add_stack(frame));
    asm.push(abi::return_());
    reconcile_code_function(CANVAS_SET_FRAME_SIZE_SYMBOL, asm)
}

/// plan-98-C Phase 3 (main thread): the `mfbBlit:` IMP. `x2` = the boxed
/// `CGImageRef`.
///
/// Sets the image as the canvas layer's `contents`. A missing canvas view or layer
/// is not an error — the program may have left canvas mode between the render and
/// the perform, and dropping the frame is the right answer.
pub(super) fn emit_canvas_blit_apply_helper() -> CodeFunction {
    let mut asm = Asm::new(CANVAS_BLIT_APPLY_SYMBOL);
    let frame = 48;
    let done = format!("{CANVAS_BLIT_APPLY_SYMBOL}_done");
    asm.push(abi::label("entry"));
    asm.push(abi::subtract_stack(frame));
    asm.push(abi::store_u64(
        abi::link_register(),
        abi::stack_pointer(),
        0,
    ));
    asm.push(abi::store_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::store_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::store_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(2))); // boxed image

    // image = [number longLongValue]
    asm.load_selector(SEL_LONG_LONG_VALUE.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0))); // CGImageRef

    // view = objc_getAssociatedObject([NSApplication sharedApplication], CANVAS_VIEW_ASSOC_KEY)
    asm.external_data(abi::LOCAL[0], CLASS_NS_APPLICATION, LIB_APPKIT);
    asm.load_selector(SEL_SHARED_APPLICATION.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0)));
    asm.local_address(abi::c_arg(1), CANVAS_VIEW_ASSOC_KEY);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.call_external("_objc_getAssociatedObject", LIB_OBJC);
    asm.push(abi::compare_immediate(abi::c_arg(0), "0"));
    asm.push(abi::branch_eq(&done));
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // canvas view

    // layer = [view layer]
    asm.load_selector(SEL_LAYER.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::compare_immediate(abi::c_arg(0), "0"));
    asm.push(abi::branch_eq(&done));
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // layer

    // [layer setContents:(id)image]
    asm.load_selector(SEL_SET_CONTENTS.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[2]));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);

    // bug-686 Phase 4: a CPU frame — software, or a GPU frame read back (headless has no
    // delegate and never gets here; a `--debug` dump, damage mode, or a frame whose
    // drawable was unavailable does) — must not sit under a Metal sublayer still
    // showing the last presented drawable. Hide it, in the same main-thread turn that
    // set the contents, so the compositor never shows one without the other. Only when
    // it is shown: a window that stays in software pays one load a frame.
    asm.local_address(
        abi::LOCAL[0],
        crate::codegen::runtime::canvas::GRAPHICS_STATE_SYMBOL,
    );
    asm.push(abi::load_u64(
        abi::SCRATCH[0],
        abi::LOCAL[0],
        crate::codegen::runtime::canvas::GRAPHICS_OFFSET_MTL_LAYER_SHOWN,
    ));
    asm.push(abi::compare_immediate(abi::SCRATCH[0], "0"));
    asm.push(abi::branch_eq(&done));
    asm.push(abi::load_u64(
        abi::LOCAL[1],
        abi::LOCAL[0],
        crate::codegen::runtime::canvas::GRAPHICS_OFFSET_MTL_LAYER,
    ));
    asm.push(abi::compare_immediate(abi::LOCAL[1], "0"));
    asm.push(abi::branch_eq(&done));
    metal::emit_transaction_begin(&mut asm);
    asm.load_selector(metal::SEL_SET_HIDDEN.0);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "1"));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    metal::emit_transaction_commit(&mut asm);
    asm.push(abi::move_immediate(abi::SCRATCH[0], "Integer", "0"));
    asm.push(abi::store_u64(
        abi::SCRATCH[0],
        abi::LOCAL[0],
        crate::codegen::runtime::canvas::GRAPHICS_OFFSET_MTL_LAYER_SHOWN,
    ));

    asm.push(abi::label(&done));
    asm.push(abi::load_u64(abi::link_register(), abi::stack_pointer(), 0));
    asm.push(abi::load_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::load_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::load_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::add_stack(frame));
    asm.push(abi::return_());
    reconcile_code_function(CANVAS_BLIT_APPLY_SYMBOL, asm)
}

/// plan-62-C Phase 2 (main thread): `_mfb_macapp_reconcile_build`. Builds a fresh
/// transcript window for the first `None`→`Console` switch (a `None`-start program
/// has no startup window). A plain non-editable `NSTextView` as the content view is
/// enough for `io::print` output routing (the write helper appends to its text
/// storage). Stashes the window under `WINDOW_ASSOC_KEY` and the text view under
/// both `ASSOC_KEY` (io routing) and `RECONCILE_TV_KEY` (so a later re-`Console`
/// can re-point `ASSOC_KEY` without rebuilding). Returns the window in `x0`.
pub(super) fn emit_reconcile_build_helper() -> CodeFunction {
    let mut asm = Asm::new(RECONCILE_BUILD_SYMBOL);
    let frame = 48;
    asm.push(abi::label("entry"));
    asm.push(abi::subtract_stack(frame));
    asm.push(abi::store_u64(
        abi::link_register(),
        abi::stack_pointer(),
        0,
    ));
    asm.push(abi::store_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::store_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::store_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    // app
    asm.external_data(abi::LOCAL[0], CLASS_NS_APPLICATION, LIB_APPKIT);
    asm.load_selector(SEL_SHARED_APPLICATION.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0))); // app
                                                                // window = [[NSWindow alloc] initWithContentRect:NSMakeRect(100,100,900,640)
                                                                //                            styleMask:.. backing:.. defer:NO]
    asm.external_data(abi::LOCAL[1], CLASS_NS_WINDOW, LIB_APPKIT);
    asm.load_selector(SEL_ALLOC.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0)));
    asm.load_selector(SEL_INIT_WINDOW.0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[0], 100);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[1], 100);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[2], 900);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[3], 640);
    asm.push(abi::move_immediate(
        abi::c_arg(2),
        "Integer",
        WINDOW_STYLE_MASK,
    ));
    asm.push(abi::move_immediate(
        abi::c_arg(3),
        "Integer",
        BACKING_BUFFERED,
    ));
    asm.push(abi::move_immediate(abi::c_arg(4), "Integer", "0")); // defer: NO
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // window
                                                                // [window setTitle:@"MFBASIC App"] — the same title the Console-start bootstrap
                                                                // gives its window. Without it a window first shown by `setMode` had an empty
                                                                // title bar, and `app::getTitle` (which reports the default) disagreed with it.
    build_nsstring_from_cstring(&mut asm, abi::LOCAL[2], STR_TITLE.0);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0)));
    asm.load_selector(SEL_SET_TITLE.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[2]));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    // tv = [[MFBTextView alloc] initWithFrame:NSMakeRect(0,0,900,640)] — the class
    // the bootstrap registered with the transcript's `keyDown:`, so this window
    // takes keys like a Console-start one (bug-699). A plain NSTextView only when
    // none was registered (headless, where no window is ever shown).
    let tv_class_ready = format!("{RECONCILE_BUILD_SYMBOL}_tv_class_ready");
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.local_address(abi::c_arg(1), RECONCILE_TV_CLASS_KEY);
    asm.call_external("_objc_getAssociatedObject", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0)));
    asm.push(abi::compare_immediate(abi::LOCAL[2], "0"));
    asm.push(abi::branch_ne(&tv_class_ready));
    asm.external_data(abi::LOCAL[2], CLASS_NS_TEXT_VIEW, LIB_APPKIT);
    asm.push(abi::label(&tv_class_ready));
    asm.load_selector(SEL_ALLOC.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0)));
    asm.load_selector(SEL_INIT_FRAME.0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[0], 0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[1], 0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[2], 900);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[3], 640);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0))); // tv
                                                                // [tv setEditable:NO]
    asm.load_selector(SEL_SET_EDITABLE.0);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0"));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    // [window setContentView:tv]
    asm.load_selector(SEL_SET_CONTENT_VIEW.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[2]));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    // Stash window + transcript so subsequent toggles and the io helpers reach them.
    // The transcript is also what `term::off` swaps back in (`SCROLLVIEW_ASSOC_KEY`
    // is the Console-start transcript's container; this window's content view is
    // the text view itself).
    for (key, value) in [
        (WINDOW_ASSOC_KEY, abi::LOCAL[1]),
        (ASSOC_KEY, abi::LOCAL[2]),
        (RECONCILE_TV_KEY, abi::LOCAL[2]),
        (SCROLLVIEW_ASSOC_KEY, abi::LOCAL[2]),
    ] {
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
        asm.local_address(abi::c_arg(1), key);
        asm.push(abi::move_register(abi::c_arg(2), value));
        asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0")); // OBJC_ASSOCIATION_ASSIGN
        asm.call_external("_objc_setAssociatedObject", LIB_OBJC);
    }
    // bug-972: the app delegate is the window's delegate too, so the close button asks
    // it `windowShouldClose:` -- a running program is told, not closed.
    emit_set_window_delegate(&mut asm, abi::LOCAL[1]);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1])); // return the window
    asm.push(abi::load_u64(abi::link_register(), abi::stack_pointer(), 0));
    asm.push(abi::load_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::load_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::load_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::add_stack(frame));
    asm.push(abi::return_());
    reconcile_code_function(RECONCILE_BUILD_SYMBOL, asm)
}

/// plan-98-A Phase 3 (main thread): `_mfb_macapp_reconcile_canvas`. `x0` = the
/// shared `NSApplication`. Reconciles the surface *into* `Mode.Canvas` and returns
/// the window in `x0`.
///
/// The canvas surface is a bare layer-backed `NSView` swapped in as the window's
/// content view — a substitute for the transcript / TermView, not a second window,
/// so it inherits the existing `NSWindow`, its key handling and its teardown. No
/// renderer is attached and nothing is drawn: plan-98-E replaces (or hosts a
/// `CAMetalLayer` on) `[view layer]`, which `setWantsLayer:YES` is what makes
/// non-nil.
///
/// Lifetime, and why nothing leaks across an enter → exit → re-enter cycle. The
/// view is `alloc`'d once (retain count 1) and installed with `setContentView:`
/// (the window retains it → 2). That `alloc` reference is deliberately never
/// released, exactly as [`emit_reconcile_build_helper`] does for the transcript
/// view: leaving canvas mode swaps the content view away, the window releases its
/// retain, and the count falls back to 1 rather than to 0. So the view stashed under
/// `CANVAS_VIEW_ASSOC_KEY` (an `OBJC_ASSOCIATION_ASSIGN`, non-retaining key) stays
/// valid, re-entry reuses it instead of allocating a second one, and the associated
/// pointer never dangles. Releasing here would invert both properties: the stash
/// would dangle on exit and re-entry would message a freed view.
///
/// `ASSOC_KEY` is cleared on the way in, so `io::` writes degrade to the fd sink
/// while in canvas mode — a canvas surface has no transcript to append to. That is
/// the write half of the mode's I/O contract; the read half (window key events) is
/// Phase 4.
pub(super) fn emit_reconcile_canvas_helper(uses_canvas: bool, uses_mouse: bool) -> CodeFunction {
    let mut asm = Asm::new(RECONCILE_CANVAS_SYMBOL);
    let frame = 48;
    let have_window = format!("{RECONCILE_CANVAS_SYMBOL}_have_window");
    let have_view = format!("{RECONCILE_CANVAS_SYMBOL}_have_view");
    asm.push(abi::label("entry"));
    asm.push(abi::subtract_stack(frame));
    asm.push(abi::store_u64(
        abi::link_register(),
        abi::stack_pointer(),
        0,
    ));
    asm.push(abi::store_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::store_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::store_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::store_u64(abi::LOCAL[3], abi::stack_pointer(), 32));
    asm.push(abi::store_u64(abi::LOCAL[4], abi::stack_pointer(), 40));
    // The layer and its background colour must both survive a `load_selector`, so they
    // live in callee-saved registers — and a callee-saved register this helper uses is
    // one this helper must save. The frame is 48 bytes and only 32 were spoken for.
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0))); // app

    // window = objc_getAssociatedObject(app, WINDOW_ASSOC_KEY), building one if the
    // program has never presented a surface (a canvas-first program never took the
    // `None`->`Console` path, so no window exists yet).
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.local_address(abi::c_arg(1), WINDOW_ASSOC_KEY);
    asm.call_external("_objc_getAssociatedObject", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0)));
    asm.push(abi::compare_immediate(abi::LOCAL[1], "0"));
    asm.push(abi::branch_ne(&have_window));
    asm.call_internal(RECONCILE_BUILD_SYMBOL);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // window
    asm.push(abi::label(&have_window));

    // view = objc_getAssociatedObject(app, CANVAS_VIEW_ASSOC_KEY), building one the
    // first time canvas mode is entered.
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.local_address(abi::c_arg(1), CANVAS_VIEW_ASSOC_KEY);
    asm.call_external("_objc_getAssociatedObject", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0)));
    asm.push(abi::compare_immediate(abi::LOCAL[2], "0"));
    asm.push(abi::branch_ne(&have_view));

    // plan-98-A Phase 4: synthesize `MFBCanvasView : NSView`, overriding exactly the
    // two methods that make window keys reach the `io::` input path —
    // `acceptsFirstResponder` (a plain NSView returns NO, so it would never be made
    // first responder) and `keyDown:` (writes the key's UTF-8 to the window input
    // pipe). Same two overrides `TermView` adds, same pipe.
    //
    // cls = objc_allocateClassPair(NSView, "MFBCanvasView", 0)
    asm.external_data(abi::LOCAL[2], CLASS_NS_VIEW, LIB_APPKIT);
    asm.local_address(abi::c_arg(1), STR_CANVASVIEW_CLASS.0);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0"));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_allocateClassPair", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0))); // new class
                                                                // class_addMethod(cls, @selector(acceptsFirstResponder), imp, "c@:")
    asm.load_selector(SEL_ACCEPTS_FIRST_RESPONDER.0);
    asm.local_address(abi::c_arg(2), CANVAS_ACCEPTS_FR_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_IS_FLIPPED_TYPES.0); // "c@:"
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // class_addMethod(cls, @selector(keyDown:), imp, "v@:@")
    asm.load_selector(SEL_KEY_DOWN.0);
    asm.local_address(abi::c_arg(2), CANVAS_KEY_DOWN_SYMBOL);
    asm.local_address(abi::c_arg(3), STR_INPUT_TYPES.0); // "v@:@"
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_class_addMethod", LIB_OBJC);
    // bug-699: keyUp: reports every release (a canvas is always raw).
    super::keys::emit_install_key_up(&mut asm, abi::LOCAL[2], super::keys::CANVAS_KEY_UP_SYMBOL);
    // class_addMethod(cls, @selector(setFrameSize:), imp, "v@:{CGSize=dd}") —
    // plan-98-D Phase 3: a user drag becomes a new surface size here.
    //
    // Gated on the program *drawing*, like `mfbBlit:`: the IMP calls the emitted
    // `canvas::signalRedraw`, which only exists for a canvas program, so installing
    // it for every `None`-default program named an IMP that was never emitted.
    if uses_canvas {
        asm.load_selector(SEL_SET_FRAME_SIZE.0);
        asm.local_address(abi::c_arg(2), CANVAS_SET_FRAME_SIZE_SYMBOL);
        asm.local_address(abi::c_arg(3), STR_SET_FRAME_SIZE_TYPES.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
        asm.call_external("_class_addMethod", LIB_OBJC);
        // plan-155-A: `mfbScreenChanged:`, the display-rate observer's method. Same
        // gate: its IMP publishes into the canvas graphics state.
        display::emit_install_screen_changed_method(&mut asm, abi::LOCAL[2]);
    }
    // plan-94-C: the pixel-coordinate mouse IMPs, before registration for the same
    // reason `TermView`'s are. Only a canvas program has them: they read the canvas
    // graphics state, which exists only then (`emit_mouse_imps`).
    //
    // plan-172-J: and EVERY canvas program has them, mouse members or not — they
    // publish the pointer. `uses_mouse` is unused here for that reason; it still
    // decides what the IMPs do after publishing.
    let _ = uses_mouse;
    if uses_canvas {
        mouse_view::emit_install_mouse_imps(
            &mut asm,
            abi::LOCAL[2],
            mouse_view::MouseSurface::Pixels,
        );
    }
    // objc_registerClassPair(cls)
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_registerClassPair", LIB_OBJC);

    // view = [[MFBCanvasView alloc] initWithFrame:NSMakeRect(0, 0, 900, 640)]
    asm.load_selector(SEL_ALLOC.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0)));
    asm.load_selector(SEL_INIT_FRAME.0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[0], 0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[1], 0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[2], 900);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[3], 640);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0))); // view
                                                                // plan-94-C: the canvas view needs the same tracking area the term view does,
                                                                // and for the same reason — `mouseMoved:` is delivered only on request.
    if uses_canvas {
        mouse_view::emit_install_tracking_area(&mut asm, abi::LOCAL[2], true);
    }

    // [view setWantsLayer:YES] — the whole point of the canvas surface. Without it
    // `[view layer]` is nil and plan-98-E has nothing to attach a CAMetalLayer to.
    asm.load_selector(SEL_SET_WANTS_LAYER.0);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "1"));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    // [view layer] — force the backing layer to be created now rather than lazily at
    // first display, so the native handle is retrievable the moment `setMode`
    // returns rather than only after the first frame.
    asm.load_selector(SEL_LAYER.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_msgSend", LIB_OBJC);

    // [layer setBackgroundColor:CGColorCreateGenericRGB(0, 0, 0, 1)] — opaque black.
    //
    // A layer-backed view is transparent by default, so until the first frame lands
    // the canvas is whatever the window is, and the three backends' own clears could
    // not fix that: the layer is *under* them. The software surface fills opaque black
    // (`canvas::newSurface`), Vulkan's clear value is opaque black, and Metal's
    // `setClearColor:` is now explicit — this is the fourth surface in that list.
    //
    // The colour is created once at build and never released, exactly like the view's
    // own `alloc` reference: it lives as long as the layer does.
    // **Both the layer and the colour are parked in callee-saved registers before the
    // selector is looked up.** `load_selector` is not a passive helper: it writes the
    // selector name's address into `x0` and then *calls* `sel_registerName`, so anything
    // left in an argument register is gone. Reading `c_arg(0)` after it — as the first
    // version of this did — hands `setBackgroundColor:` the selector instead of the
    // colour, and `CFRetain` dies on the misaligned pointer with `EXC_ARM_DA_ALIGN`,
    // inside CoreFoundation, several frames from anything this file wrote.
    asm.push(abi::move_register(abi::LOCAL[3], abi::c_return(0))); // layer
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[0], 0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[1], 0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[2], 0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[3], 1);
    asm.call_external("_CGColorCreateGenericRGB", LIB_COREGRAPHICS);
    asm.push(abi::move_register(abi::LOCAL[4], abi::c_return(0))); // the CGColorRef
    asm.load_selector(SEL_SET_BACKGROUND_COLOR.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[4]));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[3]));
    asm.call_external("_objc_msgSend", LIB_OBJC);

    // bug-686 Phase 4: the `CAMetalLayer` a GPU frame is presented into, as a HIDDEN
    // sublayer of the backing layer. A sublayer rather than the backing layer itself,
    // so the software path is untouched: it keeps setting the backing layer's
    // `contents`, and the Metal layer is shown only while GPU frames are actually being
    // presented into it (`emit_metal_layer_apply`) and hidden again the moment a
    // software or readback frame lands (`emit_canvas_blit_apply_helper`).
    //
    // Created here, once, with the view it belongs to — never headless, where no view
    // is built, so a headless run's `…_MTL_LAYER` stays zero and every GPU frame there
    // takes the readback path. Owned by this `alloc` reference for the life of the
    // process, exactly like the view (re-entering canvas mode reuses both).
    //
    // Its frame is the view's bounds, kept there by the view's `setFrameSize:`
    // (`emit_canvas_set_frame_size_helper`); the build's own frame is the view's
    // initial one. The colour in `LOCAL[4]` is not needed again, so it takes the layer.
    if uses_canvas {
        let no_metal_layer = format!("{RECONCILE_CANVAS_SYMBOL}_no_metal_layer");
        asm.external_data(
            abi::LOCAL[4],
            metal::CLASS_CA_METAL_LAYER,
            metal::LIB_QUARTZCORE,
        );
        asm.load_selector(SEL_ALLOC.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[4], abi::c_return(0)));
        asm.load_selector(SEL_INIT.0);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        asm.push(abi::move_register(abi::LOCAL[4], abi::c_return(0)));
        asm.push(abi::compare_immediate(abi::LOCAL[4], "0"));
        asm.push(abi::branch_eq(&no_metal_layer));
        // [metal setHidden:YES] — before it joins the tree, so it is never visible
        // holding nothing over the software frame.
        asm.load_selector(metal::SEL_SET_HIDDEN.0);
        asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "1"));
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        // [metal setFrame:NSMakeRect(0, 0, 900, 640)] — the view's own initial frame.
        asm.load_selector(metal::SEL_SET_LAYER_FRAME.0);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[0], 0);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[1], 0);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[2], 900);
        emit_double_immediate(&mut asm, abi::FP_SCRATCH[3], 640);
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[4]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        // [backing addSublayer:metal]
        asm.load_selector(metal::SEL_ADD_SUBLAYER.0);
        asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[4]));
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[3]));
        asm.call_external("_objc_msgSend", LIB_OBJC);
        // Publish it for the graphics thread. Last, after it is fully set up: the
        // graphics thread takes a non-zero `…_MTL_LAYER` as "a window layer exists".
        asm.local_address(
            abi::SCRATCH[0],
            crate::codegen::runtime::canvas::GRAPHICS_STATE_SYMBOL,
        );
        asm.push(abi::store_u64(
            abi::LOCAL[4],
            abi::SCRATCH[0],
            crate::codegen::runtime::canvas::GRAPHICS_OFFSET_MTL_LAYER,
        ));
        asm.push(abi::label(&no_metal_layer));
        // plan-155-A: republish the display rate whenever the window changes screen.
        // Registered once, with the view that carries the method. The layer and the
        // colour registers are free by now, and both are callee-saved.
        display::emit_observe_screen_changes(&mut asm, abi::LOCAL[2], abi::LOCAL[3], abi::LOCAL[4]);
    }

    // Stash the view (ASSIGN — see the doc comment on the retain-count reasoning).
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.local_address(abi::c_arg(1), CANVAS_VIEW_ASSOC_KEY);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[2]));
    asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0")); // OBJC_ASSOCIATION_ASSIGN
    asm.call_external("_objc_setAssociatedObject", LIB_OBJC);
    asm.push(abi::label(&have_view));

    // [window setContentView:view]
    asm.load_selector(SEL_SET_CONTENT_VIEW.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[2]));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    // plan-98-A Phase 4: [window makeFirstResponder:view]. `acceptsFirstResponder`
    // only makes the view *eligible*; without this the transcript view (or nothing)
    // keeps focus and `keyDown:` is never delivered to the canvas. Re-sent on every
    // canvas entry, not just at build, because leaving canvas mode moves focus with
    // the content view.
    asm.load_selector(SEL_MAKE_FIRST_RESPONDER.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[2]));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    // plan-155-A: publish the display rate for the window the surface is now in. On
    // every canvas entry rather than only at build: it costs three sends, and a window
    // that moved screens while out of canvas mode still reports correctly.
    if uses_canvas {
        asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
        asm.call_internal(display::DISPLAY_RATE_SYMBOL);
    }

    // Clear ASSOC_KEY: io writes degrade to the fd sink in canvas mode.
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.local_address(abi::c_arg(1), ASSOC_KEY);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0")); // nil
    asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0")); // ASSIGN
    asm.call_external("_objc_setAssociatedObject", LIB_OBJC);

    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1])); // return the window
    asm.push(abi::load_u64(abi::link_register(), abi::stack_pointer(), 0));
    asm.push(abi::load_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::load_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::load_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::load_u64(abi::LOCAL[3], abi::stack_pointer(), 32));
    asm.push(abi::load_u64(abi::LOCAL[4], abi::stack_pointer(), 40));
    asm.push(abi::add_stack(frame));
    asm.push(abi::return_());
    reconcile_code_function(RECONCILE_CANVAS_SYMBOL, asm)
}

/// plan-98-A Phase 4: IMP for `MFBCanvasView acceptsFirstResponder` (returns YES).
/// A plain `NSView` returns NO, so without this override the canvas view can never
/// become the window's first responder and `keyDown:` is never delivered — the
/// window would swallow every keystroke and `io::readKey` in canvas mode would
/// block forever.
pub(super) fn emit_canvas_accepts_first_responder() -> CodeFunction {
    let mut asm = Asm::new(CANVAS_ACCEPTS_FR_SYMBOL);
    asm.push(abi::label("entry"));
    asm.push(abi::move_immediate(abi::c_arg(0), "Integer", "1")); // YES
    asm.push(abi::return_());
    CodeFunction {
        name: "macapp.canvas.acceptsFirstResponder".to_string(),
        symbol: CANVAS_ACCEPTS_FR_SYMBOL.to_string(),
        params: Vec::new(),
        returns: "Boolean".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        stack_slots: Vec::new(),
        instructions: asm.ins,
        relocations: asm.rel,
    }
}

/// plan-98-A Phase 4: IMP for `MFBCanvasView keyDown:`
/// (`void keyDown:(id self /*x0*/, SEL _cmd, NSEvent *event /*x2*/)`).
///
/// Injects the key event into the window input pipe — the fd the worker's `io::`
/// readers drain as fd 0 — in the kitty keyboard-protocol form (bug-699), through
/// the shared translator (`keys::emit_key_inject_helper`). There is **no echo and
/// no line buffering**: that is the difference from the transcript and `TermView`
/// handlers, which echo into a text surface and buffer a line in line mode. A
/// canvas has no text surface, so it is always raw; `io::readLine` assembles a
/// line from the key events itself.
///
/// Runs on the main thread (AppKit event dispatch). The pipe's write end is
/// `O_NONBLOCK` (bug-114), so a full pipe drops this key rather than deadlocking the
/// UI thread against a worker that is not reading.
pub(super) fn emit_canvas_key_down_helper() -> CodeFunction {
    let mut asm = Asm::new(CANVAS_KEY_DOWN_SYMBOL);
    asm.push(abi::label("entry"));
    asm.push(abi::subtract_stack(16));
    asm.push(abi::store_u64(
        abi::link_register(),
        abi::stack_pointer(),
        0,
    ));
    // bug-699: every key event — Return and the keys with no character
    // included — in the kitty keyboard-protocol form.
    asm.push(abi::move_register(abi::c_arg(0), abi::c_arg(2))); // event
    asm.push(abi::move_immediate(abi::c_arg(1), "Integer", "0")); // press/repeat
    asm.call_internal(super::keys::KEY_INJECT_SYMBOL);
    asm.push(abi::load_u64(abi::link_register(), abi::stack_pointer(), 0));
    asm.push(abi::add_stack(16));
    asm.push(abi::return_());
    CodeFunction {
        name: "macapp.canvas.keyDown".to_string(),
        symbol: CANVAS_KEY_DOWN_SYMBOL.to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        stack_slots: Vec::new(),
        instructions: asm.ins,
        relocations: asm.rel,
    }
}

/// plan-98-A Phase 3 (main thread): tear the canvas surface down on the way *out*
/// of `Mode.Canvas`. `x0` = the shared `NSApplication`, `x1` = the window (may be
/// nil). Restores the transcript view as the content view, which releases the
/// window's retain on the canvas view.
///
/// A no-op when no canvas view was ever built, so the `Console` and `None` arms can
/// call it unconditionally rather than each carrying their own "was I in canvas?"
/// test — the mode we are leaving is not recorded anywhere, so a conditional would
/// have to invent that state.
fn emit_canvas_teardown(asm: &mut Asm, app: Reg, window: Reg, scratch: Reg, label: &str) {
    let done = format!("{label}_no_canvas");
    // view = objc_getAssociatedObject(app, CANVAS_VIEW_ASSOC_KEY)
    asm.push(abi::move_register(abi::c_arg(0), app));
    asm.local_address(abi::c_arg(1), CANVAS_VIEW_ASSOC_KEY);
    asm.call_external("_objc_getAssociatedObject", LIB_OBJC);
    asm.push(abi::compare_immediate(abi::c_arg(0), "0"));
    asm.push(abi::branch_eq(&done));
    // Nothing to restore the content view *to* without a window.
    asm.push(abi::compare_immediate(window, "0"));
    asm.push(abi::branch_eq(&done));
    // tv = objc_getAssociatedObject(app, RECONCILE_TV_KEY)
    asm.push(abi::move_register(abi::c_arg(0), app));
    asm.local_address(abi::c_arg(1), RECONCILE_TV_KEY);
    asm.call_external("_objc_getAssociatedObject", LIB_OBJC);
    asm.push(abi::move_register(scratch, abi::c_arg(0)));
    asm.push(abi::compare_immediate(scratch, "0"));
    asm.push(abi::branch_eq(&done));
    // [window setContentView:tv] — drops the window's retain on the canvas view.
    asm.load_selector(SEL_SET_CONTENT_VIEW.0);
    asm.push(abi::move_register(abi::c_arg(2), scratch));
    asm.push(abi::move_register(abi::c_arg(0), window));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::label(&done));
}

/// plan-62-C Phase 2 / plan-98-A Phase 3 (main thread): `mfbReconcile:` IMP. `x2` =
/// the boxed new mode (`NSNumber`). Reconciles the window surface to the mode:
///
/// - `Console` (0) builds (first time) or re-shows the window and re-points
///   `ASSOC_KEY` at the transcript (io → transcript).
/// - `None` (1) clears `ASSOC_KEY` (io → stdout fd) and orders the window out.
/// - `Canvas` (2) installs the layer-backed canvas view as the content view and
///   shows the window ([`emit_reconcile_canvas_helper`]).
///
/// Both of the non-canvas arms run the canvas teardown first, so leaving canvas mode
/// by *either* route restores the transcript content view and releases the window's
/// retain on the canvas view. The dispatch is an explicit three-way test rather than
/// the old "`0` or not-`0`": with a third variant, "not Console" no longer implies
/// `None`, and treating `Canvas` as `None` would order the window out the instant a
/// program entered canvas mode.
///
/// Only `None`-start programs ever reach here (a program referencing `setMode` is
/// always `None`-start; a `Console`-start program never references it), so this never
/// touches a startup-built Console window.
pub(super) fn emit_reconcile_helper(uses_window: bool) -> CodeFunction {
    let mut asm = Asm::new(RECONCILE_SYMBOL);
    let frame = 64;
    let none_path = format!("{RECONCILE_SYMBOL}_none");
    let canvas_path = format!("{RECONCILE_SYMBOL}_canvas");
    let have_window = format!("{RECONCILE_SYMBOL}_have_window");
    let show = format!("{RECONCILE_SYMBOL}_show");
    let done = format!("{RECONCILE_SYMBOL}_done");
    asm.push(abi::label("entry"));
    asm.push(abi::subtract_stack(frame));
    asm.push(abi::store_u64(
        abi::link_register(),
        abi::stack_pointer(),
        0,
    ));
    asm.push(abi::store_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::store_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::store_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::store_u64(abi::LOCAL[4], abi::stack_pointer(), 40));
    asm.push(abi::store_u64(abi::LOCAL[5], abi::stack_pointer(), 48));
    asm.push(abi::move_register(abi::LOCAL[5], abi::c_arg(2))); // number (the withObject arg)
                                                                // mode = [number intValue]
    asm.load_selector(SEL_INT_VALUE.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[5]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[4], abi::c_arg(0))); // mode
                                                                // app = [NSApplication sharedApplication]
    asm.external_data(abi::LOCAL[0], CLASS_NS_APPLICATION, LIB_APPKIT);
    asm.load_selector(SEL_SHARED_APPLICATION.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0))); // app
                                                                // window = objc_getAssociatedObject(app, WINDOW_ASSOC_KEY)
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.local_address(abi::c_arg(1), WINDOW_ASSOC_KEY);
    asm.call_external("_objc_getAssociatedObject", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // window (or nil)
                                                                // bug-963: record whether the PROGRAM is hiding the window, before any arm runs,
                                                                // so the delegate's terminate-after-last-window check can tell it from a user
                                                                // close. None sets the key (to NSApp, ASSIGN — any non-nil pointer); Console and
                                                                // Canvas clear it. See `emit_should_terminate_helper`.
    let hidden_set = format!("{RECONCILE_SYMBOL}_hidden_set");
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.local_address(abi::c_arg(1), PROGRAM_HIDDEN_KEY);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0")); // nil: shown
    asm.push(abi::compare_immediate(abi::LOCAL[4], "1"));
    asm.push(abi::branch_ne(&hidden_set));
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[0])); // non-nil: hidden
    asm.push(abi::label(&hidden_set));
    asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0")); // ASSIGN
    asm.call_external("_objc_setAssociatedObject", LIB_OBJC);
    // Three-way dispatch: Console(0) falls through, Canvas(2) and None(1) branch.
    asm.push(abi::compare_immediate(abi::LOCAL[4], "2"));
    asm.push(abi::branch_eq(&canvas_path));
    asm.push(abi::compare_immediate(abi::LOCAL[4], "0"));
    asm.push(abi::branch_ne(&none_path));
    // --- Console ---
    // Leaving canvas (if we were in it) restores the transcript content view.
    emit_canvas_teardown(
        &mut asm,
        abi::LOCAL[0],
        abi::LOCAL[1],
        abi::LOCAL[2],
        &format!("{RECONCILE_SYMBOL}_console"),
    );
    asm.push(abi::compare_immediate(abi::LOCAL[1], "0"));
    asm.push(abi::branch_ne(&have_window));
    // build the window fresh (returns it in x0)
    asm.call_internal(RECONCILE_BUILD_SYMBOL);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // window
    asm.push(abi::branch(&show));
    asm.push(abi::label(&have_window));
    // re-point ASSOC_KEY (io routing) at the stashed transcript
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.local_address(abi::c_arg(1), RECONCILE_TV_KEY);
    asm.call_external("_objc_getAssociatedObject", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0))); // tv
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.local_address(abi::c_arg(1), ASSOC_KEY);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[2]));
    asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0")); // ASSIGN
    asm.call_external("_objc_setAssociatedObject", LIB_OBJC);
    asm.push(abi::label(&show));
    // [window makeKeyAndOrderFront:nil]
    asm.load_selector(SEL_MAKE_KEY_AND_ORDER_FRONT.0);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0"));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    // [window makeFirstResponder:tv] — keys go to the transcript, as they do in a
    // Console-start window (bug-699). Also after leaving Canvas, whose view held it.
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.local_address(abi::c_arg(1), RECONCILE_TV_KEY);
    asm.call_external("_objc_getAssociatedObject", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0))); // tv
    asm.load_selector(SEL_MAKE_FIRST_RESPONDER.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[2]));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    // A title or fullscreen request made while windowless lands now.
    if uses_window {
        window::emit_sync_call(&mut asm);
    }
    asm.push(abi::branch(&done));
    // --- Canvas (plan-98-A Phase 3) ---
    asm.push(abi::label(&canvas_path));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0])); // app
    asm.call_internal(RECONCILE_CANVAS_SYMBOL);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // window
                                                                // [window makeKeyAndOrderFront:nil]
    asm.load_selector(SEL_MAKE_KEY_AND_ORDER_FRONT.0);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0"));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    // A title or fullscreen request made while windowless lands now.
    if uses_window {
        window::emit_sync_call(&mut asm);
    }
    asm.push(abi::branch(&done));
    // --- None ---
    asm.push(abi::label(&none_path));
    // Leaving canvas (if we were in it) restores the transcript content view, so the
    // canvas view is not left installed on a hidden window.
    emit_canvas_teardown(
        &mut asm,
        abi::LOCAL[0],
        abi::LOCAL[1],
        abi::LOCAL[2],
        &format!("{RECONCILE_SYMBOL}_none_td"),
    );
    // clear ASSOC_KEY so io falls back to the fd sink (stdout)
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.local_address(abi::c_arg(1), ASSOC_KEY);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0")); // nil value
    asm.push(abi::move_immediate(abi::c_arg(3), "Integer", "0")); // ASSIGN
    asm.call_external("_objc_setAssociatedObject", LIB_OBJC);
    // order the window out if one exists
    asm.push(abi::compare_immediate(abi::LOCAL[1], "0"));
    asm.push(abi::branch_eq(&done));
    asm.load_selector(SEL_ORDER_OUT.0);
    asm.push(abi::move_immediate(abi::c_arg(2), "Integer", "0")); // nil sender
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::label(&done));
    asm.push(abi::load_u64(abi::link_register(), abi::stack_pointer(), 0));
    asm.push(abi::load_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::load_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::load_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::load_u64(abi::LOCAL[4], abi::stack_pointer(), 40));
    asm.push(abi::load_u64(abi::LOCAL[5], abi::stack_pointer(), 48));
    asm.push(abi::add_stack(frame));
    asm.push(abi::return_());
    reconcile_code_function(RECONCILE_SYMBOL, asm)
}

/// `void *_mfb_macapp_worker(void *arg)` pthread start routine: establishes an
/// autorelease pool for this Cocoa-calling thread, unpacks the `{argc, argv}`
/// block (when the entry accepts args) into `x0`/`x1`, then tail calls the
/// standard program entry, which never returns (it ends in `_exit` or, in GUI
/// mode, `pthread_exit`).
///
/// The autorelease pool is mandatory: the worker creates autoreleased Cocoa
/// objects (NSString/NSFont/...), and on the GUI keep-open path it `pthread_exit`s
/// — without a real pool in place, the thread-exit autorelease-pool cleanup
/// drains improperly-pooled objects and crashes (SIGSEGV in objc_msgSend release).
pub(super) fn emit_worker_shim(spec: &AppEntrySpec) -> CodeFunction {
    let mut asm = Asm::new(WORKER_SYMBOL);
    asm.push(abi::label("entry"));
    // objc_autoreleasePoolPush(), preserving the pthread arg in x0 across it.
    asm.push(abi::subtract_stack(16));
    asm.push(abi::store_u64(abi::c_arg(0), abi::stack_pointer(), 0));
    asm.call_external("_objc_autoreleasePoolPush", LIB_OBJC);
    asm.push(abi::load_u64(abi::c_arg(0), abi::stack_pointer(), 0));
    asm.push(abi::add_stack(16));
    if spec.worker_passes_args {
        // arg (x0) points at { i64 argc; char **argv }.
        asm.push(abi::load_u64(abi::c_arg(1), abi::c_arg(0), OFF_ARGV));
        asm.push(abi::load_u64(abi::c_arg(0), abi::c_arg(0), OFF_ARGC));
    }
    asm.call_internal(crate::codegen::error::constants::MACAPP_PROGRAM_SYMBOL);
    asm.push(abi::branch_self());
    asm.push(abi::return_());

    CodeFunction {
        name: "macapp.worker".to_string(),
        symbol: WORKER_SYMBOL.to_string(),
        params: Vec::new(),
        returns: "Pointer".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        stack_slots: Vec::new(),
        instructions: asm.ins,
        relocations: asm.rel,
    }
}

/// `void _mfb_macapp_append(id textView /*x0*/, id nsString /*x1*/)`: append
/// `nsString` to the text view's transcript, styled with the monospaced font, on
/// the main thread.
///
/// Builds `[[NSAttributedString alloc] initWithString:nsString
/// attributes:@{NSFontAttributeName: [NSFont userFixedPitchFontOfSize:N]}]` and
/// appends it to the text storage via `performSelectorOnMainThread:` (AppKit
/// stays single-threaded; waitUntilDone makes the write synchronous so
/// `io::flush` is a no-op, plan §5.4). Appending an explicitly-attributed run is
/// required: plain `mutableString.appendString:` ignores the view's font and
/// renders in the default proportional system font (plan §5.5).
pub(super) fn emit_append_helper() -> CodeFunction {
    let mut asm = Asm::new(APPEND_SYMBOL);
    asm.push(abi::label("entry"));
    asm.push(abi::subtract_stack(48));
    asm.push(abi::store_u64(
        abi::link_register(),
        abi::stack_pointer(),
        0,
    ));
    asm.push(abi::store_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::store_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::store_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::store_u64(abi::LOCAL[3], abi::stack_pointer(), 32));
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0))); // text view
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(1))); // nsstring

    // Per-append autorelease pool. The worker's process-lifetime pool
    // (emit_worker_shim) is never drained (the worker parks forever), so the
    // autoreleased font and attributes NSDictionary created below would
    // accumulate for the process lifetime — RSS grows without bound with output
    // volume (bug-112). Push a fresh pool here and pop it before returning so
    // this call's autoreleases are reclaimed immediately. Token saved at sp+40
    // (the frame's spare slot). The owned attributed string is still released
    // explicitly (bug-53); waitUntilDone:YES means the main thread has finished
    // consuming it before the pop.
    asm.call_external("_objc_autoreleasePoolPush", LIB_OBJC);
    asm.push(abi::store_u64(abi::c_arg(0), abi::stack_pointer(), 40)); // pool token

    // font = [NSFont userFixedPitchFontOfSize:N]
    asm.external_data(abi::LOCAL[2], CLASS_NS_FONT, LIB_APPKIT);
    asm.load_selector(SEL_USER_FIXED_FONT.0);
    emit_double_immediate(&mut asm, abi::FP_SCRATCH[0], TRANSCRIPT_FONT_SIZE);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0))); // fixed-pitch font

    // attrs = [NSDictionary dictionaryWithObject:font forKey:NSFontAttributeName]
    asm.external_data(abi::LOCAL[3], CLASS_NS_DICTIONARY, LIB_FOUNDATION);
    asm.load_selector(SEL_DICTIONARY_WITH_OBJECT.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[2])); // object: font
                                                                // NSFontAttributeName is a `NSString * const` global: external_data yields the
                                                                // address of that variable, so dereference once more to get the NSString key.
    asm.external_data(abi::c_arg(3), NS_FONT_ATTRIBUTE_NAME, LIB_APPKIT);
    asm.push(abi::load_u64(abi::c_arg(3), abi::c_arg(3), 0));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[3]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[3], abi::c_arg(0))); // attributes dictionary

    // attr = [[NSAttributedString alloc] initWithString:nsstring attributes:attrs]
    asm.external_data(abi::LOCAL[2], CLASS_NS_ATTRIBUTED_STRING, LIB_FOUNDATION);
    asm.load_selector(SEL_ALLOC.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0))); // allocated attributed string
    asm.load_selector(SEL_INIT_WITH_STRING_ATTRS.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[1])); // string
    asm.push(abi::move_register(abi::c_arg(3), abi::LOCAL[3])); // attributes
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // attributed string

    // storage = [textView textStorage]
    asm.load_selector(SEL_TEXT_STORAGE.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0))); // text storage

    // [storage performSelectorOnMainThread:@selector(appendAttributedString:)
    //          withObject:attr waitUntilDone:YES]
    asm.load_selector(SEL_APPEND_ATTRIBUTED.0);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(1))); // appendAttributedString: SEL
    asm.load_selector(SEL_PERFORM_ON_MAIN.0);
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[2]));
    asm.push(abi::move_register(abi::c_arg(3), abi::LOCAL[1]));
    asm.push(abi::move_immediate(abi::c_arg(4), "Integer", "1")); // waitUntilDone YES
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0])); // receiver: text storage
    asm.call_external("_objc_msgSend", LIB_OBJC);

    // [attr release] — the attributed string was created owned (alloc +
    // initWithString:attributes:, retain count 1) and appendAttributedString:
    // copies its contents rather than taking ownership, so we hold the sole
    // reference and must release it (bug-53). x20 (the attributed string) is
    // callee-saved and survives the appendAttributedString: msgSend above.
    asm.load_selector(SEL_RELEASE.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1])); // attributed string
    asm.call_external("_objc_msgSend", LIB_OBJC);

    // Drain this call's autoreleased objects (font, attributes dictionary).
    asm.push(abi::load_u64(abi::c_arg(0), abi::stack_pointer(), 40)); // pool token
    asm.call_external("_objc_autoreleasePoolPop", LIB_OBJC);

    asm.push(abi::load_u64(abi::link_register(), abi::stack_pointer(), 0));
    asm.push(abi::load_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::load_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::load_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::load_u64(abi::LOCAL[3], abi::stack_pointer(), 32));
    asm.push(abi::add_stack(48));
    asm.push(abi::return_());

    CodeFunction {
        name: "macapp.append".to_string(),
        symbol: APPEND_SYMBOL.to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        stack_slots: Vec::new(),
        instructions: asm.ins,
        relocations: asm.rel,
    }
}

/// `void _mfb_macapp_program_finish(int code /*x0*/)`: the worker thread's
/// program-completion handler (plan §5.7). macOS `emit_program_exit` routes the
/// worker program's exit here instead of `_exit`.
///
/// Headless (no transcript view attached): `_exit(code)` — preserves the
/// console-like behavior the runtime tests rely on. A release build (`debug` is
/// false) does the same with a window up: the program is over, so the app is too.
/// A `--debug` GUI build instead keeps the window open for inspection: append
/// `Program exited with code <N>` to the transcript and `pthread_exit` the worker
/// so the process keeps running with the window open; the app quits when the
/// window is closed (the synthesized delegate's
/// applicationShouldTerminateAfterLastWindowClosed: returns YES).
///
/// Unless `MFB_TRANSCRIPT_DUMP` is set, which is how a test reads what a windowed
/// run printed: the `--debug` GUI build then writes the transcript to stdout
/// ([`emit_transcript_dump_helper`], on the main thread) and exits with the code.
pub(super) fn emit_finish_helper(uses_term: bool, debug: bool) -> CodeFunction {
    let mut asm = Asm::new(FINISH_SYMBOL);
    // Frame: lr@0, x19(code)@8, x20(scratch/nsstring)@16, x21(textview)@24,
    // x22(digit count)@32, decimal digit buffer@40 (<=3 digits for 0..255).
    let frame = 48;
    asm.push(abi::label("entry"));
    asm.push(abi::subtract_stack(frame));
    asm.push(abi::store_u64(
        abi::link_register(),
        abi::stack_pointer(),
        0,
    ));
    asm.push(abi::store_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::store_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::store_u64(abi::LOCAL[2], abi::stack_pointer(), 24));
    asm.push(abi::store_u64(abi::LOCAL[3], abi::stack_pointer(), 32));
    // Auto-restore the transcript if the program left TUI mode active (plan §6.5).
    // `x19` is still the pinned arena-state base here, which `_mfb_rt_term_term_off`
    // reads; it gates on the active flag (a no-op when already off / headless), so
    // this is safe unconditionally. Preserve the exit code across the call.
    if uses_term {
        asm.push(abi::store_u64(abi::c_arg(0), abi::stack_pointer(), 40));
        asm.call_internal("_mfb_rt_term_term_off");
        asm.push(abi::load_u64(abi::c_arg(0), abi::stack_pointer(), 40));
    }
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0))); // exit code
                                                                // bug-972: the program has finished, so a close request from here on (a `--debug`
                                                                // window kept open on the last output) closes and quits (`emit_close_request_helper`).
    asm.local_address(abi::SCRATCH[0], APP_CLOSE_SYMBOL);
    asm.push(abi::move_immediate(abi::SCRATCH[1], "Integer", "1"));
    asm.push(abi::store_u64(
        abi::SCRATCH[1],
        abi::SCRATCH[0],
        APP_CLOSE_FINISHED,
    ));

    // Only a `--debug` build lingers on the last output and the exit code; a
    // release app closes the moment its program finishes, like any other app.
    if !debug {
        asm.push(abi::branch("headless_exit"));
    }

    // view = objc_getAssociatedObject([NSApplication sharedApplication], &KEY)
    asm.external_data(abi::LOCAL[2], CLASS_NS_APPLICATION, LIB_APPKIT);
    asm.load_selector(SEL_SHARED_APPLICATION.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.local_address(abi::c_arg(1), ASSOC_KEY);
    asm.call_external("_objc_getAssociatedObject", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[2], abi::c_arg(0))); // transcript view or nil
    asm.push(abi::compare_immediate(abi::LOCAL[2], "0"));
    asm.push(abi::branch_eq("headless_exit"));

    // --- GUI, `MFB_TRANSCRIPT_DUMP` set: write the transcript to stdout and exit ---
    //
    // The readback touches AppKit, so it runs on the main thread:
    // `dispatch_sync_f(dispatch_get_main_queue(), view, dump)` returns once it has.
    // Every write before this was marshalled `waitUntilDone:YES`, so the transcript
    // already holds all of the program's output.
    if debug {
        asm.local_address(abi::c_arg(0), STR_TRANSCRIPT_DUMP_ENV.0);
        asm.call_external("_getenv", LIB_SYSTEM);
        asm.push(abi::compare_immediate(abi::c_arg(0), "0"));
        asm.push(abi::branch_eq("finish_status"));
        asm.external_data(abi::c_arg(0), DISPATCH_MAIN_QUEUE, LIB_SYSTEM);
        asm.push(abi::move_register(abi::c_arg(1), abi::LOCAL[2]));
        asm.local_address(abi::c_arg(2), TRANSCRIPT_DUMP_SYMBOL);
        asm.call_external("_dispatch_sync_f", LIB_SYSTEM);
        asm.push(abi::branch("headless_exit"));
        asm.push(abi::label("finish_status"));
    }

    // --- GUI: append the completion status line, then end the worker thread ---
    build_nsstring_from_cstring(&mut asm, abi::LOCAL[1], STR_EXIT_PREFIX.0);
    asm.push(abi::move_register(abi::c_arg(1), abi::c_arg(0)));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_internal(APPEND_SYMBOL);

    // Format the exit code (0..255) as decimal ASCII into the stack buffer at +40,
    // leaving the digit count in x22. Pure register arithmetic, no calls.
    emit_format_exit_code(&mut asm, frame);

    // number = [[NSString alloc] initWithBytes:&buf length:x22 encoding:UTF8]
    asm.external_data(abi::LOCAL[1], CLASS_NS_STRING, LIB_FOUNDATION);
    asm.load_selector(SEL_ALLOC.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // allocated NSString
    asm.load_selector(SEL_INIT_WITH_BYTES.0);
    asm.push(abi::add_immediate(abi::c_arg(2), abi::stack_pointer(), 40));
    asm.push(abi::move_register(abi::c_arg(3), abi::LOCAL[3]));
    asm.push(abi::move_immediate(
        abi::c_arg(4),
        "Integer",
        NS_UTF8_ENCODING,
    ));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[1]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::c_arg(1), abi::c_arg(0)));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_internal(APPEND_SYMBOL);

    build_nsstring_from_cstring(&mut asm, abi::LOCAL[1], STR_NEWLINE.0);
    asm.push(abi::move_register(abi::c_arg(1), abi::c_arg(0)));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[2]));
    asm.call_internal(APPEND_SYMBOL);

    // Park the worker thread (block in pause() forever); the main thread's event
    // loop keeps the window open until the user closes it, at which point the app
    // terminates the whole process. We must NOT pthread_exit here: the worker has
    // made Cocoa calls, and the thread-exit autorelease-pool cleanup crashes
    // draining them (SIGSEGV in objc release). Parking avoids any per-thread exit
    // cleanup.
    asm.push(abi::label("park"));
    asm.call_external("_pause", LIB_SYSTEM);
    asm.push(abi::branch("park"));

    // --- headless: terminate the process with the program's exit code ---
    asm.push(abi::label("headless_exit"));
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.call_external("_exit", LIB_SYSTEM);
    asm.push(abi::branch_self());
    asm.push(abi::return_());

    CodeFunction {
        name: "macapp.finish".to_string(),
        symbol: FINISH_SYMBOL.to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        stack_slots: Vec::new(),
        instructions: asm.ins,
        relocations: asm.rel,
    }
}

/// `void _mfb_macapp_transcript_dump(void *view /*x0*/)`: write the transcript
/// `NSTextView`'s text to stdout as UTF-8. A `--debug` build's `MFB_TRANSCRIPT_DUMP`
/// readback, called on the main thread by [`emit_finish_helper`] through
/// `dispatch_sync_f`, whose work function takes the context pointer — here the view.
///
/// `[[view string] UTF8String]`, then `write(1, …)` until every byte is out: one
/// `write` to a pipe may take only part of a long transcript. A failed write ends the
/// loop; there is nowhere to report it, and the caller exits either way.
pub(super) fn emit_transcript_dump_helper() -> CodeFunction {
    let mut asm = Asm::new(TRANSCRIPT_DUMP_SYMBOL);
    // Frame: lr@0, x19(view, then the cursor)@8, x20(bytes left)@16.
    let frame = 32;
    asm.push(abi::label("entry"));
    asm.push(abi::subtract_stack(frame));
    asm.push(abi::store_u64(
        abi::link_register(),
        abi::stack_pointer(),
        0,
    ));
    asm.push(abi::store_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::store_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0))); // view

    // text = [view string]
    asm.load_selector(SEL_STRING.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0)));
    // bytes = [text UTF8String]
    asm.load_selector(SEL_UTF8_STRING.0);
    asm.push(abi::move_register(abi::c_arg(0), abi::LOCAL[0]));
    asm.call_external("_objc_msgSend", LIB_OBJC);
    asm.push(abi::move_register(abi::LOCAL[0], abi::c_arg(0))); // cursor
    asm.push(abi::compare_immediate(abi::LOCAL[0], "0"));
    asm.push(abi::branch_eq("dump_done"));
    asm.call_external("_strlen", LIB_SYSTEM);
    asm.push(abi::move_register(abi::LOCAL[1], abi::c_arg(0))); // bytes left

    asm.push(abi::label("dump_loop"));
    asm.push(abi::compare_immediate(abi::LOCAL[1], "0"));
    asm.push(abi::branch_le("dump_done"));
    asm.push(abi::move_immediate(abi::c_arg(0), "Integer", "1")); // stdout
    asm.push(abi::move_register(abi::c_arg(1), abi::LOCAL[0]));
    asm.push(abi::move_register(abi::c_arg(2), abi::LOCAL[1]));
    asm.call_external("_write", LIB_SYSTEM);
    asm.push(abi::compare_immediate(abi::c_arg(0), "0"));
    asm.push(abi::branch_le("dump_done")); // an error or nothing written
    asm.push(abi::add_registers(
        abi::LOCAL[0],
        abi::LOCAL[0],
        abi::c_arg(0),
    ));
    asm.push(abi::subtract_registers(
        abi::LOCAL[1],
        abi::LOCAL[1],
        abi::c_arg(0),
    ));
    asm.push(abi::branch("dump_loop"));

    asm.push(abi::label("dump_done"));
    asm.push(abi::load_u64(abi::link_register(), abi::stack_pointer(), 0));
    asm.push(abi::load_u64(abi::LOCAL[0], abi::stack_pointer(), 8));
    asm.push(abi::load_u64(abi::LOCAL[1], abi::stack_pointer(), 16));
    asm.push(abi::add_stack(frame));
    asm.push(abi::return_());

    CodeFunction {
        name: "macapp.transcriptDump".to_string(),
        symbol: TRANSCRIPT_DUMP_SYMBOL.to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        stack_slots: Vec::new(),
        instructions: asm.ins,
        relocations: asm.rel,
    }
}

/// Format the exit code in `x19` (0..255) as decimal ASCII into the stack buffer
/// at `sp+40`, leaving the digit count in `x22`. Leading zeros are suppressed.
/// Uses only caller-saved scratch registers and performs no calls.
fn emit_format_exit_code(asm: &mut Asm, _frame: usize) {
    // h = code/100; rem = code%100; t = rem/10; o = rem%10.
    asm.push(abi::move_register(abi::SCRATCH[0], abi::LOCAL[0])); // n
                                                                  // Mask to the low 8 bits: `_exit(status)` (the headless path) delivers only
                                                                  // `status & 0xFF` to the parent, so the GUI transcript must show that same
                                                                  // truncated value — never the raw code. Without this, a code > 255 (e.g.
                                                                  // 300 or 1000) formatted garbage digits (`'0' + 10 = ':'`) since only
                                                                  // hundreds/tens/ones are computed (bug-70). Masking bounds n to 0..255, so
                                                                  // hundreds <= 2 and every digit is valid.
    asm.push(abi::move_immediate(abi::SCRATCH[2], "Integer", "255"));
    asm.push(abi::and_registers(
        abi::SCRATCH[0],
        abi::SCRATCH[0],
        abi::SCRATCH[2],
    ));
    asm.push(abi::move_immediate(abi::SCRATCH[2], "Integer", "100"));
    asm.push(abi::unsigned_divide_registers(
        abi::SCRATCH[1],
        abi::SCRATCH[0],
        abi::SCRATCH[2],
    )); // hundreds
    asm.push(abi::multiply_subtract_registers(
        abi::SCRATCH[0],
        abi::SCRATCH[1],
        abi::SCRATCH[2],
        abi::SCRATCH[0],
    )); // n %= 100
    asm.push(abi::move_immediate(abi::SCRATCH[2], "Integer", "10"));
    asm.push(abi::unsigned_divide_registers(
        abi::SCRATCH[3],
        abi::SCRATCH[0],
        abi::SCRATCH[2],
    )); // tens
    asm.push(abi::multiply_subtract_registers(
        abi::SCRATCH[0],
        abi::SCRATCH[3],
        abi::SCRATCH[2],
        abi::SCRATCH[0],
    )); // ones
        // write pointer x13 = sp+40; start x16 = x13.
    asm.push(abi::add_immediate(
        abi::SCRATCH[4],
        abi::stack_pointer(),
        40,
    ));
    asm.push(abi::move_register(abi::SCRATCH[7], abi::SCRATCH[4]));
    // if hundreds != 0: emit hundreds, then always emit tens + ones.
    asm.push(abi::compare_immediate(abi::SCRATCH[1], "0"));
    asm.push(abi::branch_eq("fmt_skip_h"));
    asm.push(abi::add_immediate(abi::SCRATCH[5], abi::SCRATCH[1], 48));
    asm.push(abi::store_u8(abi::SCRATCH[5], abi::SCRATCH[4], 0));
    asm.push(abi::add_immediate(abi::SCRATCH[4], abi::SCRATCH[4], 1));
    asm.push(abi::branch("fmt_tens"));
    asm.push(abi::label("fmt_skip_h"));
    // else if tens == 0: skip tens (ones only).
    asm.push(abi::compare_immediate(abi::SCRATCH[3], "0"));
    asm.push(abi::branch_eq("fmt_ones"));
    asm.push(abi::label("fmt_tens"));
    asm.push(abi::add_immediate(abi::SCRATCH[5], abi::SCRATCH[3], 48));
    asm.push(abi::store_u8(abi::SCRATCH[5], abi::SCRATCH[4], 0));
    asm.push(abi::add_immediate(abi::SCRATCH[4], abi::SCRATCH[4], 1));
    asm.push(abi::label("fmt_ones"));
    asm.push(abi::add_immediate(abi::SCRATCH[5], abi::SCRATCH[0], 48));
    asm.push(abi::store_u8(abi::SCRATCH[5], abi::SCRATCH[4], 0));
    asm.push(abi::add_immediate(abi::SCRATCH[4], abi::SCRATCH[4], 1));
    // x22 = digit count = x13 - x16.
    asm.push(abi::subtract_registers(
        abi::LOCAL[3],
        abi::SCRATCH[4],
        abi::SCRATCH[7],
    ));
}

/// bug-803: start the thread that runs the MFBASIC program with a
/// `THREAD_STACK_BYTES` stack — the stack a console program and every
/// `thread::start` worker get — not the 512 KiB pthread default.
/// `pthread_create(&tid, &attr, _mfb_macapp_worker, arg)`; `tid` and the 64-byte
/// `pthread_attr_t` are frame slots, and `load_arg` puts the start argument in
/// `c_arg(3)` after the attribute calls (which clobber the argument registers).
fn emit_spawn_program_thread(
    asm: &mut Asm,
    tid_offset: usize,
    attr_offset: usize,
    load_arg: impl FnOnce(&mut Asm),
) {
    asm.push(abi::add_immediate(
        abi::c_arg(0),
        abi::stack_pointer(),
        attr_offset,
    ));
    asm.call_external("_pthread_attr_init", LIB_SYSTEM);
    asm.push(abi::add_immediate(
        abi::c_arg(0),
        abi::stack_pointer(),
        attr_offset,
    ));
    asm.push(abi::move_immediate(
        abi::c_arg(1),
        "Integer",
        &crate::codegen::error::constants::THREAD_STACK_BYTES.to_string(),
    ));
    asm.call_external("_pthread_attr_setstacksize", LIB_SYSTEM);
    asm.push(abi::add_immediate(
        abi::c_arg(0),
        abi::stack_pointer(),
        tid_offset,
    ));
    asm.push(abi::add_immediate(
        abi::c_arg(1),
        abi::stack_pointer(),
        attr_offset,
    ));
    asm.local_address(abi::c_arg(2), WORKER_SYMBOL);
    load_arg(asm);
    asm.call_external("_pthread_create", LIB_SYSTEM);
    asm.push(abi::add_immediate(
        abi::c_arg(0),
        abi::stack_pointer(),
        attr_offset,
    ));
    asm.call_external("_pthread_attr_destroy", LIB_SYSTEM);
}

/// IMP for `applicationDidFinishLaunching:` — spawns the worker thread now that
/// AppKit has finished launching (plan-01-term.md §6.4). Runs on the main thread.
/// `void applicationDidFinishLaunching:(id self, SEL _cmd, id notification)`.
pub(super) fn emit_did_finish_launching_helper() -> CodeFunction {
    let mut asm = Asm::new(DID_FINISH_LAUNCHING_SYMBOL);
    // Frame: lr@0, pthread_t@8 (thrown away; the worker is never joined),
    // &argblock@16 (kept across the attribute calls), pthread_attr_t@32..96.
    let frame = 96;
    asm.push(abi::label("entry"));
    asm.push(abi::subtract_stack(frame));
    asm.push(abi::store_u64(
        abi::link_register(),
        abi::stack_pointer(),
        0,
    ));

    // app = [NSApplication sharedApplication]
    asm.load_selector(SEL_SHARED_APPLICATION.0);
    asm.external_data(abi::c_arg(0), CLASS_NS_APPLICATION, LIB_APPKIT);
    asm.call_external("_objc_msgSend", LIB_OBJC);
    // argblock = objc_getAssociatedObject(app, &ARG_ASSOC_KEY)
    asm.local_address(abi::c_arg(1), ARG_ASSOC_KEY);
    asm.call_external("_objc_getAssociatedObject", LIB_OBJC);
    asm.push(abi::store_u64(abi::c_return(0), abi::stack_pointer(), 16)); // &argblock

    emit_spawn_program_thread(&mut asm, 8, 32, |asm| {
        asm.push(abi::load_u64(abi::c_arg(3), abi::stack_pointer(), 16));
    });

    asm.push(abi::load_u64(abi::link_register(), abi::stack_pointer(), 0));
    asm.push(abi::add_stack(frame));
    asm.push(abi::return_());

    CodeFunction {
        name: "macapp.didFinishLaunching".to_string(),
        symbol: DID_FINISH_LAUNCHING_SYMBOL.to_string(),
        params: Vec::new(),
        returns: "Nothing".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        stack_slots: Vec::new(),
        instructions: asm.ins,
        relocations: asm.rel,
    }
}

/// IMP for `applicationShouldTerminateAfterLastWindowClosed:` — returns YES so
/// closing the transcript window quits the app (plan §5.7).
///
/// bug-963: a program that can change mode can also hide its own window
/// (`setMode(None)` sends `orderOut:`), and AppKit treats the last visible window
/// going away exactly like the user closing it: it asks this method and, on YES,
/// runs `terminate:`, ending the process with status 0 mid-program. So for such a
/// program (`can_hide_window`) the answer is NO while the reconcile has recorded a
/// program hide under `PROGRAM_HIDDEN_KEY` on NSApp (the `sender`, `x2`), and YES
/// otherwise — a user closing a shown window still quits. A Console-default program
/// cannot hide its window and keeps the constant YES, byte-for-byte.
pub(super) fn emit_should_terminate_helper(can_hide_window: bool) -> CodeFunction {
    let mut asm = Asm::new(SHOULD_TERMINATE_SYMBOL);
    asm.push(abi::label("entry"));
    if can_hide_window {
        asm.push(abi::subtract_stack(16));
        asm.push(abi::store_u64(
            abi::link_register(),
            abi::stack_pointer(),
            0,
        ));
        // hidden = objc_getAssociatedObject(sender /* NSApp */, PROGRAM_HIDDEN_KEY)
        asm.push(abi::move_register(abi::c_arg(0), abi::c_arg(2)));
        asm.local_address(abi::c_arg(1), PROGRAM_HIDDEN_KEY);
        asm.call_external("_objc_getAssociatedObject", LIB_OBJC);
        // plan-171-D: YES (1) when nothing hid the program, else NO (0).
        for instruction in abi::compare_immediate_and_set(
            abi::c_return(0),
            abi::c_return(0),
            "0",
            crate::arch::ops::CondCode::Eq,
        ) {
            asm.push(instruction);
        }
        asm.push(abi::load_u64(abi::link_register(), abi::stack_pointer(), 0));
        asm.push(abi::add_stack(16));
    } else {
        asm.push(abi::move_immediate(abi::c_arg(0), "Integer", "1")); // YES
    }
    asm.push(abi::return_());
    CodeFunction {
        name: "macapp.shouldTerminate".to_string(),
        symbol: SHOULD_TERMINATE_SYMBOL.to_string(),
        params: Vec::new(),
        returns: "Boolean".to_string(),
        frame: CodeFrame {
            stack_size: 0,
            callee_saved: Vec::new(),
        },
        stack_slots: Vec::new(),
        instructions: asm.ins,
        relocations: asm.rel,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // bug-70: `emit_format_exit_code` only computed hundreds/tens/ones, so a
    // program exit code > 255 (e.g. 300 or 1000) rendered garbage digits in the
    // GUI transcript. It must first mask the code to its low 8 bits — the value
    // `_exit(status)` actually delivers to the parent — so the printed code is
    // always 0..255 and matches the headless path.
    #[test]
    fn exit_code_formatter_masks_to_low_8_bits() {
        let mut asm = Asm::new("test");
        emit_format_exit_code(&mut asm, 0);
        let field = |ins: &CodeInstruction, key: &str| -> Option<String> {
            ins.fields
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.render())
        };
        // A `mov_imm <r>, 255` immediately followed by `and x9, x9, <r>` masks
        // the code copied into x9 before any digit is extracted.
        let has_mask = asm.ins.windows(2).any(|w| {
            let mask_reg = match (field(&w[0], "value"), field(&w[0], "dst")) {
                (Some(v), Some(reg)) if v == "255" => reg,
                _ => return false,
            };
            field(&w[1], "dst").as_deref() == Some(abi::SCRATCH_SPELLINGS[0])
                && field(&w[1], "lhs").as_deref() == Some(abi::SCRATCH_SPELLINGS[0])
                && field(&w[1], "rhs") == Some(mask_reg)
        });
        assert!(
            has_mask,
            "emit_format_exit_code must mask the exit code to 0..255 before formatting"
        );
    }
}
