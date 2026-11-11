//! **Every waiting built-in's bound is the timeout convention's `timeoutMs`** (spec
//! `language builtin-functions` §18.4; owner ruling 2026-11-09, bug-1306: "follow the
//! standard timeout rules and names for all timeouts everywhere and always").
//!
//! bug-1127/bug-1306: `process::poll(p, ms, from)` and `thread::poll(t, ms)` each took a
//! required `ms`, so neither had the omit (unbounded) form and `process::poll` read a
//! negative value as "no deadline" where every other wait rejects it. Nothing failed:
//! the names and shapes were only ever checked by reading the pages. This census reads
//! the registry instead, so a new waiting member that spells its bound differently, or
//! makes it required, or leaves it out of §18.4's Conforming list, fails here.

use super::*;
use crate::codegen::error::constants::TIMEOUT_UNBOUNDED_SENTINEL;
use crate::types::ParameterType;

/// The §18.4 page, whose Conforming list must name every member checked here.
const SPEC: &str = include_str!("../../../docs/spec/language/18_builtin-functions.md");

/// The one parameter named `ms` that is not a wait bound: `os::sleep`'s duration
/// (owner, bug-1127). It waits for exactly that long, never "up to", so the
/// convention's omit/`0`/deadline meanings do not apply to it.
const DURATIONS: &[(&str, &str, &str)] = &[("os", "sleep", "ms")];

/// The members that bind a socket's later read/write deadline instead of waiting
/// (§18.4 "socket-option setters"): their `timeoutMs` is the value being set, so it
/// is required and cannot be omitted.
const SETTERS: &[&str] = &["setReadTimeout", "setWriteTimeout"];

/// Whether `name` spells a wait bound: anything carrying `timeout` or `deadline`, or
/// a bare millisecond count (`ms`, `waitMs`, ...). `millis` is not one: it is
/// `datetime::fromMillis`'s instant, a value rather than a wait.
fn names_a_wait_bound(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("timeout") || lower.contains("deadline") || lower == "ms" || name.ends_with("Ms")
}

#[test]
fn every_waiting_member_takes_the_conventional_timeout_ms() {
    let conforming = SPEC
        .split("**Conforming functions**")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .expect("§18.4 has a Conforming functions list");
    let mut failures = Vec::new();
    let mut checked = 0usize;
    for package in registry().packages() {
        for function in package.functions() {
            if function.internal_only {
                continue;
            }
            let qualified = format!("{}::{}", package.import_name(), function.name);
            let implementations = function.implementations();
            let mut takes_timeout = false;
            for (index, implementation) in implementations.iter().enumerate() {
                let where_ = format!("{qualified} impl {index}");
                for (position, param) in implementation.params.iter().enumerate() {
                    for alias in param.aliases {
                        if names_a_wait_bound(alias) {
                            failures.push(format!(
                                "{where_}: alias `{alias}` of `{}` spells a wait bound; \
                                 the convention's name is `timeoutMs`, with no alias",
                                param.name
                            ));
                        }
                    }
                    let duration = DURATIONS.iter().any(|(pkg, func, name)| {
                        *pkg == package.import_name()
                            && *func == function.name
                            && *name == param.name
                    });
                    if !names_a_wait_bound(param.name) || duration {
                        continue;
                    }
                    checked += 1;
                    if param.name != "timeoutMs" {
                        failures.push(format!(
                            "{where_}: `{}` bounds a wait; the convention spells it \
                             `timeoutMs`",
                            param.name
                        ));
                        continue;
                    }
                    takes_timeout = true;
                    if param.ty != ParameterType::Integer {
                        failures.push(format!("{where_}: `timeoutMs` is not an `Integer`"));
                    }
                    if let DefaultValue::Fill { expr, .. } = &param.default {
                        if *expr != TIMEOUT_UNBOUNDED_SENTINEL {
                            failures.push(format!(
                                "{where_}: an omitted `timeoutMs` is padded with `{expr}`, \
                                 not the unbounded sentinel; omitted means unbounded"
                            ));
                        }
                    }
                    if let Some(required) = implementation.params[position + 1..]
                        .iter()
                        .find(|later| matches!(later.default, DefaultValue::None))
                    {
                        failures.push(format!(
                            "{where_}: the required `{}` follows `timeoutMs`; the \
                             timeout is the optional trailing parameter",
                            required.name
                        ));
                    }
                    // Optional means the call may leave it out: a default of its own,
                    // or a sibling form that is this one without it (`tcp::connect`).
                    let omittable = !matches!(param.default, DefaultValue::None)
                        || implementations.iter().any(|other| {
                            other.params.len() + 1 == implementation.params.len()
                                && other
                                    .params
                                    .iter()
                                    .zip(&implementation.params)
                                    .all(|(a, b)| a.name == b.name && a.ty == b.ty)
                        });
                    if !omittable && !SETTERS.contains(&function.name) {
                        failures.push(format!(
                            "{where_}: `timeoutMs` is required; omitting it must mean \
                             unbounded (pad it with `TIMEOUT_UNBOUNDED_SENTINEL`)"
                        ));
                    }
                }
            }
            if takes_timeout && !conforming.contains(&format!("`{qualified}`")) {
                failures.push(format!(
                    "{qualified} takes a `timeoutMs` but §18.4's Conforming functions \
                     list does not name it"
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} waiting member(s) leave the timeout convention (spec §18.4):\n  {}",
        failures.len(),
        failures.join("\n  "),
    );
    assert!(
        checked >= 40,
        "the census only reached {checked} wait bounds, so it is not covering the surface"
    );
}
