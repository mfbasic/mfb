//! `__http_frameComplete` — shared private helper for the `http` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' Whether `s.state.raw` holds a complete RESPONSE (headers + framed body) -- the
' client's ONE completion predicate, asked by `done` (recomputed after each pump)
' and by `finish` (bug-1660: a stream that ended with this FALSE is incomplete,
' RFC 9112 §8). `closed` is whether the peer has ended the stream: only a
' close-delimited frame depends on it. (The server has its own incremental,
' capped scanner — `__http_frameAdvance` — since bug-507.)
' bug-1662: a chunked body is walked ONCE, not once per call. `s.state.scanAt`
' is the chunk boundary the last call reached (the server's `FrameState.cursor`);
' the next call resumes there, so the walk over a response of n bytes costs O(n)
' in total instead of O(n) per read. A `scanAt` outside the body (a program may
' write the STATE record) restarts the walk at the body's first chunk.
' bug-507 / OS-51: a malformed chunk size no longer raises out of the predicate;
' it reports the frame complete so the accumulated bytes go to `finish`, whose
' de-chunker raises the same `ErrInvalidFormat` as an ordinary result.
' bug-1661: the head examined is the FINAL one (`__http_finalHeadStart` walks
' past every complete 1xx interim head other than 101), so an interim head
' alone is never a complete response.
FUNC __http_frameComplete(s AS Stream STATE PendingState, closed AS Boolean) AS Boolean
  LET headStart AS Integer = __http_finalHeadStart(s.state.raw)
  LET he AS Integer = __http_indexOfBytes(s.state.raw, strings::toBytes("\r\n\r\n"), headStart)
  IF he < 0 THEN
    RETURN FALSE
  END IF
  ' bug-1666: the head end is found on BYTES above; the decode is per line
  ' (`__http_headText`), so a non-UTF-8 byte in one field value no longer
  ' empties the head and ends the frame before its body.
  LET headStr AS String = __http_headText(__http_byteSlice(s.state.raw, headStart, he))
  ' bug-858/bug-986: a bodyless response (`__http_bodylessResponse`: a reply
  ' to HEAD, or 101/204/304 -- the only 1xx left after the interim walk is 101;
  ' RFC 9112 §6.3 rules 1-2) is complete at the end
  ' of the head, before ANY Content-Length/Transfer-Encoding/close-delimited arm
  ' below -- those headers describe a body that was never sent. `__http_decodeBody`
  ' asks the same predicate, so it discards whatever followed the head.
  ' `__http_statusOfHead` never raises (see its own comment), so a status line
  ' this helper cannot parse falls through to the ordinary framing checks
  ' unresolved, and a genuinely malformed status line still surfaces from
  ' `finish`'s parse, not from `done`'s completion check -- `done`'s declared
  ' Errors table is unaffected by this change.
  IF __http_bodylessResponse(__http_statusOfHead(headStr), s.state.method) THEN
    RETURN TRUE
  END IF
  LET bodyStart AS Integer = he + 4
  LET have AS Integer = len(s.state.raw) - bodyStart
  LET framing AS Integer = __http_framingLength(headStr)
  IF framing = -1 THEN
    MUT at AS Integer = s.state.scanAt
    IF at < bodyStart OR at > len(s.state.raw) THEN
      at = bodyStart
    END IF
    MUT scanErr AS Integer = 0
    LET resumeAt AS Integer = __http_chunkedScan(s.state.raw, at) TRAP(e)
      scanErr = e.code
      RECOVER -1
    END TRAP
    IF scanErr <> 0 OR resumeAt = -1 THEN
      RETURN TRUE
    END IF
    s.state.scanAt = resumeAt
    RETURN FALSE
  END IF
  ' bug-858: no Content-Length, no chunked — close-delimited (RFC 9112 §6.3
  ' rule 8). There is no frame to satisfy; the peer's EOF is the end of the
  ' body, so the frame is complete exactly when the stream has closed.
  IF framing = -2 THEN
    RETURN closed
  END IF
  RETURN have >= framing
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("http_frameComplete", BODY));
}
