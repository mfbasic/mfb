use super::*;
use crate::optimizer::{with_opt_level, OptLevel};

fn stub(code: Option<&str>, message: &str, file: &str, parks: bool) -> RaiseStub {
    RaiseStub {
        code: code.map(str::to_string),
        message: message.to_string(),
        file: file.to_string(),
        parks,
    }
}

/// Equal keys share one stub; any differing field (code, message, file, park)
/// is a stub of its own, numbered in first-use order.
#[test]
fn equal_raises_share_a_stub_and_every_field_distinguishes() {
    with_opt_level(OptLevel(1), || {
        begin_module(false);
        let a = intern(stub(Some("7"), "_mfb_str_m", "_mfb_str_f", true)).unwrap();
        let again = intern(stub(Some("7"), "_mfb_str_m", "_mfb_str_f", true)).unwrap();
        let other_code = intern(stub(Some("8"), "_mfb_str_m", "_mfb_str_f", true)).unwrap();
        let in_register = intern(stub(None, "_mfb_str_m", "_mfb_str_f", true)).unwrap();
        let other_file = intern(stub(Some("7"), "_mfb_str_m", "_mfb_str_g", true)).unwrap();
        let no_park = intern(stub(Some("7"), "_mfb_str_m", "_mfb_str_f", false)).unwrap();
        assert_eq!(a, "_mfb_rt_raise_0");
        assert_eq!(again, a);
        assert_eq!(
            [other_code, in_register, other_file, no_park],
            [
                "_mfb_rt_raise_1",
                "_mfb_rt_raise_2",
                "_mfb_rt_raise_3",
                "_mfb_rt_raise_4"
            ]
        );
        assert_eq!(raised_code("_mfb_rt_raise_1"), Some(Some("8".to_string())));
        assert_eq!(raised_code("_mfb_rt_raise_2"), Some(None));
        assert_eq!(raised_code("_mfb_rt_raise_9"), None);
        assert_eq!(raised_code("_mfb_make_error_result"), None);
        let stubs = finish_module();
        assert_eq!(stubs.len(), 5);
        assert_eq!(stubs[3].0, "_mfb_rt_raise_3");
        assert_eq!(stubs[3].1.file, "_mfb_str_g");
        // Closed: later raises stay inline.
        assert!(!active());
        assert_eq!(
            intern(stub(Some("7"), "_mfb_str_m", "_mfb_str_f", true)),
            None
        );
    });
}

/// `-O0` and `--debug` keep every raise inline.
#[test]
fn level_zero_and_debug_builds_open_no_module() {
    with_opt_level(OptLevel(0), || {
        begin_module(false);
        assert!(!active());
    });
    with_opt_level(OptLevel(1), || {
        begin_module(true);
        assert!(!active());
        assert!(finish_module().is_empty());
    });
}

/// A new module starts empty, whatever the last one left open.
#[test]
fn begin_module_drops_a_failed_module_s_stubs() {
    with_opt_level(OptLevel(1), || {
        begin_module(false);
        intern(stub(Some("7"), "_mfb_str_m", "_mfb_str_f", true));
        begin_module(false);
        let first = intern(stub(Some("9"), "_mfb_str_m", "_mfb_str_f", true)).unwrap();
        assert_eq!(first, "_mfb_rt_raise_0");
        assert_eq!(finish_module().len(), 1);
    });
}
