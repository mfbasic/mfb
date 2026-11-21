use super::*;

/// Maximum statement-block-nesting depth. Each nested block turns into a
/// `parse_statement_block → parse_statement → parse_*_statement` native-frame
/// chain (and an equally deep AST re-walked by every later pass), so unbounded
/// nesting would overflow the stack with a SIGABRT before any diagnostic
/// (audit-2 FE-03 / bug-183). Matches `MAX_EXPR_DEPTH` and `ir::verify`'s
/// `MAX_DEPTH`; no real source nests control flow this deep.
const MAX_STMT_DEPTH: usize = 256;

impl<'a> FileParser<'a> {
    pub(super) fn parse_if_statement(&mut self) -> Option<Statement> {
        let token = self.advance().clone();
        let header_start = self.current;
        let condition = self.parse_expression();
        let condition_parsed = condition.is_some();
        let then_found = condition_parsed
            && self.consume_keyword(Keyword::Then, "IF statements must include THEN.");
        let condition = match condition {
            Some(condition) if then_found => condition,
            _ => return self.recover_if_header(&token, header_start, condition_parsed),
        };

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
        let (then_body, else_body) = self.parse_if_block(&token);
        Some(Statement::If {
            condition,
            then_body,
            else_body,
            line: token.line,
        })
    }

    /// A block `IF`'s body, its `ELSEIF`/`ELSE` clauses and its `END IF`, the cursor just
    /// past the header line. A missing `END IF` is reported at `token` once
    /// (`block_pairing`).
    fn parse_if_block(&mut self, token: &Token) -> (Vec<Statement>, Vec<Statement>) {
        self.open_block(Closer::If, token);
        let then_body = self.parse_statement_block(&[
            BlockTerminator::Else,
            BlockTerminator::ElseIf,
            BlockTerminator::EndIf,
        ]);
        let else_body = self.parse_if_tail();
        if self.close_block(Closer::If, "IF block must end with END IF.") {
            self.consume_end_block(Keyword::If, "IF block must end with END IF.");
        }
        (then_body, else_body)
    }

    /// An `IF` header that failed (its condition or its `THEN`, already reported) opens
    /// a block like any other, so its body stays inside it and its `END IF` is its own
    /// (bug-1886). A header line that carries more than the header — a statement after
    /// `THEN`, or tokens after a condition with no `THEN` — is an inline `IF`, which has
    /// no block: its line is skipped.
    fn recover_if_header(
        &mut self,
        token: &Token,
        header_start: usize,
        condition_parsed: bool,
    ) -> Option<Statement> {
        let inline = self.header_line_has_inline_body(header_start)
            || (condition_parsed && !self.is_statement_end());
        self.synchronize();
        if inline {
            return None;
        }
        self.skip_separators();
        self.parse_if_block(token);
        None
    }

    /// Whether the line starting at token `start` has a `THEN` followed by something.
    fn header_line_has_inline_body(&self, start: usize) -> bool {
        let mut index = start;
        while let Some(token) = self.tokens.get(index) {
            match token.kind {
                TokenKind::Newline | TokenKind::Colon | TokenKind::Eof => return false,
                TokenKind::Keyword(Keyword::Then) => {
                    return self.tokens.get(index + 1).is_some_and(|next| {
                        !matches!(
                            next.kind,
                            TokenKind::Newline | TokenKind::Colon | TokenKind::Eof
                        )
                    });
                }
                _ => index += 1,
            }
        }
        false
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
    /// for, with its own clauses after it. A header that failed keeps its body (parsed
    /// and dropped) so the clause after it still pairs.
    fn parse_elseif_clause(&mut self, token: &Token) -> Vec<Statement> {
        let condition = self.parse_expression();
        let header_ok = condition.is_some()
            && self.consume_keyword(Keyword::Then, "ELSEIF clauses must include THEN.");
        if header_ok {
            self.consume_statement_end("Expected end of statement after ELSEIF header.");
        } else {
            self.synchronize();
        }
        self.skip_separators();
        let then_body = self.parse_statement_block(&[
            BlockTerminator::Else,
            BlockTerminator::ElseIf,
            BlockTerminator::EndIf,
        ]);
        let else_body = self.parse_if_tail();
        match condition {
            Some(condition) if header_ok => vec![Statement::If {
                condition,
                then_body,
                else_body,
                line: token.line,
            }],
            _ => Vec::new(),
        }
    }

    pub(super) fn parse_match_statement(&mut self) -> Option<Statement> {
        let token = self.advance().clone();
        let expression = self.parse_expression();
        self.end_block_header(
            expression.is_some(),
            "Expected end of statement after MATCH expression.",
        );

        self.open_block(Closer::Match, &token);
        let cases = self.parse_match_cases();
        if self.close_block(Closer::Match, "MATCH block must end with END MATCH.") {
            self.consume_end_block(Keyword::Match, "MATCH block must end with END MATCH.");
        }

        Some(Statement::Match {
            expression: expression?,
            cases,
            line: token.line,
        })
    }

    /// The `CASE` clauses of a `MATCH`, up to its `END MATCH` or any other open closer. A
    /// clause whose header failed keeps its body (parsed and dropped).
    fn parse_match_cases(&mut self) -> Vec<MatchCase> {
        let mut cases = Vec::new();
        while !self.is_at_end() && !self.at_block_end() {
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
                Some(MatchPattern::Else)
            } else {
                self.parse_match_pattern()
            };
            let guard = if self.match_keyword(Keyword::When) {
                self.parse_expression().map(Some)
            } else {
                Some(None)
            };
            let header = pattern.zip(guard);
            self.end_block_header(
                header.is_some(),
                "Expected end of statement after CASE pattern.",
            );
            let body =
                self.parse_statement_block(&[BlockTerminator::Case, BlockTerminator::EndMatch]);
            if let Some((pattern, guard)) = header {
                cases.push(MatchCase {
                    pattern,
                    guard,
                    body,
                    line: case_token.line,
                });
            }
        }
        cases
    }

    /// The end of a block header line, then the separators before its body: the
    /// statement-end check when the header parsed, otherwise the rest of the line is
    /// discarded (the failure was already reported once).
    fn end_block_header(&mut self, header_ok: bool, detail: &str) {
        if header_ok {
            self.consume_statement_end(detail);
        } else {
            self.synchronize();
        }
        self.skip_separators();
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
        let header = self.parse_for_header();
        self.end_block_header(
            header.is_some(),
            "Expected end of statement after FOR header.",
        );
        let body = self.parse_next_block(&token, "FOR");
        let (name, start, end, step) = header?;
        Some(Statement::For {
            name,
            start,
            end,
            step,
            body,
            line: token.line,
        })
    }

    #[allow(clippy::type_complexity)] // the four header parts, consumed once by the caller
    fn parse_for_header(&mut self) -> Option<(String, Expression, Expression, Option<Expression>)> {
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
        Some((name, start, end, step))
    }

    pub(super) fn parse_for_each_statement(&mut self, token: Token) -> Option<Statement> {
        let header = self.parse_for_each_header();
        self.end_block_header(
            header.is_some(),
            "Expected end of statement after FOR EACH header.",
        );
        let body = self.parse_next_block(&token, "FOR EACH");
        let (name, iterable) = header?;
        Some(Statement::ForEach {
            name,
            iterable,
            body,
            line: token.line,
        })
    }

    fn parse_for_each_header(&mut self) -> Option<(String, Expression)> {
        let name = self.consume_identifier("FOR EACH loop variable must be an identifier.")?;
        if !self.consume_keyword(
            Keyword::In,
            "FOR EACH must include IN before the collection.",
        ) {
            return None;
        }
        let iterable = self.parse_expression()?;
        Some((name, iterable))
    }

    /// A `FOR` / `FOR EACH` body and its `NEXT`, the cursor just past the header line.
    fn parse_next_block(&mut self, token: &Token, what: &str) -> Vec<Statement> {
        self.open_block(Closer::Next, token);
        let body = self.parse_statement_block(&[BlockTerminator::Next]);
        if self.close_block(Closer::Next, &format!("{what} block must end with NEXT.")) {
            self.advance();
            self.consume_statement_end("Expected end of statement after NEXT.");
        }
        body
    }

    pub(super) fn parse_while_statement(&mut self) -> Option<Statement> {
        let token = self.advance().clone();
        let condition = self.parse_expression();
        self.end_block_header(
            condition.is_some(),
            "Expected end of statement after WHILE header.",
        );
        self.open_block(Closer::While, &token);
        let body = self.parse_statement_block(&[BlockTerminator::EndWhile]);
        if self.close_block(Closer::While, "WHILE block must end with END WHILE.") {
            self.consume_end_block(Keyword::While, "WHILE block must end with END WHILE.");
        }
        Some(Statement::While {
            kind: LoopKind::While,
            condition: condition?,
            body,
            line: token.line,
        })
    }

    pub(super) fn parse_do_statement(&mut self) -> Option<Statement> {
        let token = self.advance().clone();
        if self.match_keyword(Keyword::While) {
            let condition = self.parse_expression();
            self.end_block_header(
                condition.is_some(),
                "Expected end of statement after DO WHILE header.",
            );
            self.open_block(Closer::Loop, &token);
            let body = self.parse_statement_block(&[BlockTerminator::Loop]);
            if self.close_block(Closer::Loop, "DO WHILE block must end with LOOP.") {
                self.advance();
                self.consume_statement_end("Expected end of statement after LOOP.");
            }
            return Some(Statement::While {
                kind: LoopKind::Do,
                condition: condition?,
                body,
                line: token.line,
            });
        }

        self.end_block_header(true, "Expected end of statement after DO.");
        self.open_block(Closer::Loop, &token);
        let body = self.parse_statement_block(&[BlockTerminator::Loop]);
        if !self.close_block(Closer::Loop, "DO block must end with LOOP.") {
            return None;
        }
        self.advance();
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
        // The body ends at one of its own terminators, at the END of any open block (its
        // own, or an enclosing one it is missing: `block_pairing`), or at end-of-file.
        while !self.is_at_end() && !self.check_block_terminator(terminators) && !self.at_block_end()
        {
            let start = self.current;
            if let Some(statement) = self.parse_statement() {
                body.push(statement);
            } else {
                self.recover_failed_statement(start);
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
