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

/// bug-1781: the marker judged is the binding's own, not its name's. A `RES f`
/// in one `IF` arm and a `LET f` of data in the sibling arm are two bindings;
/// the function's owner table names `f` (for the `RES` one), and the `LET`
/// is still a `LET`. Checked on the source path with the markers lowering sets,
/// so the unwrapped entry point (no owner-table restoration) is called.
#[test]
fn a_let_beside_a_same_named_res_in_a_sibling_block_is_a_let() {
    let mut res_f = bind("f", "fs.File", None, true, false);
    if let IrOp::Bind { resource, .. } = &mut res_f {
        *resource = true;
    }
    let let_f = bind("f", "Integer", Some(int_const("42")), false, false);
    for (then_body, else_body) in [
        (vec![res_f.clone()], vec![let_f.clone()]),
        (vec![let_f.clone()], vec![res_f.clone()]),
    ] {
        let mut f = func_returns(
            "run",
            "Nothing",
            vec![],
            vec![IrOp::If {
                condition: const_of("Boolean", "true"),
                then_body,
                else_body,
                loc: IrSourceLoc::default(),
            }],
        );
        f.resource_owners
            .insert("f".to_string(), crate::ir::resource_escape::ResOwner::Local);
        let got: Vec<String> = super::super::collect_source_diagnostics(
            &project(vec![f], vec![]),
            std::path::Path::new("/proj"),
            &[],
            &[],
            &[],
            &crate::ir::LinkSpans::default(),
        )
        .into_iter()
        .map(|d| d.rule)
        .collect();
        assert_eq!(count_rule(&got, "TYPE_RES_REQUIRES_RESOURCE"), 0, "{got:?}");
        assert_eq!(count_rule(&got, "TYPE_RESOURCE_REQUIRES_RES"), 0, "{got:?}");
    }
}

/// bug-1781: the same marker still refuses `RES` on data and a bare resource.
#[test]
fn the_binds_own_marker_still_carries_both_res_rules() {
    let marked = |name: &str, ty: &str, resource: bool| {
        let mut b = bind(name, ty, None, true, false);
        if let IrOp::Bind { resource: r, .. } = &mut b {
            *r = resource;
        }
        b
    };
    let rules_of = |body: Vec<IrOp>| -> Vec<String> {
        super::super::collect_source_diagnostics(
            &project(vec![func_returns("run", "Nothing", vec![], body)], vec![]),
            std::path::Path::new("/proj"),
            &[],
            &[],
            &[],
            &crate::ir::LinkSpans::default(),
        )
        .into_iter()
        .map(|d| d.rule)
        .collect()
    };
    let got = rules_of(vec![marked("n", "Integer", true)]);
    assert_eq!(count_rule(&got, "TYPE_RES_REQUIRES_RESOURCE"), 1, "{got:?}");
    let got = rules_of(vec![marked("h", "fs.File", false)]);
    assert_eq!(count_rule(&got, "TYPE_RESOURCE_REQUIRES_RES"), 1, "{got:?}");
}
