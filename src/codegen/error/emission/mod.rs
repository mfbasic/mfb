//! `codegen::error::emission` module wiring.

pub(crate) mod builder_error_emission;
pub(crate) mod fail_status;
pub(crate) mod native_fail;
pub(crate) mod park_error_helper;
pub(crate) mod raise_stub;
pub(crate) use native_fail::*;
pub(crate) use park_error_helper::ParkedErrorSource;
