use super::*;

#[test]
fn a_closed_reader_ends_output_quietly() {
    let broken = Err(io::Error::from(io::ErrorKind::BrokenPipe));
    assert!(tolerate_closed_pipe(broken).is_ok());
    assert!(tolerate_closed_pipe(Ok(())).is_ok());
}

#[test]
fn every_other_write_error_stays_an_error() {
    for kind in [
        io::ErrorKind::PermissionDenied,
        io::ErrorKind::WriteZero,
        io::ErrorKind::Other,
        io::ErrorKind::StorageFull,
    ] {
        let err = tolerate_closed_pipe(Err(io::Error::from(kind))).unwrap_err();
        assert_eq!(err.kind(), kind);
    }
}

#[test]
fn write_to_appends_the_newline_only_when_asked() {
    let mut out = Vec::new();
    write_to(&mut out, format_args!("a{}", 1), true).unwrap();
    write_to(&mut out, format_args!("b"), false).unwrap();
    assert_eq!(out, b"a1\nb");
}
