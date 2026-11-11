//! bug-1031: `RES` on a type that is provably not a resource is
//! `TYPE_RES_REQUIRES_RESOURCE` at every position the marker can be written,
//! through the one shared check (`check_res_marker`). The local binding, the
//! plain record field and the collection element had it; the top-level binding,
//! the return (FUNC and native `LINK`), and a field or element whose marked type
//! carries a `STATE` clause never reached it.

use super::*;

fn top_level(name: &str, ty: &str, resource: bool) -> IrProject {
    let mut p = project(
        vec![func_returns("run", "Nothing", vec![], vec![ret_none()])],
        vec![],
    );
    let mut b = binding(name, ty, Some(int_const("1")), false, true);
    b.resource = resource;
    p.bindings.push(b);
    p
}

fn returning(returns: &str, resource: bool) -> IrProject {
    let mut f = func_returns("make", returns, vec![], vec![]);
    f.return_resource = resource;
    project(vec![f], vec![])
}

#[test]
fn a_top_level_binding_marked_res_on_data_is_refused() {
    expect_rule(
        &top_level("top", "Integer", true),
        "TYPE_RES_REQUIRES_RESOURCE",
    );
    expect_rule(
        &top_level("top", "Integer STATE Cur", true),
        "TYPE_RES_REQUIRES_RESOURCE",
    );
    expect_no_rule(
        &top_level("top", "Integer", false),
        "TYPE_RES_REQUIRES_RESOURCE",
    );
    expect_no_rule(
        &top_level("g", "fs.File", true),
        "TYPE_RES_REQUIRES_RESOURCE",
    );
}

#[test]
fn a_return_marked_res_on_data_is_refused() {
    expect_rule(&returning("Integer", true), "TYPE_RES_REQUIRES_RESOURCE");
    expect_rule(
        &returning("Integer STATE Cur", true),
        "TYPE_RES_REQUIRES_RESOURCE",
    );
    expect_no_rule(&returning("Integer", false), "TYPE_RES_REQUIRES_RESOURCE");
    expect_no_rule(&returning("fs.File", true), "TYPE_RES_REQUIRES_RESOURCE");
}

#[test]
fn a_native_return_marked_res_on_data_is_refused() {
    let mut lf = link_fn();
    lf.return_resource = true;
    expect_rule(&project_with_link(lf, vec![]), "TYPE_RES_REQUIRES_RESOURCE");
    expect_no_rule(
        &project_with_link(link_fn(), vec![]),
        "TYPE_RES_REQUIRES_RESOURCE",
    );
}

#[test]
fn a_field_or_element_marked_res_on_data_with_state_is_refused() {
    let mut ty = record_typed("Holder", &[("field", "RES Integer STATE Cur")]);
    ty.file = "src/main.mfb".to_string();
    let f = func_returns("run", "Nothing", vec![], vec![]);
    let got = rules(&project(vec![f], vec![ty]));
    assert_eq!(count_rule(&got, "TYPE_RES_REQUIRES_RESOURCE"), 1, "{got:?}");

    let f = func_returns(
        "run",
        "Nothing",
        vec![param("xs", "List OF RES Integer STATE Cur", None)],
        vec![],
    );
    let got = rules(&project(vec![f], vec![]));
    assert_eq!(count_rule(&got, "TYPE_RES_REQUIRES_RESOURCE"), 1, "{got:?}");
}

/// Source-path rule ids (the only path that holds a top-level binding's or a
/// return's `RES` marker, bug-1031).
fn source_rules(project: &IrProject) -> Vec<String> {
    super::collect_source_diagnostics(
        project,
        std::path::Path::new("/proj"),
        &[],
        &[],
        &[],
        &crate::ir::LinkSpans::default(),
    )
    .into_iter()
    .map(|d| d.rule)
    .collect()
}

/// bug-1330: the missing-marker half of the same shared check. A bare
/// resource top-level binding or return is `TYPE_RESOURCE_REQUIRES_RES`, as a
/// bare local binding already was; the marked form and bare data are clean.
#[test]
fn a_bare_resource_top_level_binding_or_return_is_refused() {
    const RULE: &str = "TYPE_RESOURCE_REQUIRES_RES";
    let count = |p: &IrProject| count_rule(&source_rules(p), RULE);
    assert_eq!(count(&top_level("g", "fs.File", false)), 1);
    assert_eq!(count(&top_level("g", "fs.File", true)), 0);
    assert_eq!(count(&top_level("g", "Integer", false)), 0);
    assert_eq!(count(&returning("fs.File", false)), 1);
    assert_eq!(count(&returning("fs.File STATE Cur", false)), 1);
    assert_eq!(count(&returning("fs.File", true)), 0);
    assert_eq!(count(&returning("Integer", false)), 0);
}

/// A decoded `.mfp` carries neither marker (bug-1031), so the package path
/// cannot read an unmarked top-level binding or return as a missing `RES`.
#[test]
fn the_package_path_does_not_read_an_absent_marker_as_bare() {
    expect_no_rule(
        &top_level("g", "fs.File", false),
        "TYPE_RESOURCE_REQUIRES_RES",
    );
    expect_no_rule(&returning("fs.File", false), "TYPE_RESOURCE_REQUIRES_RES");
}

/// A native `LINK` return's marker is encoded (`link_codec`), so the bare half
/// holds on both paths.
#[test]
fn a_bare_resource_native_return_is_refused() {
    let mut lf = link_fn();
    lf.return_type = ParameterType::parse("fs.File");
    let got = rules(&project_with_link(lf.clone(), vec![]));
    assert_eq!(count_rule(&got, "TYPE_RESOURCE_REQUIRES_RES"), 1, "{got:?}");
    lf.return_resource = true;
    expect_no_rule(&project_with_link(lf, vec![]), "TYPE_RESOURCE_REQUIRES_RES");
}
