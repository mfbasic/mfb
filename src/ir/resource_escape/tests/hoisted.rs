//! bug-1582: a hoisted resource temporary (`resource_hoist`'s `$res_tmpN`) is
//! declared at the statement it was lifted out of, so the bug-291 ordering gate
//! never reports a container that statement itself declares.

use super::*;

const TEMP: &str = "$res_tmp0";

fn hoisted() -> HashSet<String> {
    HashSet::from([TEMP.to_string()])
}

fn records() -> HashSet<ParameterType> {
    HashSet::from([ParameterType::declared("Holder")])
}

fn returns(name: &str) -> HirStatement {
    HirStatement::Return {
        value: Some(ident(name)),
        line: 1,
    }
}

/// `LET hd = Holder[handle := fs::open(…)]` / `RETURN hd`, as the hoist leaves it.
fn record_form() -> HirFunction {
    func(vec![
        res(TEMP, open()),
        holder("hd", false, construct(TEMP)),
        returns("hd"),
    ])
}

#[test]
fn a_record_built_around_a_hoisted_producer_is_not_blocked_by_order() {
    let result = analyze_function_with(&record_form(), &records(), &HashSet::new(), &hoisted());
    assert_eq!(result.owner(TEMP), ResOwner::Local);
    // The control: told nothing was hoisted, the same body is a user-written
    // `RES` declared before its container, which bug-291 still reports.
    let unhoisted =
        analyze_function_with(&record_form(), &records(), &HashSet::new(), &HashSet::new());
    assert_eq!(
        unhoisted.owner(TEMP),
        ResOwner::FloatBlocked("hd".to_string())
    );
}

#[test]
fn a_list_built_around_a_hoisted_producer_is_not_blocked_by_order() {
    let mut xs = list("xs", HirExpression::ListLiteral(vec![ident(TEMP)]));
    if let HirStatement::Let { type_, .. } = &mut xs {
        *type_ = ParameterType::parse("List OF RES fs.File");
    }
    let body = vec![res(TEMP, open()), xs, returns("xs")];
    let result = analyze_function_with(
        &func(body.clone()),
        &HashSet::new(),
        &HashSet::new(),
        &hoisted(),
    );
    assert_eq!(result.owner(TEMP), ResOwner::Local);
    let unhoisted = analyze_function_with(
        &func(body),
        &HashSet::new(),
        &HashSet::new(),
        &HashSet::new(),
    );
    assert_eq!(
        unhoisted.owner(TEMP),
        ResOwner::FloatBlocked("xs".to_string())
    );
}

/// A statement that declares nothing (`xs = append(xs, fs::open(…))`) places its
/// temporary after every earlier binding, so a returned container declared before
/// it still takes the float, as it did before the temporary was placed.
#[test]
fn a_hoisted_producer_stored_into_an_earlier_returned_container_floats_to_it() {
    let result = analyze_function_with(
        &func(vec![
            list("xs", HirExpression::ListLiteral(vec![])),
            res(TEMP, open()),
            assign("xs", append("xs", TEMP)),
            returns("xs"),
        ]),
        &HashSet::new(),
        &HashSet::new(),
        &hoisted(),
    );
    assert_eq!(result.owner(TEMP), ResOwner::Float("xs".to_string()));
}

/// The non-goal: a user-written `RES f` declared before the returned container
/// keeps bug-291's report, whatever else in the function was hoisted.
#[test]
fn a_named_resource_declared_before_its_returned_container_stays_blocked() {
    let result = analyze_function_with(
        &func(vec![
            res("f", open()),
            holder("hd", false, construct("f")),
            returns("hd"),
        ]),
        &records(),
        &HashSet::new(),
        &hoisted(),
    );
    assert_eq!(result.owner("f"), ResOwner::FloatBlocked("hd".to_string()));
}
