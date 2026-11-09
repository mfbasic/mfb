//! `__http_hostHeader` — shared private helper for the `http` package.
//!
//! Registered via `add_helper`; renders in the helper section of the assembled
//! source, in the order `mod.rs` calls the helpers. Body byte-significant
//! (2-space indent → `.ncode` columns); do not reformat.

use crate::codegen::registry::{RegistryHelper, RegistryPackage};

#[rustfmt::skip]
const BODY: &str =
r#"' The `Host` header's authority. An IPv6 host (`net::Url` stores it without its
' brackets) is re-bracketed by `toString(Url)`'s rule — a host containing `:` —
' so `[::1]:8080` never goes out as the ambiguous `::1:8080` (bug-872).
FUNC __http_hostHeader(url AS net::Url) AS String
  MUT host AS String = url.host
  IF strings::contains(host, ":") THEN
    host = "[" & host & "]"
  END IF
  IF url.port = __http_defaultPort(url.scheme) THEN
    RETURN host
  END IF
  RETURN host & ":" & toString(url.port)
END FUNC"#;

pub(crate) fn register(pkg: &mut RegistryPackage) {
    pkg.add_helper(RegistryHelper::always("http_hostHeader", BODY));
}
