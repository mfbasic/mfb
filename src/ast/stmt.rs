use super::*;

impl<'a> FileParser<'a> {
    /// plan-180-B: the loop kind that must follow `EXIT` or `CONTINUE` (`FOR`,
    /// `DO`, or `WHILE`). Any other follower is one diagnostic — `rule` — reported
    /// at the token after the keyword, and the statement fails to parse.
    fn parse_loop_kind_after(&mut self, keyword: &str, rule: &str) -> Option<LoopKind> {
        if self.match_keyword(Keyword::For) {
            Some(LoopKind::For)
        } else if self.match_keyword(Keyword::Do) {
            Some(LoopKind::Do)
        } else if self.match_keyword(Keyword::While) {
            Some(LoopKind::While)
        } else {
            let unexpected = self.peek().clone();
            self.report(
                rule,
                &format!("{keyword} must be followed by FOR, DO, or WHILE."),
                &unexpected,
            );
            None
        }
    }

    /// The optional loop variable after `EXIT FOR` / `CONTINUE FOR`. Only a `FOR` takes
    /// one: after `DO`/`WHILE` an identifier is left for the end-of-statement check to
    /// reject, so `EXIT DO x` keeps its existing error.
    fn parse_loop_target(&mut self, kind: LoopKind) -> Option<String> {
        if kind != LoopKind::For {
            return None;
        }
        if let TokenKind::Identifier(name) = self.peek().kind.clone() {
            self.advance();
            return Some(name);
        }
        None
    }

    pub(super) fn parse_statement(&mut self) -> Option<Statement> {
        if self.check_keyword(Keyword::If) {
            return self.parse_if_statement();
        }

        if self.check_keyword(Keyword::Match) {
            return self.parse_match_statement();
        }

        if self.check_keyword(Keyword::For) {
            return self.parse_for_statement();
        }

        if self.check_keyword(Keyword::While) {
            return self.parse_while_statement();
        }

        if self.check_keyword(Keyword::Do) {
            return self.parse_do_statement();
        }

        self.parse_simple_statement(false)
    }

    pub(super) fn parse_simple_statement(
        &mut self,
        allow_else_terminator: bool,
    ) -> Option<Statement> {
        // Whatever this statement reports, its terminator check and the generic
        // fallback do not add a second diagnostic for the same mistake.
        let outer = std::mem::replace(&mut self.statement_mark, self.diagnostics);
        let statement = self.parse_simple_statement_inner(allow_else_terminator);
        self.statement_mark = outer;
        statement
    }

    fn parse_simple_statement_inner(&mut self, allow_else_terminator: bool) -> Option<Statement> {
        if self.reject_stray_closer() {
            return None;
        }
        if self.check_keyword(Keyword::If)
            || self.check_keyword(Keyword::Match)
            || self.check_keyword(Keyword::For)
            || self.check_keyword(Keyword::While)
            || self.check_keyword(Keyword::Do)
        {
            let token = self.peek().clone();
            self.report(
                "MFB_PARSE_UNEXPECTED_TOKEN",
                "Inline IF branches must use a simple statement.",
                &token,
            );
            return None;
        }

        if self.check_keyword(Keyword::Let)
            || self.check_keyword(Keyword::Mut)
            || self.check_keyword(Keyword::Res)
        {
            let keyword = self.advance().clone();
            let mutable = matches!(keyword.kind, TokenKind::Keyword(Keyword::Mut));
            let resource = matches!(keyword.kind, TokenKind::Keyword(Keyword::Res));
            let name = self.consume_identifier("Binding name must be an identifier.")?;
            let type_name = if self.match_keyword(Keyword::As) {
                self.parse_type_name()
            } else {
                None
            };
            // A `STATE` clause is parsed on every binding; one placed on a `LET`/`MUT`
            // is refused by `TYPE_STATE_REQUIRES_RESOURCE` (bug-1032), not by the parser.
            let state_type = self.parse_optional_state();
            let value = if self.match_kind(TokenKind::Equal) {
                match self.parse_expression() {
                    Some(expr) => self.maybe_attach_postfix_trap(expr, allow_else_terminator),
                    None => None,
                }
            } else {
                None
            };
            if !matches!(value, Some(Expression::Trapped { .. })) {
                self.consume_simple_statement_end(
                    "Expected end of statement after binding.",
                    allow_else_terminator,
                );
            }
            return Some(Statement::Let {
                mutable,
                resource,
                state_type,
                name,
                type_name,
                value,
                line: keyword.line,
            });
        }

        if self.match_keyword(Keyword::Return) {
            let token = self.previous().clone();
            let value = if self.is_statement_end()
                || (allow_else_terminator && self.check_keyword(Keyword::Else))
            {
                None
            } else {
                self.parse_expression()
            };
            self.consume_simple_statement_end(
                "Expected end of statement after RETURN.",
                allow_else_terminator,
            );
            return Some(Statement::Return {
                value,
                line: token.line,
            });
        }

        if self.match_keyword(Keyword::Exit) {
            let token = self.previous().clone();
            let kind = self.parse_loop_kind_after("EXIT", "EXIT_UNKNOWN")?;
            let target = self.parse_loop_target(kind);
            self.consume_simple_statement_end(
                "Expected end of statement after EXIT.",
                allow_else_terminator,
            );
            return Some(Statement::Exit {
                kind,
                target,
                line: token.line,
            });
        }

        if self.match_keyword(Keyword::Continue) {
            let token = self.previous().clone();
            let kind = self.parse_loop_kind_after("CONTINUE", "CONTINUE_UNKNOWN")?;
            let target = self.parse_loop_target(kind);
            self.consume_simple_statement_end(
                "Expected end of statement after CONTINUE.",
                allow_else_terminator,
            );
            return Some(Statement::Continue {
                kind,
                target,
                line: token.line,
            });
        }

        if self.match_keyword(Keyword::Fail) {
            let token = self.previous().clone();
            let error = self.parse_expression()?;
            self.consume_simple_statement_end(
                "Expected end of statement after FAIL.",
                allow_else_terminator,
            );
            return Some(Statement::Fail {
                error,
                line: token.line,
            });
        }

        if self.match_keyword(Keyword::Propagate) {
            let token = self.previous().clone();
            self.consume_simple_statement_end(
                "Expected end of statement after PROPAGATE.",
                allow_else_terminator,
            );
            return Some(Statement::Propagate { line: token.line });
        }

        if self.match_keyword(Keyword::Recover) {
            let token = self.previous().clone();
            let value = if self.is_statement_end()
                || (allow_else_terminator && self.check_keyword(Keyword::Else))
            {
                None
            } else {
                self.parse_expression()
            };
            self.consume_simple_statement_end(
                "Expected end of statement after RECOVER.",
                allow_else_terminator,
            );
            return Some(Statement::Recover {
                value,
                line: token.line,
            });
        }

        // `resource.state = value` — the one member-target assignment, used to
        // replace a `RES` binding's `STATE` payload. The nested form
        // `resource.state.field = value` desugars to a `STATE` replacement with a
        // single-field `WITH` update, giving in-place field mutation (§4) while
        // reusing the one member-target assignment.
        if let TokenKind::Identifier(resource) = self.peek().kind.clone() {
            let on_state = self
                .tokens
                .get(self.current + 1)
                .is_some_and(|token| matches!(token.kind, TokenKind::Dot))
                && self.tokens.get(self.current + 2).is_some_and(|token| {
                    matches!(&token.kind, TokenKind::Identifier(member) if member == "state")
                });
            let state_assign = on_state
                && self
                    .tokens
                    .get(self.current + 3)
                    .is_some_and(|token| matches!(token.kind, TokenKind::Equal));
            // `resource.state.field =`
            let state_field_assign = on_state
                && self
                    .tokens
                    .get(self.current + 3)
                    .is_some_and(|token| matches!(token.kind, TokenKind::Dot))
                && self
                    .tokens
                    .get(self.current + 4)
                    .is_some_and(|token| matches!(token.kind, TokenKind::Identifier(_)))
                && self
                    .tokens
                    .get(self.current + 5)
                    .is_some_and(|token| matches!(token.kind, TokenKind::Equal));
            if state_assign || state_field_assign {
                let token = self.advance().clone(); // resource
                self.advance(); // .
                self.advance(); // state
                let field = if state_field_assign {
                    self.advance(); // .
                    let TokenKind::Identifier(field) = self.advance().kind.clone() else {
                        return None;
                    };
                    Some(field)
                } else {
                    None
                };
                self.advance(); // =
                let line = token.line;
                let value = self.parse_expression()?;
                let value = self.maybe_attach_postfix_trap(value, allow_else_terminator)?;
                if !matches!(value, Expression::Trapped { .. }) {
                    self.consume_simple_statement_end(
                        "Expected end of statement after assignment.",
                        allow_else_terminator,
                    );
                }
                // Desugar the nested-field form into a single-field `WITH` update
                // over the current state.
                //
                // bug-551: a postfix trap attached to the VALUE stays ON THE
                // VALUE, inside the update. It is the expression the author
                // wrote, and its type is what `RECOVER` has to supply -- hoisting
                // the trap out to cover the whole `WITH` would make `RECOVER`
                // owe a whole STATE RECORD for a program that only ever named one
                // field, which is the desugar leaking into the surface language.
                // `ir::lower`'s `StateAssign` arm recognises the buried trap and
                // binds its result before the update.
                let value = match field {
                    Some(field) => Expression::WithUpdate {
                        target: Box::new(Expression::MemberAccess {
                            target: Box::new(Expression::Identifier(
                                resource.clone(),
                                Default::default(),
                            )),
                            member: "state".to_string(),
                            at: Default::default(),
                        }),
                        updates: vec![RecordUpdate { field, value, line }],
                    },
                    None => value,
                };
                return Some(Statement::StateAssign {
                    resource,
                    value,
                    line,
                });
            }
        }

        // `record.field = value` (and the nested `a.b.c = value`) — a record field
        // write, which the language does not have: records are updated with
        // `WITH value { field := expr }` (§4). MFBASIC spells assignment and
        // equality both `=`, so with no guard here the statement falls through to
        // `parse_expression` below and the `=` binds as the *equality* operator:
        // the write becomes a Boolean comparison that is computed and thrown
        // away, silently, with no diagnostic whenever the two sides happen to be
        // comparable (bug-468). Reject it in statement position, where a bare
        // comparison can never be useful — a comparison in expression position
        // (`IF p.x = 77 THEN`) never reaches here. The `resource.state[.field] =`
        // forms are the one member-target assignment in the language and have
        // already returned above.
        if matches!(self.peek().kind, TokenKind::Identifier(_)) {
            let mut cursor = self.current;
            let mut segments: Vec<String> = Vec::new();
            // Walk the leading `ident (. ident)*` chain. `path_complete` stays
            // false if the chain runs out mid-`.` (`a.b. = c`), so a malformed
            // member path keeps its ordinary syntax diagnostic, not this one.
            let mut path_complete = false;
            while let Some(TokenKind::Identifier(name)) =
                self.tokens.get(cursor).map(|token| token.kind.clone())
            {
                segments.push(name);
                cursor += 1;
                if matches!(
                    self.tokens.get(cursor).map(|token| &token.kind),
                    Some(TokenKind::Dot)
                ) {
                    cursor += 1;
                } else {
                    path_complete = true;
                    break;
                }
            }
            if path_complete
                && segments.len() >= 2
                && matches!(
                    self.tokens.get(cursor).map(|token| &token.kind),
                    Some(TokenKind::Equal)
                )
            {
                let field = segments.last().expect("chain has at least two segments");
                let update = record_field_update_hint(&segments);
                let remedy = match state_through_field_hint(&segments) {
                    Some((holder, write)) => format!(
                        "If `{holder}` is a resource, its `STATE` is written through a `RES` binding: {write}; if it is a record, update it with `{update}`."
                    ),
                    None => format!("Update the record with `{update}`."),
                };
                let token = self.tokens[cursor].clone();
                self.report(
                    "MFB_PARSE_RECORD_FIELD_ASSIGNMENT",
                    &format!(
                        "Cannot assign to record field `{field}` — `=` in statement position is the equality operator, so this is a discarded comparison, not a write. {remedy}"
                    ),
                    &token,
                );
                return None;
            }
        }

        // bug-551: `pkg::Name = value` — a write to an imported package's
        // `EXPORT MUT`. §13 calls an exported top-level `MUT` "package state
        // visible to importers", and the IR merge is already built for it:
        // `ir::package::visit_op_targets_mut` qualifies an `AssignGlobal` naming a
        // package global to the merged `<id>.package.Name` definition, which is
        // one physical slot (a consumer's write IS visible to the package's own
        // code). Only the parser was missing: `::` is its own token, so this
        // matched neither the dotted-path guard above nor the plain-identifier
        // arm below, and fell through to `parse_expression`, where the `=` binds
        // as EQUALITY — the same silently-discarded comparison bug-468 closed for
        // `a.b = c`, reached by the other spelling.
        //
        // Parsed as an assignment unconditionally, not gated on the name being a
        // known global: the parser cannot answer that, and a bare comparison in
        // statement position is never useful (bug-468). A name that is not an
        // assignable imported binding is then reported by name resolution
        // (`Package `pkg` does not export `X``) or, for an `EXPORT LET`, by the
        // immutable-assignment rule that reads `global_muts` — both of which
        // name the problem, where the comparison named nothing.
        if let TokenKind::Identifier(package) = self.peek().kind.clone() {
            if matches!(
                self.tokens.get(self.current + 1).map(|token| &token.kind),
                Some(TokenKind::DoubleColon)
            ) {
                if let Some(TokenKind::Identifier(member)) = self
                    .tokens
                    .get(self.current + 2)
                    .map(|token| token.kind.clone())
                {
                    if self
                        .tokens
                        .get(self.current + 3)
                        .is_some_and(|token| matches!(token.kind, TokenKind::Equal))
                    {
                        let token = self.advance().clone();
                        self.advance();
                        self.advance();
                        self.advance();
                        let value = self.parse_expression()?;
                        let value = self.maybe_attach_postfix_trap(value, allow_else_terminator)?;
                        if !matches!(value, Expression::Trapped { .. }) {
                            self.consume_simple_statement_end(
                                "Expected end of statement after assignment.",
                                allow_else_terminator,
                            );
                        }
                        // The dotted internal spelling every other qualified
                        // reference carries; `IMPORT … AS` is normalized to the
                        // package name later, in lowering.
                        return Some(Statement::Assign {
                            name: format!("{package}.{member}"),
                            value,
                            line: token.line,
                        });
                    }
                }
            }
        }

        if let TokenKind::Identifier(name) = self.peek().kind.clone() {
            if self
                .tokens
                .get(self.current + 1)
                .is_some_and(|token| matches!(token.kind, TokenKind::Equal))
            {
                let token = self.advance().clone();
                self.advance();
                let value = self.parse_expression()?;
                let value = self.maybe_attach_postfix_trap(value, allow_else_terminator)?;
                if !matches!(value, Expression::Trapped { .. }) {
                    self.consume_simple_statement_end(
                        "Expected end of statement after assignment.",
                        allow_else_terminator,
                    );
                }
                return Some(Statement::Assign {
                    name,
                    value,
                    line: token.line,
                });
            }
        }

        let token = self.peek().clone();
        let expression = self.parse_expression();
        if expression.is_none() {
            if self.diagnostics <= self.statement_mark {
                self.report(
                    "MFB_PARSE_UNEXPECTED_STATEMENT",
                    "Statement is not recognized by the current parser.",
                    &token,
                );
            }
            return None;
        }
        let expression = self.maybe_attach_postfix_trap(
            expression.expect("checked expression"),
            allow_else_terminator,
        )?;
        if !matches!(expression, Expression::Trapped { .. }) {
            self.consume_simple_statement_end(
                "Expected end of statement after expression.",
                allow_else_terminator,
            );
        }
        Some(Statement::Expression {
            expression,
            line: token.line,
        })
    }

    /// The postfix inline `TRAP(e) … END TRAP` the cursor is on: its token, the index of
    /// that token, the binding, and the handler's statements. Its `END TRAP` pairs with
    /// the handler (`block_pairing`); a handler missing its END is reported at its header.
    pub(super) fn parse_trap_handler(&mut self) -> Option<(Token, usize, String, Vec<Statement>)> {
        let token = self.advance().clone();
        let trap_at = self.current - 1;
        // Parse the optional `(ident)`; a bare `TRAP` synthesizes the reserved
        // name so the caught error stays internally bound (PROPAGATE works) with
        // no name exposed to the user.
        let binding = if self.check_kind(&TokenKind::LParen) {
            self.advance();
            let binding = self.consume_identifier("TRAP must bind an error identifier.")?;
            if !self.consume_kind(TokenKind::RParen, "TRAP error binding must close with `)`.") {
                self.synchronize();
                return None;
            }
            binding
        } else {
            synthetic_trap_binding(self.bare_trap_depth)
        };
        self.consume_statement_end("Expected end of statement after TRAP header.");
        self.skip_separators();

        // A handler statement may itself carry a postfix trap, so this loop is a
        // `parse_statement → parse_simple_statement → maybe_attach_postfix_trap →
        // parse_statement` recursion funnel just like `parse_statement_block` —
        // and it was the one funnel bug-183's cap never counted, so deeply nested
        // inline traps overflowed the native stack with no diagnostic (bug-289).
        // Counting it here bounds both the parse frames and the equally recursive
        // `Expression::Trapped` re-walks in the passes that run before
        // `ir::verify`'s own depth backstop.
        if !self.enter_stmt() {
            return None;
        }
        self.open_block(Closer::Trap, &token);
        let mut handler = Vec::new();
        self.bare_trap_depth += usize::from(is_synthetic_trap_binding(&binding));
        // The handler's statements are not part of the statement the trap is attached to:
        // what that statement reported does not silence their own checks.
        let outer_mark = std::mem::replace(&mut self.statement_mark, usize::MAX);
        while !self.is_at_end() && !self.at_block_end() {
            let start = self.current;
            if let Some(statement) = self.parse_statement() {
                handler.push(statement);
            } else {
                self.recover_failed_statement(start);
            }
            self.skip_separators();
        }
        self.statement_mark = outer_mark;
        self.bare_trap_depth -= usize::from(is_synthetic_trap_binding(&binding));
        self.leave_stmt();
        if self.close_block(Closer::Trap, "TRAP block must end with END TRAP.") {
            self.consume_end_block(Keyword::Trap, "TRAP block must end with END TRAP.");
        }
        Some((token, trap_at, binding, handler))
    }

    /// Parse a postfix inline `TRAP(e) … END TRAP` if one immediately follows
    /// the just-parsed expression. Returns the expression wrapped in
    /// `Expression::Trapped` when a trap is attached, otherwise the expression
    /// unchanged. Inline traps are only legal at the top level of a binding,
    /// assignment, or bare-expression statement, so they are never attached
    /// inside an inline `IF` branch (`allow_else_terminator`).
    pub(super) fn maybe_attach_postfix_trap(
        &mut self,
        subject: Expression,
        allow_else_terminator: bool,
    ) -> Option<Expression> {
        // A postfix trap is recognized when `TRAP` is followed either by its
        // `(ident)` binding or, for the bare form, by a statement terminator
        // (newline / `:` / EOF). `TRAP` is a reserved keyword that can never
        // begin a following statement, so a bare `TRAP` immediately after a
        // completed binding/assignment/expr-statement is unambiguously a postfix
        // trap. The `allow_else_terminator` guard still forbids attaching a trap
        // inside an inline `IF … THEN …` branch.
        let followed_by_trap = self.tokens.get(self.current + 1).is_some_and(|token| {
            matches!(
                token.kind,
                TokenKind::LParen | TokenKind::Newline | TokenKind::Colon | TokenKind::Eof
            )
        });
        if allow_else_terminator || !self.check_keyword(Keyword::Trap) || !followed_by_trap {
            return Some(subject);
        }

        // The handler's statements parse expressions of their own, so take the
        // subject's tree depth now (bug-501).
        let subject_depth = self.expr_tree_depth;
        let (token, trap_at, binding, handler) = self.parse_trap_handler()?;
        if !self.note_expr_tree_depth(subject_depth + 1, trap_at) {
            return None;
        }
        Some(Expression::Trapped {
            expression: Box::new(subject),
            binding,
            handler,
            line: token.line,
        })
    }
}

/// The statement that performs the write `a.b.c = <value>` was reaching for:
/// `a = WITH a { b := WITH a.b { c := <value> } }`.
///
/// `WITH` builds a copy and leaves its operand unchanged (spec §4), so the copy
/// has to be assigned back to the root binding; a bare `WITH a { … }` statement
/// compiles and discards the copy, losing the write just as the comparison did.
/// `path` is the whole member chain, root first and field last (≥ 2 segments).
/// bug-1762: the remedy for a chain that reaches a `STATE` through a field,
/// `h.handle.state.pos = <value>` (spec resource-management §15: not a form the
/// language provides). `.state` is the one member that reaches a resource's
/// `STATE`, but a record may also declare a field named `state`, and the parser
/// has no types, so the hint names both readings: for a resource, bind the
/// holder with `RES` (an alias) and write through it, never a `WITH` over the
/// handle, which cannot update a resource. Returns the holder's spelling and the
/// bind-then-write statements, or `None` when no `state` member follows a field.
fn state_through_field_hint(path: &[String]) -> Option<(String, String)> {
    let at = (2..path.len()).find(|&index| path[index] == "state")?;
    let holder = path[..at].join(".");
    let alias = &path[at - 1];
    let tail = &path[at + 1..];
    let write = if tail.len() <= 1 {
        format!("{alias}.{} = <value>", path[at..].join("."))
    } else {
        let mut state_path = vec![format!("{alias}.state")];
        state_path.extend(tail.iter().cloned());
        record_field_update_hint(&state_path)
    };
    Some((
        holder.clone(),
        format!("`RES {alias} = {holder}`, then `{write}`"),
    ))
}

fn record_field_update_hint(path: &[String]) -> String {
    let mut update = "<value>".to_string();
    for depth in (1..path.len()).rev() {
        let record = path[..depth].join(".");
        update = format!("WITH {record} {{ {} := {update} }}", path[depth]);
    }
    format!("{} = {update}", path[0])
}
