use super::*;

/// Maximum statement-block-nesting depth. Each nested block turns into a
/// `parse_statement_block → parse_statement → parse_*_statement` native-frame
/// chain (and an equally deep AST re-walked by every later pass), so unbounded
/// nesting would overflow the stack with a SIGABRT before any diagnostic
/// (audit-2 FE-03 / bug-183). Matches `MAX_EXPR_DEPTH` and `ir::verify`'s
/// `MAX_DEPTH`; no real source nests control flow this deep.
const MAX_STMT_DEPTH: usize = 256;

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
                            target: Box::new(Expression::Identifier(resource.clone())),
                            member: "state".to_string(),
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
        let mut handler = Vec::new();
        self.bare_trap_depth += usize::from(is_synthetic_trap_binding(&binding));
        while !self.is_at_end() && !self.is_end_block(Keyword::Trap) {
            if let Some(statement) = self.parse_statement() {
                handler.push(statement);
            } else {
                self.synchronize();
            }
            self.skip_separators();
        }
        self.bare_trap_depth -= usize::from(is_synthetic_trap_binding(&binding));
        self.leave_stmt();
        if !self.consume_end_block(Keyword::Trap, "TRAP block must end with END TRAP.") {
            return None;
        }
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

    pub(super) fn parse_if_statement(&mut self) -> Option<Statement> {
        let token = self.advance().clone();
        let condition = self.parse_expression()?;
        if !self.consume_keyword(Keyword::Then, "IF statements must include THEN.") {
            return None;
        }

        if !self.is_statement_end() {
            let then_body = vec![self.parse_simple_statement(true)?];
            let else_body = if self.match_keyword(Keyword::Else) {
                vec![self.parse_simple_statement(false)?]
            } else {
                Vec::new()
            };
            return Some(Statement::If {
                condition,
                then_body,
                else_body,
                line: token.line,
            });
        }

        self.consume_statement_end("Expected end of statement after IF header.");
        self.skip_separators();
        let then_body = self.parse_statement_block(&[
            BlockTerminator::Else,
            BlockTerminator::ElseIf,
            BlockTerminator::EndIf,
        ]);
        let else_body = self.parse_if_tail();

        if !self.consume_end_block(Keyword::If, "IF block must end with END IF.") {
            return None;
        }

        Some(Statement::If {
            condition,
            then_body,
            else_body,
            line: token.line,
        })
    }

    pub(super) fn parse_if_tail(&mut self) -> Vec<Statement> {
        if self.check_keyword(Keyword::Else) {
            let else_token = self.advance().clone();
            if self.check_keyword(Keyword::If) {
                // `ELSE IF` is not a spelling of `ELSEIF`: reported once, then read as the
                // `ELSEIF` clause it was meant to be so the IF still closes at its END IF.
                let token = self.advance().clone();
                self.report(
                    "MFB_PARSE_UNEXPECTED_TOKEN",
                    "`ELSE IF` is not a clause; write `ELSEIF`.",
                    &token,
                );
                return self.parse_elseif_clause(&else_token);
            }
            self.consume_statement_end("Expected end of statement after ELSE.");
            self.skip_separators();
            return self.parse_statement_block(&[BlockTerminator::EndIf]);
        }

        if self.match_keyword(Keyword::ElseIf) {
            let token = self.previous().clone();
            return self.parse_elseif_clause(&token);
        }

        Vec::new()
    }

    /// An `ELSEIF` clause, the cursor just past its keyword: the nested `IF` it stands
    /// for, with its own clauses after it.
    fn parse_elseif_clause(&mut self, token: &Token) -> Vec<Statement> {
        let Some(condition) = self.parse_expression() else {
            return Vec::new();
        };
        if !self.consume_keyword(Keyword::Then, "ELSEIF clauses must include THEN.") {
            return Vec::new();
        }
        self.consume_statement_end("Expected end of statement after ELSEIF header.");
        self.skip_separators();
        let then_body = self.parse_statement_block(&[
            BlockTerminator::Else,
            BlockTerminator::ElseIf,
            BlockTerminator::EndIf,
        ]);
        let else_body = self.parse_if_tail();
        vec![Statement::If {
            condition,
            then_body,
            else_body,
            line: token.line,
        }]
    }

    pub(super) fn parse_match_statement(&mut self) -> Option<Statement> {
        let token = self.advance().clone();
        let expression = self.parse_expression()?;
        self.consume_statement_end("Expected end of statement after MATCH expression.");
        self.skip_separators();

        let mut cases = Vec::new();
        while !self.is_at_end() && !self.is_end_block(Keyword::Match) {
            if !self.match_keyword(Keyword::Case) {
                let token = self.peek().clone();
                self.report(
                    "MFB_PARSE_UNEXPECTED_STATEMENT",
                    "MATCH blocks contain CASE clauses.",
                    &token,
                );
                self.synchronize();
                self.skip_separators();
                continue;
            }

            let case_token = self.previous().clone();
            let pattern = if self.match_keyword(Keyword::Else) {
                MatchPattern::Else
            } else {
                self.parse_match_pattern()?
            };
            let guard = if self.match_keyword(Keyword::When) {
                Some(self.parse_expression()?)
            } else {
                None
            };
            self.consume_statement_end("Expected end of statement after CASE pattern.");
            self.skip_separators();
            let body =
                self.parse_statement_block(&[BlockTerminator::Case, BlockTerminator::EndMatch]);
            cases.push(MatchCase {
                pattern,
                guard,
                body,
                line: case_token.line,
            });
        }

        if !self.consume_end_block(Keyword::Match, "MATCH block must end with END MATCH.") {
            return None;
        }

        Some(Statement::Match {
            expression,
            cases,
            line: token.line,
        })
    }

    pub(super) fn parse_match_pattern(&mut self) -> Option<MatchPattern> {
        if let Some(type_name) = self.try_parse_union_case_type() {
            if !self.consume_kind(
                TokenKind::LParen,
                "Union CASE patterns must bind one local with `(`.",
            ) {
                return None;
            }
            let binding =
                self.consume_identifier("Union CASE patterns must bind a local identifier.")?;
            if !self.consume_kind(
                TokenKind::RParen,
                "Union CASE pattern binding must close with `)`.",
            ) {
                return None;
            }
            return Some(MatchPattern::Union { type_name, binding });
        }

        let first = self.parse_expression()?;
        if !self.match_kind(TokenKind::Comma) {
            return Some(MatchPattern::Literal(first));
        }

        let mut patterns = vec![first];
        loop {
            patterns.push(self.parse_expression()?);
            if !self.match_kind(TokenKind::Comma) {
                break;
            }
        }
        Some(MatchPattern::OneOf(patterns))
    }

    pub(super) fn try_parse_union_case_type(&mut self) -> Option<String> {
        if !matches!(self.peek().kind, TokenKind::Identifier(_)) {
            return None;
        }
        let saved = self.current;
        // bug-480 Defect B1: a union CASE names a TYPE, so the qualified spelling
        // is normalized exactly as a type annotation's is. `parse_qualified_name`
        // deliberately does not normalize (it also serves qualified function and
        // constant references), so the rewrite is applied here. Without it
        // `CASE json::JsonBool(b)` was not recognized as a variant at all: the
        // MATCH read as covering nothing and reported every variant uncovered.
        let name = self.parse_qualified_name("")?;
        let name = self.normalize_qualified_type_name(name);
        if self.check_kind(&TokenKind::LParen) {
            Some(name)
        } else {
            self.current = saved;
            None
        }
    }

    pub(super) fn parse_for_statement(&mut self) -> Option<Statement> {
        let token = self.advance().clone();
        if self.match_keyword(Keyword::Each) {
            return self.parse_for_each_statement(token);
        }
        let name = self.consume_identifier("FOR loop variable must be an identifier.")?;
        if !self.consume_kind(
            TokenKind::Equal,
            "FOR loop must assign the initial value with `=`.",
        ) {
            return None;
        }
        let start = self.parse_expression()?;
        if !self.consume_keyword(
            Keyword::To,
            "FOR loop must include TO before the end value.",
        ) {
            return None;
        }
        let end = self.parse_expression()?;
        let step = if self.match_keyword(Keyword::Step) {
            Some(self.parse_expression()?)
        } else {
            None
        };
        self.consume_statement_end("Expected end of statement after FOR header.");
        self.skip_separators();
        let body = self.parse_statement_block(&[BlockTerminator::Next]);
        if !self.consume_keyword(Keyword::Next, "FOR block must end with NEXT.") {
            return None;
        }
        self.consume_statement_end("Expected end of statement after NEXT.");
        Some(Statement::For {
            name,
            start,
            end,
            step,
            body,
            line: token.line,
        })
    }

    pub(super) fn parse_for_each_statement(&mut self, token: Token) -> Option<Statement> {
        let name = self.consume_identifier("FOR EACH loop variable must be an identifier.")?;
        if !self.consume_keyword(
            Keyword::In,
            "FOR EACH must include IN before the collection.",
        ) {
            return None;
        }
        let iterable = self.parse_expression()?;
        self.consume_statement_end("Expected end of statement after FOR EACH header.");
        self.skip_separators();
        let body = self.parse_statement_block(&[BlockTerminator::Next]);
        if !self.consume_keyword(Keyword::Next, "FOR EACH block must end with NEXT.") {
            return None;
        }
        self.consume_statement_end("Expected end of statement after NEXT.");
        Some(Statement::ForEach {
            name,
            iterable,
            body,
            line: token.line,
        })
    }

    pub(super) fn parse_while_statement(&mut self) -> Option<Statement> {
        let token = self.advance().clone();
        let condition = self.parse_expression()?;
        self.consume_statement_end("Expected end of statement after WHILE header.");
        self.skip_separators();
        let body = self.parse_statement_block(&[BlockTerminator::EndWhile]);
        if !self.consume_end_block(Keyword::While, "WHILE block must end with END WHILE.") {
            return None;
        }
        Some(Statement::While {
            kind: LoopKind::While,
            condition,
            body,
            line: token.line,
        })
    }

    pub(super) fn parse_do_statement(&mut self) -> Option<Statement> {
        let token = self.advance().clone();
        if self.match_keyword(Keyword::While) {
            let condition = self.parse_expression()?;
            self.consume_statement_end("Expected end of statement after DO WHILE header.");
            self.skip_separators();
            let body = self.parse_statement_block(&[BlockTerminator::Loop]);
            if !self.consume_keyword(Keyword::Loop, "DO WHILE block must end with LOOP.") {
                return None;
            }
            self.consume_statement_end("Expected end of statement after LOOP.");
            return Some(Statement::While {
                kind: LoopKind::Do,
                condition,
                body,
                line: token.line,
            });
        }

        self.consume_statement_end("Expected end of statement after DO.");
        self.skip_separators();
        let body = self.parse_statement_block(&[BlockTerminator::Loop]);
        if !self.consume_keyword(Keyword::Loop, "DO block must end with LOOP.") {
            return None;
        }
        if !self.consume_keyword(
            Keyword::Until,
            "DO blocks must end with LOOP UNTIL <condition>.",
        ) {
            return None;
        }
        let condition = self.parse_expression()?;
        self.consume_statement_end("Expected end of statement after LOOP UNTIL condition.");
        Some(Statement::DoUntil {
            body,
            condition,
            line: token.line,
        })
    }

    pub(super) fn parse_statement_block(
        &mut self,
        terminators: &[BlockTerminator],
    ) -> Vec<Statement> {
        // Every nested control-flow body (IF/FOR/WHILE/DO/MATCH) re-enters here
        // through `parse_statement`, so bounding this single funnel bounds the whole
        // native-frame chain — and the equally-recursive AST re-walks in resolver /
        // the former source checker / monomorph / ir::lower that run before `ir::verify`'s own
        // `MAX_DEPTH` backstop (audit-2 FE-03 / bug-183). Past the cap we stop
        // recursing and let the block unwind with a reported error rather than
        // overflowing the stack with no diagnostic.
        if !self.enter_stmt() {
            return Vec::new();
        }
        let mut body = Vec::new();
        while !self.is_at_end() && !self.check_block_terminator(terminators) {
            if let Some(statement) = self.parse_statement() {
                body.push(statement);
            } else {
                self.synchronize();
            }
            self.skip_separators();
        }
        self.leave_stmt();
        body
    }

    /// Enter one statement-block-nesting level, reporting and returning `false` when
    /// the maximum depth is exceeded. On the `false` path the counter is already
    /// rewound (the caller must simply bail); otherwise the caller must pair a
    /// successful `enter_stmt` with exactly one `leave_stmt`.
    pub(super) fn enter_stmt(&mut self) -> bool {
        self.stmt_depth += 1;
        if self.stmt_depth > MAX_STMT_DEPTH {
            let token = self.peek().clone();
            self.report(
                "MFB_PARSE_BLOCK_TOO_DEEP",
                "Statement block nesting is too deep.",
                &token,
            );
            // Latch after the one diagnostic prints, then collapse the cursor to
            // `Eof`: the ~256 enclosing blocks unwind without recursing further or
            // emitting the trailing "missing END" cascade (bug-183).
            self.depth_exceeded = true;
            self.seek_to_end();
            self.stmt_depth -= 1;
            false
        } else {
            true
        }
    }

    pub(super) fn leave_stmt(&mut self) {
        self.stmt_depth -= 1;
    }

    pub(super) fn check_block_terminator(&self, terminators: &[BlockTerminator]) -> bool {
        terminators.iter().any(|terminator| match terminator {
            BlockTerminator::Case => self.check_keyword(Keyword::Case),
            BlockTerminator::Else => self.check_keyword(Keyword::Else),
            BlockTerminator::ElseIf => self.check_keyword(Keyword::ElseIf),
            BlockTerminator::EndIf => self.is_end_block(Keyword::If),
            BlockTerminator::EndMatch => self.is_end_block(Keyword::Match),
            BlockTerminator::EndWhile => self.is_end_block(Keyword::While),
            BlockTerminator::Loop => self.check_keyword(Keyword::Loop),
            BlockTerminator::Next => self.check_keyword(Keyword::Next),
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
