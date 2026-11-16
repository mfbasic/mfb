//! plan-24-C: file-scope PRIVATE top-level names.
//!
//! `PRIVATE` is a file-local boundary: two files may each declare a `PRIVATE`
//! symbol with the same name without colliding, and a file-local `PRIVATE`
//! shadows a project `PUBLIC` of the same name *within its file* (with a
//! warning). This pass runs once, right after parsing and before the first
//! resolve, and renames every `PRIVATE` top-level declaration to an untypeable,
//! file-unique internal name `#<hash>$<name>` (see
//! [`crate::internal_name::mangle_private`]), rewriting the references *inside the
//! same file* to match. After it, private names are globally unique, so every
//! later stage (resolve, monomorph, IR, NIR, native symbols) sees distinct names
//! and needs no per-file visibility bookkeeping.
//!
//! One name can be both: a `PRIVATE FUNC f` beside a `PUBLIC`/`EXPORT FUNC f`
//! with a different signature is a legal overload set (bug-912). Only the
//! `PRIVATE` declaration is renamed; the file's references to `f` all become the
//! file-scoped name, and that name's overload set is the file's own `f`
//! declarations of every visibility (built by the monomorphizer, and checked for
//! a same-signature duplicate by the resolver).
//!
//! Reference rewriting is scope-aware: a reference shadowed by a local binding
//! (param, `LET`/`MUT`, `FOR`/`FOR EACH` variable, lambda param, `MATCH` binding,
//! or `TRAP` binding) is left alone.

use crate::ast::{
    AstProject, CallArg, ConstructorArg, DocHeaderKind, Expression, Item, MatchPattern, Statement,
    TestGroup, TestGroupMember, Visibility,
};
use crate::internal_name::{file_scope_hash, mangle_private};
use crate::rules::PendingDiagnostic;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Rename file-local `PRIVATE` top-level declarations to `#<hash>$name` and
/// rewrite their in-file references. Returns shadow warnings and (should never
/// fire) file-hash collisions.
pub fn scope_privates(project: &mut AstProject) -> Vec<PendingDiagnostic> {
    let mut diagnostics = Vec::new();

    // 1. Per-file hash + collision guard (distinct paths must hash distinctly).
    let mut seen_hash: HashMap<String, String> = HashMap::new();
    let file_hashes: Vec<String> = project
        .files
        .iter()
        .map(|file| {
            let hash = file_scope_hash(&file.path);
            match seen_hash.get(&hash) {
                Some(prev) if prev != &file.path => diagnostics.push(PendingDiagnostic {
                    rule: "PRIVATE_PATH_HASH_COLLISION".to_string(),
                    detail: format!(
                        "file-scope hash collision between `{prev}` and `{}`",
                        file.path
                    ),
                    path: PathBuf::from(&file.path),
                    line: 1,
                }),
                Some(_) => {}
                None => {
                    seen_hash.insert(hash.clone(), file.path.clone());
                }
            }
            hash
        })
        .collect();

    // 2. Project-wide non-PRIVATE names, for shadow detection.
    let mut public_names: HashSet<String> = HashSet::new();
    for file in &project.files {
        for item in &file.items {
            if let Some((name, visibility, _)) = item_name_vis(item) {
                if !matches!(visibility, Visibility::Private) {
                    public_names.insert(name.to_string());
                }
            }
        }
    }

    // 3. Per file: build the rename maps, warn on shadowing, rename decls, rewrite refs.
    for (index, file) in project.files.iter_mut().enumerate() {
        // Toolchain-provided source (injected builtin packages, the `<builtin …>`
        // prelude) is left untouched.
        if file.internal || file.path.starts_with('<') {
            continue;
        }
        let hash = &file_hashes[index];
        let mut rename: HashMap<String, String> = HashMap::new();
        let mut private_types: HashMap<String, String> = HashMap::new();
        // Names whose PRIVATE declarations in this file include something other
        // than a `FUNC`. Only a name that is PRIVATE purely as functions can form
        // an overload set with a same-file PUBLIC/EXPORT `FUNC` (see below).
        let mut private_non_function: HashSet<String> = HashSet::new();
        for item in &file.items {
            if let Some((name, Visibility::Private, is_type)) = item_name_vis(item) {
                if !matches!(item, Item::Function(_)) {
                    private_non_function.insert(name.to_string());
                }
                let mangled = mangle_private(hash, name);
                if public_names.contains(name) {
                    diagnostics.push(PendingDiagnostic {
                        rule: "PRIVATE_SHADOWS_PUBLIC".to_string(),
                        detail: format!(
                            "PRIVATE `{name}` shadows a PUBLIC declaration of the same name \
                             within this file."
                        ),
                        path: PathBuf::from(&file.path),
                        line: item_line(item),
                    });
                }
                if is_type {
                    private_types.insert(name.to_string(), mangled.clone());
                }
                rename.insert(name.to_string(), mangled);
            }
        }
        if rename.is_empty() {
            continue;
        }
        for item in &mut file.items {
            // bug-912: visibility is not part of a callable's identity, so a
            // PUBLIC/EXPORT `FUNC` and a PRIVATE `FUNC` of the same name in one
            // file are overloads of each other. Only the PRIVATE one is
            // file-scoped: the PUBLIC/EXPORT sibling keeps its source name, so it
            // stays callable from the other files and stays in the package's
            // export table. References inside this file are still rewritten to
            // the file-scoped name, which the monomorphizer resolves against both
            // (`Monomorphizer::new` adds the same-file sibling to that name's
            // overload set). Every other same-name pairing is not overloadable and
            // keeps colliding under the one file-scoped name.
            let public_overload = matches!(
                &*item,
                Item::Function(function)
                    if !matches!(function.visibility, Visibility::Private)
                        && !private_non_function.contains(&function.name)
            );
            if !public_overload {
                rename_decl(item, &rename);
            }
            rewrite_item_refs(item, &rename, &private_types);
        }
        rename_doc_headers(&mut file.items, &rename);
    }

    diagnostics
}

/// `(name, visibility, is_type)` for a top-level item that carries visibility.
fn item_name_vis(item: &Item) -> Option<(&str, Visibility, bool)> {
    match item {
        Item::Binding(b) => Some((&b.name, b.visibility, false)),
        Item::Function(f) => Some((&f.name, f.visibility, false)),
        Item::Type(t) => Some((&t.name, t.visibility, true)),
        // bug-288: a RESOURCE name is registered by the resolver as a *type* -- it
        // appears in type positions (`RES db AS Db`, `AS RES Db`, LINK signatures).
        // Reporting `is_type: false` renamed the declaration while leaving every
        // reference to it untouched, which is a guaranteed build failure.
        Item::Resource(r) => Some((&r.name, r.visibility, true)),
        Item::FuncAlias(a) => Some((&a.name, a.visibility, false)),
        Item::Link(_) | Item::Doc(_) | Item::Testing(_) => None,
    }
}

fn item_line(item: &Item) -> usize {
    match item {
        Item::Binding(b) => b.line,
        Item::Function(f) => f.line,
        Item::Type(t) => t.line,
        Item::Resource(r) => r.line,
        Item::FuncAlias(a) => a.line,
        Item::Link(_) | Item::Doc(_) | Item::Testing(_) => 0,
    }
}

/// Rename the declaration's own name to its mangled form.
fn rename_decl(item: &mut Item, rename: &HashMap<String, String>) {
    let name = match item {
        Item::Binding(b) => &mut b.name,
        Item::Function(f) => &mut f.name,
        Item::Type(t) => &mut t.name,
        Item::Resource(r) => &mut r.name,
        Item::FuncAlias(a) => &mut a.name,
        Item::Link(_) | Item::Doc(_) | Item::Testing(_) => return,
    };
    if let Some(mangled) = rename.get(name) {
        *name = mangled.clone();
    }
}

/// Rewrite references (calls, identifiers, constructors, type annotations) inside
/// a declaration to the mangled private names.
fn rewrite_item_refs(
    item: &mut Item,
    rename: &HashMap<String, String>,
    types: &HashMap<String, String>,
) {
    match item {
        Item::Function(function) => {
            if let Some(ret) = function.return_type.as_mut() {
                *ret = rewrite_type_str(ret, types);
            }
            let mut locals: HashSet<String> = HashSet::new();
            for param in function.params.iter_mut() {
                if let Some(ty) = param.type_name.as_mut() {
                    *ty = rewrite_type_str(ty, types);
                }
                // bug-288: a `p AS T STATE S` parameter names a type in its
                // STATE clause as well as its type_name.
                if let Some(state) = param.state_type.as_mut() {
                    *state = rewrite_type_str(state, types);
                }
                // plan-136-A: a default resolves at the declaration, where no
                // parameter is a local, so every PRIVATE name in it is rewritten.
                if let Some(default) = param.default.as_mut() {
                    rewrite_expr(default, rename, types, &HashSet::new());
                }
                locals.insert(param.name.clone());
            }
            // bug-285: a function-level TRAP body sees the function body's locals,
            // not just the params. `Resolver::resolve_function` resolves the body
            // with `&mut locals`, so every *top-level* `LET`/`MUT` in the body is
            // still in `locals` when the trap block is resolved; nested blocks
            // (IF/FOR/WHILE/MATCH) go through `resolve_nested_block`, which clones
            // and therefore does not leak. Mirror exactly that rule here — without
            // it, a body local shadowing a same-named file PRIVATE is not shielded
            // and its trap-body reference is mangled to the private (silent wrong
            // value).
            let body_locals: Vec<String> = function
                .body
                .iter()
                .filter_map(|stmt| match stmt {
                    Statement::Let { name, .. } => Some(name.clone()),
                    _ => None,
                })
                .collect();
            rewrite_block(&mut function.body, rename, types, &locals);
            if let Some(trap) = function.trap.as_mut() {
                let mut trap_locals = locals.clone();
                trap_locals.extend(body_locals);
                trap_locals.insert(trap.name.clone());
                rewrite_block(&mut trap.body, rename, types, &trap_locals);
            }
        }
        Item::Type(type_decl) => {
            // Every type position of a declaration: a union's `INCLUDES` and
            // member list name types exactly as a record field does (bug-2030,
            // bug-1971: the member list was the one left un-renamed, so a member
            // naming a PRIVATE type was unknown, or bound another file's PUBLIC
            // type of that name).
            for include in type_decl.includes.iter_mut() {
                *include = rewrite_type_str(include, types);
            }
            for field in type_decl.fields.iter_mut() {
                field.type_name = rewrite_type_str(&field.type_name, types);
            }
            for variant in type_decl.variants.iter_mut() {
                variant.name = rewrite_type_str(&variant.name, types);
            }
        }
        Item::Binding(binding) => {
            if let Some(ty) = binding.type_name.as_mut() {
                *ty = rewrite_type_str(ty, types);
            }
            if let Some(value) = binding.value.as_mut() {
                rewrite_expr(value, rename, types, &HashSet::new());
            }
        }
        Item::Testing(testing) => {
            // TESTING case bodies are ordinary statement blocks and may reference
            // file-local PRIVATE declarations; rewrite them before the block is
            // desugared into generated `AS Nothing` functions (plan-18-A).
            for group in testing.groups.iter_mut() {
                rewrite_test_group(group, rename, types);
            }
        }
        Item::Resource(resource) => {
            // bug-288: `CLOSE BY <func>` names a function, so it follows `rename`
            // rather than the type map. A private close op in the same file is
            // mangled at its declaration, and this reference has to follow it.
            if let Some(mangled) = rename.get(&resource.close_fn) {
                resource.close_fn = mangled.clone();
            }
        }
        Item::Link(link) => {
            // bug-288: a LINK block's signatures are type positions like any other,
            // and a native func may both take and produce a private resource type.
            // These were skipped entirely, so `AS RES Db` kept naming the
            // un-mangled `Db` after the declaration became `…$Db`.
            for function in link.functions.iter_mut() {
                for param in function.params.iter_mut() {
                    if let Some(type_name) = param.type_name.as_mut() {
                        *type_name = rewrite_type_str(type_name, types);
                    }
                    if let Some(state) = param.state_type.as_mut() {
                        *state = rewrite_type_str(state, types);
                    }
                    // plan-136-A: a LINK default reads the declaration scope too.
                    if let Some(default) = param.default.as_mut() {
                        rewrite_expr(default, rename, types, &HashSet::new());
                    }
                }
                if let Some(return_type) = function.return_type.as_mut() {
                    *return_type = rewrite_type_str(return_type, types);
                }
                if let Some(state_type) = function.return_state_type.as_mut() {
                    *state_type = rewrite_type_str(state_type, types);
                }
            }
            for cstruct in link.cstructs.iter_mut() {
                // The C-side name is local to the LINK block and is not nameable by
                // ordinary code, so only the MFBASIC record it maps to is rewritten.
                cstruct.maps_to = rewrite_type_str(&cstruct.maps_to, types);
            }
        }
        Item::Doc(doc) => {
            // A FUNC header's parenthesized overload selector is a list of type
            // positions (bug-1846). The header NAME is a declaration reference,
            // renamed by `rename_doc_headers` once the file's declarations are.
            for param in doc.header_params.iter_mut().flatten() {
                *param = rewrite_type_str(param, types);
            }
        }
        Item::FuncAlias(_) => {}
    }
}

/// bug-1846: a `DOC` header names the declaration it documents, so it follows the
/// rename like every other reference in its file: a header naming a file-PRIVATE
/// declaration names its file-scoped name, and the resolver, persistence and the
/// doc page then find that declaration, never a same-named PUBLIC one of another
/// file. The one header that keeps its source name is a FUNC header selecting a
/// same-file PUBLIC/EXPORT overload of the name (bug-912), because that overload
/// kept its source name: a parenthesized header selects by parameter types, a bare
/// one selects the PUBLIC overloads, as the name they are visible under.
fn rename_doc_headers(items: &mut [Item], rename: &HashMap<String, String>) {
    let kept_functions: Vec<(String, Vec<String>)> = items
        .iter()
        .filter_map(|item| match item {
            Item::Function(function) if !rename.contains_key(&function.name) => None,
            Item::Function(function) => {
                Some((function.name.clone(), crate::ast::param_types(function)))
            }
            _ => None,
        })
        .collect();
    for item in items.iter_mut() {
        let Item::Doc(doc) = item else {
            continue;
        };
        let Some(mangled) = rename.get(&doc.header_name) else {
            continue;
        };
        let selects_kept_overload = matches!(doc.header_kind, DocHeaderKind::Func)
            && kept_functions.iter().any(|(name, params)| {
                *name == doc.header_name
                    && doc
                        .header_params
                        .as_ref()
                        .is_none_or(|wanted| *params == crate::ast::normalize_types(wanted))
            });
        if !selects_kept_overload {
            doc.header_name = mangled.clone();
        }
    }
}

/// Rewrite the case bodies of a `TGROUP` (and its nested sub-groups) so file-local
/// `PRIVATE` references inside them resolve before the block is desugared.
fn rewrite_test_group(
    group: &mut TestGroup,
    rename: &HashMap<String, String>,
    types: &HashMap<String, String>,
) {
    for member in group.members.iter_mut() {
        match member {
            TestGroupMember::Case(case) => {
                rewrite_block(&mut case.body, rename, types, &HashSet::new());
            }
            TestGroupMember::Group(nested) => rewrite_test_group(nested, rename, types),
        }
    }
}

/// Process a statement block in its own scope (a clone of the enclosing locals,
/// so inner bindings do not leak out).
fn rewrite_block(
    stmts: &mut [Statement],
    rename: &HashMap<String, String>,
    types: &HashMap<String, String>,
    locals: &HashSet<String>,
) {
    let mut scope = locals.clone();
    for stmt in stmts.iter_mut() {
        rewrite_stmt(stmt, rename, types, &mut scope);
    }
}

fn rewrite_stmt(
    stmt: &mut Statement,
    rename: &HashMap<String, String>,
    types: &HashMap<String, String>,
    scope: &mut HashSet<String>,
) {
    match stmt {
        Statement::Let {
            name,
            type_name,
            state_type,
            value,
            ..
        } => {
            if let Some(value) = value.as_mut() {
                rewrite_expr(value, rename, types, scope);
            }
            if let Some(ty) = type_name.as_mut() {
                *ty = rewrite_type_str(ty, types);
            }
            // bug-288: a `RES x AS T STATE S` binding names a type in its STATE
            // clause too, and it was the one type position the rewrite skipped --
            // leaving `STATE DbInfo` pointing at a name the declaration no longer
            // has, which surfaces as TYPE_STATE_MISMATCH rather than as an
            // unresolved name.
            if let Some(state) = state_type.as_mut() {
                *state = rewrite_type_str(state, types);
            }
            // The binding is in scope only after its initializer.
            scope.insert(name.clone());
        }
        Statement::Assign { name, value, .. } => {
            rewrite_expr(value, rename, types, scope);
            if !scope.contains(name) {
                if let Some(mangled) = rename.get(name) {
                    *name = mangled.clone();
                }
            }
        }
        Statement::StateAssign {
            resource, value, ..
        } => {
            rewrite_expr(value, rename, types, scope);
            // bug-396: the target-name reference must be swept through the rename
            // map too -- exactly like the sibling `Assign` arm above. A local
            // target is always in `scope` and so is correctly left bare.
            if !scope.contains(resource) {
                if let Some(mangled) = rename.get(resource) {
                    *resource = mangled.clone();
                }
            }
        }
        Statement::Return { value, .. } | Statement::Recover { value, .. } => {
            if let Some(value) = value.as_mut() {
                rewrite_expr(value, rename, types, scope);
            }
        }
        Statement::Fail { error, .. } => rewrite_expr(error, rename, types, scope),
        Statement::Expression { expression, .. } => rewrite_expr(expression, rename, types, scope),
        Statement::If {
            condition,
            then_body,
            else_body,
            ..
        } => {
            rewrite_expr(condition, rename, types, scope);
            rewrite_block(then_body, rename, types, scope);
            rewrite_block(else_body, rename, types, scope);
        }
        Statement::Match {
            expression, cases, ..
        } => {
            rewrite_expr(expression, rename, types, scope);
            for case in cases.iter_mut() {
                let mut case_scope = scope.clone();
                match &mut case.pattern {
                    MatchPattern::Literal(expr) => rewrite_expr(expr, rename, types, scope),
                    MatchPattern::OneOf(exprs) => {
                        for expr in exprs.iter_mut() {
                            rewrite_expr(expr, rename, types, scope);
                        }
                    }
                    MatchPattern::Union { type_name, binding } => {
                        *type_name = rewrite_type_str(type_name, types);
                        case_scope.insert(binding.clone());
                    }
                    MatchPattern::Else => {}
                }
                if let Some(guard) = case.guard.as_mut() {
                    rewrite_expr(guard, rename, types, &case_scope);
                }
                rewrite_block(&mut case.body, rename, types, &case_scope);
            }
        }
        Statement::For {
            name,
            start,
            end,
            step,
            body,
            ..
        } => {
            rewrite_expr(start, rename, types, scope);
            rewrite_expr(end, rename, types, scope);
            if let Some(step) = step.as_mut() {
                rewrite_expr(step, rename, types, scope);
            }
            let mut body_scope = scope.clone();
            body_scope.insert(name.clone());
            rewrite_block(body, rename, types, &body_scope);
        }
        Statement::ForEach {
            name,
            iterable,
            body,
            ..
        } => {
            rewrite_expr(iterable, rename, types, scope);
            let mut body_scope = scope.clone();
            body_scope.insert(name.clone());
            rewrite_block(body, rename, types, &body_scope);
        }
        Statement::While {
            condition, body, ..
        } => {
            rewrite_expr(condition, rename, types, scope);
            rewrite_block(body, rename, types, scope);
        }
        Statement::DoUntil {
            body, condition, ..
        } => {
            rewrite_block(body, rename, types, scope);
            rewrite_expr(condition, rename, types, scope);
        }
        Statement::Exit { .. } | Statement::Continue { .. } | Statement::Propagate { .. } => {}
    }
}

fn rewrite_expr(
    expr: &mut Expression,
    rename: &HashMap<String, String>,
    types: &HashMap<String, String>,
    locals: &HashSet<String>,
) {
    match expr {
        Expression::Binary { left, right, .. } => {
            rewrite_expr(left, rename, types, locals);
            rewrite_expr(right, rename, types, locals);
        }
        Expression::Unary { operand, .. } => rewrite_expr(operand, rename, types, locals),
        Expression::Call {
            callee, arguments, ..
        } => {
            if !callee.contains('.') && !locals.contains(callee.as_str()) {
                if let Some(mangled) = rename.get(callee) {
                    *callee = mangled.clone();
                }
            }
            for arg in arguments.iter_mut() {
                match arg {
                    CallArg::Positional(value) | CallArg::Named { value, .. } => {
                        rewrite_expr(value, rename, types, locals)
                    }
                }
            }
        }
        Expression::Lambda {
            params,
            body,
            assign_target,
        } => {
            let mut inner = locals.clone();
            for param in params.iter() {
                inner.insert(param.name.clone());
            }
            if let Some(target) = assign_target.as_mut() {
                if !inner.contains(target.as_str()) {
                    if let Some(mangled) = rename.get(target) {
                        *target = mangled.clone();
                    }
                }
            }
            rewrite_expr(body, rename, types, &inner);
        }
        Expression::Constructor {
            type_name,
            arguments,
        } => {
            if !locals.contains(type_name.as_str()) {
                *type_name = rewrite_type_str(type_name, types);
            }
            for arg in arguments.iter_mut() {
                match arg {
                    ConstructorArg::Positional(value) | ConstructorArg::Named { value, .. } => {
                        rewrite_expr(value, rename, types, locals)
                    }
                }
            }
        }
        Expression::WithUpdate { target, updates } => {
            rewrite_expr(target, rename, types, locals);
            for update in updates.iter_mut() {
                rewrite_expr(&mut update.value, rename, types, locals);
            }
        }
        Expression::ListLiteral(items) => {
            for item in items.iter_mut() {
                rewrite_expr(item, rename, types, locals);
            }
        }
        Expression::SetLiteral {
            element_type,
            elements,
        } => {
            *element_type = rewrite_type_str(element_type, types);
            for item in elements.iter_mut() {
                rewrite_expr(item, rename, types, locals);
            }
        }
        Expression::MapLiteral {
            key_type,
            value_type,
            entries,
        } => {
            *key_type = rewrite_type_str(key_type, types);
            *value_type = rewrite_type_str(value_type, types);
            for (key, value) in entries.iter_mut() {
                rewrite_expr(key, rename, types, locals);
                rewrite_expr(value, rename, types, locals);
            }
        }
        Expression::MemberAccess { target, .. } => rewrite_expr(target, rename, types, locals),
        Expression::Trapped {
            expression,
            binding,
            handler,
            ..
        } => {
            rewrite_expr(expression, rename, types, locals);
            let mut inner = locals.clone();
            inner.insert(binding.clone());
            rewrite_block(handler, rename, types, &inner);
        }
        Expression::Identifier(name) => {
            if !locals.contains(name.as_str()) {
                if let Some(mangled) = rename.get(name) {
                    *expr = Expression::Identifier(mangled.clone());
                }
            }
        }
        Expression::String(_)
        | Expression::Number(_)
        | Expression::Scalar(_)
        | Expression::Boolean(_) => {}
    }
}

/// Rewrite every type position of `file`'s items through `types` (a whole-name
/// map), leaving value names alone — the walk `scope_privates` uses for PRIVATE
/// types, shared with the included-member aliases (`ast::included_members`,
/// bug-1568).
pub(crate) fn rewrite_file_type_names(
    file: &mut crate::ast::AstFile,
    types: &HashMap<String, String>,
) {
    let no_values = HashMap::new();
    for item in &mut file.items {
        rewrite_item_refs(item, &no_values, types);
    }
}

/// Rewrite each identifier token of a type string that names a key of `types`
/// (a file-local PRIVATE type, or a bare included-member alias) to its mapped
/// name. Type strings are token sequences (`List OF Foo`, `Map OF K TO V`,
/// `FUNC(Foo) AS Bar`), so replacing whole identifier tokens is safe — type
/// keywords (`OF`, `TO`, `AS`, `FUNC`) can never be a user type name. A
/// package-qualified name (`pkg.Foo`) is ONE token: it names the package's type,
/// never a bare key's (bug-1568).
fn rewrite_type_str(type_str: &str, types: &HashMap<String, String>) -> String {
    if types.is_empty() {
        return type_str.to_string();
    }
    let mut out = String::with_capacity(type_str.len());
    let mut ident = String::new();
    let flush = |ident: &mut String, out: &mut String| {
        if !ident.is_empty() {
            out.push_str(types.get(ident.as_str()).map_or(ident.as_str(), |m| m));
            ident.clear();
        }
    };
    for ch in type_str.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            ident.push(ch);
        } else {
            flush(&mut ident, &mut out);
            out.push(ch);
        }
    }
    flush(&mut ident, &mut out);
    out
}

#[cfg(test)]
mod tests;
