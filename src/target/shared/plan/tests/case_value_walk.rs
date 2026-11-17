//! bug-1508: a runtime call written only in a `CASE` value still runs when the arm is
//! tried, so the plan must define its helper symbol and carry its platform imports, exactly
//! as for a call in the scrutinee, a guard or a body.

use super::*;
use crate::testutil::{nir_for_src, CodeTarget};

const SRC: &str = "\
IMPORT io

FUNC main AS Integer
  LET n = 3
  MATCH n
    CASE 3, len(io::readLine()) : RETURN 1
    CASE ELSE : RETURN 0
  END MATCH
  RETURN 0
END FUNC
";

fn module() -> NirModule {
    nir_for_src(
        SRC,
        CodeTarget::MacosAarch64,
        crate::target::NativeBuildMode::Console,
    )
    .expect("the program lowers to NIR")
}

#[test]
fn a_runtime_call_only_in_a_case_value_gets_its_symbol() {
    let symbols = runtime_symbols(&module());
    assert!(
        symbols.iter().any(|s| s == "_mfb_rt_io_io_readLine"),
        "the CASE value's `io::readLine` symbol is never defined: {symbols:?}"
    );
}

#[test]
fn a_runtime_call_only_in_a_case_value_gets_its_platform_imports() {
    let imports = platform_imports(&module(), &TestPlatform);
    let symbols: Vec<&str> = imports.iter().map(|i| i.symbol.as_str()).collect();
    assert!(
        symbols.contains(&"test_input"),
        "the CASE value's `io::readLine` import is never collected: {symbols:?}"
    );
}
