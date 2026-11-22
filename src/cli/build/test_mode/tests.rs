use super::*;

fn cases(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

fn progress_of(cases: &[String], output: &str) -> RunProgress {
    let mut progress = RunProgress::new(cases);
    progress.feed(output.as_bytes());
    progress.finish();
    progress
}

#[test]
fn a_summary_after_every_case_completes_the_run() {
    let names = cases(&["a", "b"]);
    let progress = progress_of(
        &names,
        "* g\n  * [P] a\n  * [F] b\n    X boom\n\nTests: 2  Pass: 1  Fail: 1\n",
    );
    assert!(progress.summarised());
}

#[test]
fn a_run_with_no_cases_completes_on_its_zero_summary() {
    let progress = progress_of(&[], "\nTests: 0  Pass: 0  Fail: 0\n");
    assert!(progress.summarised());
}

#[test]
fn a_stream_that_stops_after_a_case_names_the_next_one_as_running() {
    let names = cases(&["passes", "exit", "would fail"]);
    let progress = progress_of(&names, "* g\n  * [P] passes\n");
    assert!(!progress.summarised());
    assert_eq!(progress.running(), "during case \"exit\"");
}

#[test]
fn a_stream_with_every_case_but_no_summary_stops_after_the_last_case() {
    let names = cases(&["only"]);
    let progress = progress_of(&names, "* g\n  * [P] only\n");
    assert!(!progress.summarised());
    assert_eq!(progress.running(), "after the last case");
}

#[test]
fn a_printed_summary_before_the_cases_finished_is_not_the_drivers() {
    let names = cases(&["a", "b"]);
    let progress = progress_of(&names, "Tests: 2  Pass: 2  Fail: 0\n  * [P] a\n");
    assert!(!progress.summarised());
}

#[test]
fn a_summary_for_another_total_is_not_the_drivers() {
    let names = cases(&["a"]);
    let progress = progress_of(&names, "  * [P] a\nTests: 5  Pass: 5  Fail: 0\n");
    assert!(!progress.summarised());
}

#[test]
fn chunk_boundaries_and_a_final_line_without_a_newline_are_handled() {
    let names = cases(&["a"]);
    let mut progress = RunProgress::new(&names);
    for chunk in ["  * [", "P] a\nTes", "ts: 1  Pass: 1  Fail: 0"] {
        progress.feed(chunk.as_bytes());
    }
    assert!(!progress.summarised());
    progress.finish();
    assert!(progress.summarised());
}

#[test]
fn output_a_case_printed_without_a_newline_does_not_hide_the_result_line() {
    let names = cases(&["a"]);
    let progress = progress_of(&names, "noise  * [P] a\nTests: 1  Pass: 1  Fail: 0\n");
    assert!(progress.summarised());
}

#[cfg(unix)]
#[test]
fn the_ending_names_the_signal_and_the_status() {
    use std::os::unix::process::ExitStatusExt;
    let killed = std::process::ExitStatus::from_raw(11);
    assert_eq!(ending(&killed), "was killed by signal 11 (SIGSEGV)");
    let exited = std::process::ExitStatus::from_raw(3 << 8);
    assert_eq!(ending(&exited), "exited (status 3)");
    let odd = std::process::ExitStatus::from_raw(30);
    assert_eq!(ending(&odd), "was killed by signal 30");
}
