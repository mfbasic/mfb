use super::*;
use crate::operators::UnaryOp;

/// The rule a repeated once-only native clause is reported under (the one `BIND STATE`
/// always used); a repeated `RETURN` is `NATIVE_ABI_RESULT_MARKER` instead.
const PARSE_RULE: &str = "MFB_PARSE_UNEXPECTED_STATEMENT";

/// `SUCCESS_ON` and `ERROR_ON` are one clause: a native FUNC has one success condition.
const GATE_CLAUSE: &str = "SUCCESS_ON or ERROR_ON";

impl<'a> FileParser<'a> {
    pub(super) fn parse_link_block(&mut self) -> Option<LinkBlock> {
        let keyword = self.advance().clone(); // the `LINK` contextual keyword
        let library = match self.peek().kind.clone() {
            TokenKind::String(value) => {
                self.advance();
                value
            }
            _ => {
                let token = self.peek().clone();
                self.report(
                    "MFB_PARSE_UNEXPECTED_TOKEN",
                    "LINK requires a native library name string, e.g. `LINK \"sqlite3\" AS ...`.",
                    &token,
                );
                self.synchronize();
                return None;
            }
        };
        if !self.consume_keyword(Keyword::As, "LINK requires `AS <alias>`.") {
            self.synchronize();
            return None;
        }
        let Some(alias) = self.consume_identifier("Expected a LINK alias name after `AS`.") else {
            self.synchronize();
            return None;
        };
        self.consume_statement_end("Expected end of statement after LINK header.");
        self.skip_separators();

        let mut functions = Vec::new();
        let mut cstructs = Vec::new();
        while !self.is_at_end() {
            if self.is_end_link() {
                self.advance(); // END
                self.advance(); // LINK
                self.consume_statement_end("Expected end of statement after END LINK.");
                return Some(LinkBlock {
                    library,
                    alias,
                    functions,
                    cstructs,
                    line: keyword.line,
                });
            }
            if self.check_keyword(Keyword::Func) {
                let start = self.current;
                if let Some(function) = self.parse_link_function() {
                    functions.push(function);
                } else {
                    // A FUNC that reached its own END has already consumed its line
                    // end; only a header that failed mid-line discards the rest of it.
                    self.recover_failed_statement(start);
                }
                self.skip_separators();
                continue;
            }
            if self.match_identifier_ci("CSTRUCT") {
                let start = self.current - 1;
                if let Some(cstruct) = self.parse_cstruct() {
                    cstructs.push(cstruct);
                } else {
                    self.recover_failed_statement(start);
                }
                self.skip_separators();
                continue;
            }
            let token = self.peek().clone();
            self.report(
                "MFB_PARSE_UNEXPECTED_STATEMENT",
                "A LINK block may only contain native FUNC and CSTRUCT declarations.",
                &token,
            );
            self.synchronize();
            self.skip_separators();
        }
        self.report(
            "MFB_PARSE_UNTERMINATED_BLOCK",
            "LINK block reached end-of-file before its END LINK statement.",
            &keyword,
        );
        None
    }

    /// `CSTRUCT <CName> AS <MfbType>` / `<field> <ctype>`… / `END CSTRUCT`
    /// (plan-50-B). The `CSTRUCT` identifier has already been consumed.
    ///
    /// Fields are read in **C declaration order** — the order is load-bearing,
    /// since it drives the computed offsets. There is deliberately no offset,
    /// size, or padding syntax: layout is computed, never declared.
    pub(super) fn parse_cstruct(&mut self) -> Option<CStructDecl> {
        let line = self.previous().line;
        let name = self.consume_identifier("CSTRUCT requires a C struct name.")?;
        if !self.consume_keyword(
            Keyword::As,
            "CSTRUCT requires `AS <Type>` naming the MFBASIC record it maps to.",
        ) {
            self.synchronize();
            return None;
        }
        let maps_to =
            self.consume_identifier("CSTRUCT `AS` requires the MFBASIC record type name.")?;
        self.consume_statement_end("Expected end of statement after the CSTRUCT header.");
        self.skip_separators();

        let mut fields = Vec::new();
        while !self.is_at_end() {
            if self.check_keyword(Keyword::End) {
                self.advance(); // END
                if !self.match_identifier_ci("CSTRUCT") {
                    let token = self.peek().clone();
                    self.report(
                        "MFB_PARSE_UNEXPECTED_TOKEN",
                        "END must name the block kind it closes (END CSTRUCT).",
                        &token,
                    );
                    self.synchronize();
                    return None;
                }
                self.consume_statement_end("Expected end of statement after END CSTRUCT.");
                return Some(CStructDecl {
                    name,
                    maps_to,
                    fields,
                    line,
                });
            }
            let field_line = self.peek().line;
            let Some(field_name) = self.consume_identifier("Expected a CSTRUCT field name.") else {
                self.synchronize();
                self.skip_separators();
                continue;
            };
            let Some(ctype) = self.parse_c_type_name() else {
                self.synchronize();
                self.skip_separators();
                continue;
            };
            self.consume_statement_end("Expected end of statement after a CSTRUCT field.");
            self.skip_separators();
            fields.push(CStructField {
                name: field_name,
                ctype,
                line: field_line,
            });
        }
        let token = self.peek().clone();
        self.report(
            "MFB_PARSE_UNTERMINATED_BLOCK",
            "CSTRUCT block reached end-of-file before its END CSTRUCT statement.",
            &token,
        );
        None
    }

    pub(super) fn parse_link_function(&mut self) -> Option<LinkFunction> {
        let func_token = self.advance().clone(); // FUNC
                                                 // A native function may be named after a keyword (e.g. `step`, which
                                                 // collides with `STEP`); accept a keyword token in this name position.
        let Some(name) =
            self.consume_name_or_keyword("Native function name must be an identifier.")
        else {
            self.synchronize();
            return None;
        };
        let params = if self.match_kind(TokenKind::LParen) {
            let params = self.parse_params();
            if !self.consume_kind(
                TokenKind::RParen,
                "Native function declarations must close the parameter list.",
            ) {
                self.synchronize();
                return None;
            }
            params
        } else {
            Vec::new()
        };
        let (return_type, return_resource, return_state_type) = if self.match_keyword(Keyword::As) {
            let return_resource = self.match_keyword(Keyword::Res);
            let return_type = self.parse_type_name();
            // A `RES` return may carry a `STATE T` clause (plan-53-A): the native
            // func produces a resource record holding a `T` payload. Only after
            // `RES`, mirroring the ordinary-func and param rules — a bare native
            // return has no STATE (§15.5's escape rule holds at the native boundary
            // too: only a `RES` producer can carry state out).
            let return_state_type = if return_resource {
                self.parse_optional_state()
            } else {
                None
            };
            (return_type, return_resource, return_state_type)
        } else {
            (None, false, None)
        };
        self.consume_statement_end("Expected end of native function header.");
        self.skip_separators();

        let mut symbol: Option<String> = None;
        let mut abi: Option<AbiSpec> = None;
        // The once-only clauses written so far (see `first_clause`). A SYMBOL / ABI
        // clause that is present but malformed has reported its own mistake; the
        // function is not also reported as missing it.
        let mut seen: Vec<&'static str> = Vec::new();
        let mut consts = Vec::new();
        let mut success_on: Option<Expression> = None;
        let mut result: Option<Expression> = None;
        let mut bind_in: Vec<BindIn> = Vec::new();
        let mut bind_state: Option<BindState> = None;
        let mut buffers: Vec<BufferSpec> = Vec::new();
        let mut result_length: Option<Expression> = None;
        let mut free: Option<FreeSpec> = None;

        while !self.is_at_end() {
            if self.check_keyword(Keyword::End) {
                self.advance(); // END
                if !self.consume_keyword(
                    Keyword::Func,
                    "END must name the block kind it closes (END FUNC).",
                ) {
                    self.synchronize();
                    return None;
                }
                self.consume_statement_end("Expected end of statement after END FUNC.");
                break;
            }
            if self.match_identifier_ci("SYMBOL") {
                if self.first_clause(&mut seen, "native FUNC", "SYMBOL", PARSE_RULE) {
                    symbol =
                        self.parse_string_literal("SYMBOL requires a native symbol name string.");
                    if symbol.is_some() {
                        self.consume_statement_end("Expected end of statement after SYMBOL.");
                    } else {
                        self.synchronize();
                    }
                } else {
                    self.synchronize();
                }
                self.skip_separators();
                continue;
            }
            if self.match_identifier_ci("ABI") {
                if !self.first_clause(&mut seen, "native FUNC", "ABI", PARSE_RULE) {
                    self.synchronize();
                    self.skip_separators();
                    continue;
                }
                abi = self.parse_abi_spec();
                if abi.is_some() {
                    self.consume_statement_end("Expected end of statement after ABI.");
                } else {
                    self.synchronize();
                }
                self.skip_separators();
                continue;
            }
            if self.match_identifier_ci("CONST") {
                if let Some(pin) = self.parse_const_pin() {
                    consts.push(pin);
                }
                self.consume_statement_end("Expected end of statement after CONST.");
                self.skip_separators();
                continue;
            }
            if self.match_identifier_ci("SUCCESS_ON") {
                if self.first_clause(&mut seen, "native FUNC", GATE_CLAUSE, PARSE_RULE) {
                    success_on = self.parse_expression();
                    self.consume_statement_end("Expected end of statement after SUCCESS_ON.");
                } else {
                    self.synchronize();
                }
                self.skip_separators();
                continue;
            }
            if self.match_identifier_ci("ERROR_ON") {
                if !self.first_clause(&mut seen, "native FUNC", GATE_CLAUSE, PARSE_RULE) {
                    self.synchronize();
                    self.skip_separators();
                    continue;
                }
                // ERROR_ON is the De Morgan complement of SUCCESS_ON; store the
                // negation so downstream stages see a single success condition.
                let (error_line, error_column) = (self.previous().line, self.previous().start);
                if let Some(expr) = self.parse_expression() {
                    success_on = Some(Expression::Unary {
                        operator: UnaryOp::Not,
                        operand: Box::new(expr),
                        line: error_line,
                        column: error_column,
                    });
                }
                self.consume_statement_end("Expected end of statement after ERROR_ON.");
                self.skip_separators();
                continue;
            }
            // plan-50-H: `RETURN <expr>` is the ONE result clause. `RETURN db` is
            // the degenerate case where the expression is a bare slot reference;
            // `RETURN status = 100` is the computed case that used to spell
            // RESULT. No grammar ambiguity: a native FUNC body holds clauses, not
            // statements, so `Keyword::Return` here can only be this clause.
            if self.match_keyword(Keyword::Return) {
                if !self.first_clause(
                    &mut seen,
                    "native FUNC",
                    "RETURN",
                    "NATIVE_ABI_RESULT_MARKER",
                ) {
                    self.synchronize();
                    self.skip_separators();
                    continue;
                }
                result = self.parse_expression();
                // plan-58-B: `RETURN <expr> LENGTH <expr>`. `LENGTH` is an
                // ordinary identifier, not an operator, so `parse_expression`
                // stops cleanly before it and this is unambiguous.
                if self.match_identifier_ci("LENGTH") {
                    result_length = self.parse_expression();
                }
                self.consume_statement_end("Expected end of statement after RETURN.");
                self.skip_separators();
                continue;
            }
            if self.match_identifier_ci("BIND") {
                // `BIND STATE <res> = <slot>` (plan-53-B) vs `BIND IN <slot> …`
                // (plan-50-E). STATE is a single-line clause; IN opens a block.
                if self.check_identifier_ci("STATE") {
                    self.advance(); // STATE
                    if self.first_clause(&mut seen, "native FUNC", "BIND STATE", PARSE_RULE) {
                        bind_state = self.parse_bind_state();
                    } else {
                        self.synchronize();
                    }
                } else if let Some(bind) = self.parse_bind_in() {
                    bind_in.push(bind);
                }
                self.skip_separators();
                continue;
            }
            if self.match_identifier_ci("FREE") {
                // A repeated FREE is still read as a block (its body is not the
                // function's clauses); its result is dropped.
                let first = self.first_clause(&mut seen, "native FUNC", "FREE", PARSE_RULE);
                let block = self.parse_free_block();
                if first {
                    free = block;
                }
                self.skip_separators();
                continue;
            }
            // plan-58-A: `BUFFER <slot> SIZE <expr>` gives an OUT CBuffer slot its
            // runtime byte capacity. A duplicate is NOT reported here — unlike
            // BIND STATE, whose "at most one" is a parse-level cardinality — it is
            // collected and rejected by `check_buffer_slots` rule 2, so the
            // package path gets the identical diagnostic.
            if self.match_identifier_ci("BUFFER") {
                if let Some(spec) = self.parse_buffer_spec() {
                    buffers.push(spec);
                }
                self.skip_separators();
                continue;
            }
            let token = self.peek().clone();
            self.report(
                "MFB_PARSE_UNEXPECTED_STATEMENT",
                "A native FUNC body may only contain SYMBOL, ABI, CONST, SUCCESS_ON, ERROR_ON, RETURN, BIND STATE, BIND IN, BUFFER, or FREE clauses.",
                &token,
            );
            self.synchronize();
            self.skip_separators();
        }

        let Some(symbol) = symbol else {
            if !seen.contains(&"SYMBOL") {
                self.report(
                    "MFB_PARSE_MISSING_NATIVE_SYMBOL",
                    "A native FUNC must declare its native SYMBOL.",
                    &func_token,
                );
            }
            return None;
        };
        let Some(abi) = abi else {
            if !seen.contains(&"ABI") {
                self.report(
                    "MFB_PARSE_MISSING_NATIVE_ABI",
                    "A native FUNC must declare its ABI signature.",
                    &func_token,
                );
            }
            return None;
        };

        Some(LinkFunction {
            name,
            params,
            return_type,
            return_resource,
            return_state_type,
            symbol,
            abi,
            consts,
            success_on,
            result,
            bind_in,
            bind_state,
            buffers,
            result_length,
            free,
            line: func_token.line,
        })
    }

    /// Claim a once-only clause of `owner` (a native FUNC or a FREE block): the first
    /// occurrence returns `true`; any later one reports `A <owner> may declare at most
    /// one <clause>.` at the clause keyword the cursor has just passed and returns
    /// `false`, so the caller drops the repeat and the first occurrence is the one kept.
    /// One check for every once-only clause; a clause that may repeat (`CONST`,
    /// `BIND IN`, `BUFFER`) does not call it.
    fn first_clause(
        &mut self,
        seen: &mut Vec<&'static str>,
        owner: &str,
        clause: &'static str,
        rule: &str,
    ) -> bool {
        if seen.contains(&clause) {
            let token = self.previous().clone();
            self.report(
                rule,
                &format!("A {owner} may declare at most one {clause}."),
                &token,
            );
            return false;
        }
        seen.push(clause);
        true
    }

    /// `BUFFER <slot> SIZE <expr>` — a single-line clause (plan-58-A §4.2). The
    /// `BUFFER` keyword has already been consumed.
    ///
    /// Nothing semantic is checked here: whether `<slot>` exists, is a `CBuffer`,
    /// is `OUT`, or is returned are all `check_buffer_slots` rules, because the
    /// parser cannot protect the `.mfp` package path and a second rule list there
    /// is drift bait (the same argument plan-50-A made).
    pub(super) fn parse_buffer_spec(&mut self) -> Option<BufferSpec> {
        let Some(slot) = self.consume_identifier("BUFFER requires an ABI slot name.") else {
            self.synchronize();
            return None;
        };
        if !self.match_identifier_ci("SIZE") {
            let token = self.peek().clone();
            self.report(
                "MFB_PARSE_UNEXPECTED_TOKEN",
                "BUFFER requires `SIZE <expr>` giving the slot's capacity in bytes.",
                &token,
            );
            self.synchronize();
            return None;
        }
        let size = self.parse_expression()?;
        self.consume_statement_end("Expected end of statement after BUFFER.");
        Some(BufferSpec { slot, size })
    }

    /// `BIND STATE <resource-slot> = <out-struct-slot>` — a single-line clause
    /// (unlike `BIND IN … END BIND`). `STATE` and `BIND` are already consumed.
    pub(super) fn parse_bind_state(&mut self) -> Option<BindState> {
        let resource_slot =
            self.consume_identifier("BIND STATE requires the resource slot name.")?;
        if !self.consume_kind(
            TokenKind::Equal,
            "BIND STATE requires `= <out-struct-slot>`.",
        ) {
            self.synchronize();
            return None;
        }
        let struct_slot =
            self.consume_identifier("BIND STATE requires an OUT struct slot name.")?;
        self.consume_statement_end("Expected end of statement after BIND STATE.");
        Some(BindState {
            resource_slot,
            struct_slot,
        })
    }

    /// `BIND IN <slot>` / `<field> = <expr>`… / `END BIND` (plan-50-E).
    ///
    /// Writes named struct fields before the call. Every field the block does not
    /// name is zero, so the caller supplies only the real inputs — no dummy record
    /// stuffed with values the C library immediately overwrites. The `BIND`
    /// identifier has already been consumed.
    pub(super) fn parse_bind_in(&mut self) -> Option<BindIn> {
        let line = self.previous().line;
        // `IN` is a keyword (FOR EACH x IN xs), not an identifier.
        if !self.match_keyword(Keyword::In) {
            let token = self.peek().clone();
            self.report(
                "MFB_PARSE_UNEXPECTED_TOKEN",
                "BIND requires a direction: `BIND IN <slot>`.",
                &token,
            );
            self.synchronize();
            return None;
        }
        let slot = self.consume_identifier("BIND IN requires an ABI slot name.")?;
        self.consume_statement_end("Expected end of statement after BIND IN <slot>.");
        self.skip_separators();

        let mut fields = Vec::new();
        while !self.is_at_end() {
            if self.check_keyword(Keyword::End) {
                self.advance(); // END
                if !self.match_identifier_ci("BIND") {
                    let token = self.peek().clone();
                    self.report(
                        "MFB_PARSE_UNEXPECTED_TOKEN",
                        "END must name the block kind it closes (END BIND).",
                        &token,
                    );
                    self.synchronize();
                    return None;
                }
                self.consume_statement_end("Expected end of statement after END BIND.");
                return Some(BindIn { slot, fields, line });
            }
            let field_line = self.peek().line;
            let Some(field) = self.consume_identifier("Expected a struct field name.") else {
                self.synchronize();
                self.skip_separators();
                continue;
            };
            if !self.consume_kind(TokenKind::Equal, "BIND IN field requires `= <value>`.") {
                self.synchronize();
                self.skip_separators();
                continue;
            }
            let Some(value) = self.parse_expression() else {
                self.synchronize();
                self.skip_separators();
                continue;
            };
            self.consume_statement_end("Expected end of statement after a BIND IN field.");
            self.skip_separators();
            fields.push(BindInField {
                name: field,
                value,
                line: field_line,
            });
        }
        let token = self.peek().clone();
        self.report(
            "MFB_PARSE_UNTERMINATED_BLOCK",
            "BIND block reached end-of-file before its END BIND statement.",
            &token,
        );
        None
    }

    /// Parse a `FREE <slot> SYMBOL "…" ABI (ptr CPtr) AS <ctype> END FREE` block.
    /// The opening `FREE` keyword has already been consumed.
    pub(super) fn parse_free_block(&mut self) -> Option<FreeSpec> {
        let line = self.previous().line;
        let slot = self.parse_abi_slot_name()?;
        self.consume_statement_end("Expected end of statement after FREE <slot>.");
        self.skip_separators();

        let mut seen: Vec<&'static str> = Vec::new();
        let mut symbol: Option<String> = None;
        let mut param: Option<(String, String)> = None;
        let mut return_ctype: Option<String> = None;

        while !self.is_at_end() {
            if self.check_keyword(Keyword::End) {
                self.advance(); // END
                if !self.match_identifier_ci("FREE") {
                    let token = self.peek().clone();
                    self.report(
                        "MFB_PARSE_UNEXPECTED_TOKEN",
                        "END must name the block kind it closes (END FREE).",
                        &token,
                    );
                    self.synchronize();
                    return None;
                }
                self.consume_statement_end("Expected end of statement after END FREE.");
                break;
            }
            if self.match_identifier_ci("SYMBOL") {
                if self.first_clause(&mut seen, "FREE block", "SYMBOL", PARSE_RULE) {
                    symbol =
                        self.parse_string_literal("SYMBOL requires a native symbol name string.");
                    self.consume_statement_end("Expected end of statement after SYMBOL.");
                } else {
                    self.synchronize();
                }
                self.skip_separators();
                continue;
            }
            if self.match_identifier_ci("ABI") {
                if !self.first_clause(&mut seen, "FREE block", "ABI", PARSE_RULE) {
                    self.synchronize();
                    self.skip_separators();
                    continue;
                }
                if !self.consume_kind(
                    TokenKind::LParen,
                    "FREE ABI requires a `(` to open its slot.",
                ) {
                    self.synchronize();
                    return None;
                }
                let param_name = self.parse_abi_slot_name()?;
                let param_ctype = self.parse_c_type_name()?;
                if !self.consume_kind(TokenKind::RParen, "FREE ABI slot must close with `)`.") {
                    self.synchronize();
                    return None;
                }
                if !self.consume_keyword(
                    Keyword::As,
                    "FREE ABI requires `AS <ctype>` for the deallocator return.",
                ) {
                    self.synchronize();
                    return None;
                }
                return_ctype = self.parse_c_type_name();
                param = Some((param_name, param_ctype));
                self.consume_statement_end("Expected end of statement after FREE ABI.");
                self.skip_separators();
                continue;
            }
            let token = self.peek().clone();
            self.report(
                "MFB_PARSE_UNEXPECTED_STATEMENT",
                "A FREE block may only contain SYMBOL and ABI clauses.",
                &token,
            );
            self.synchronize();
            self.skip_separators();
        }

        // A FREE block that reaches `END FREE` without a SYMBOL and an ABI
        // clause must not be silently dropped (that would leave `free: None`,
        // indistinguishable from "no FREE declared", so the deallocator vanishes
        // and every call leaks its native return buffer). Diagnose it as a
        // malformed FREE block, matching the missing-SYMBOL/ABI diagnostics the
        // sibling link-FUNC path emits.
        if symbol.is_none() || param.is_none() || return_ctype.is_none() {
            let token = self.previous().clone();
            self.report(
                "NATIVE_FREE_INVALID",
                "A FREE block must declare both a SYMBOL and an ABI clause.",
                &token,
            );
            return None;
        }
        let symbol = symbol?;
        let (param_name, param_ctype) = param?;
        let return_ctype = return_ctype?;
        Some(FreeSpec {
            slot,
            symbol,
            param_name,
            param_ctype,
            return_ctype,
            line,
        })
    }

    pub(super) fn parse_abi_spec(&mut self) -> Option<AbiSpec> {
        let line = self.previous().line;
        if !self.consume_kind(
            TokenKind::LParen,
            "ABI requires a `(` to open its slot list.",
        ) {
            self.synchronize();
            return None;
        }
        let mut slots = Vec::new();
        if !self.check_kind(&TokenKind::RParen) {
            loop {
                let slot_line = self.peek().line;
                let name = self.parse_abi_slot_name()?;
                // plan-50-E: INOUT and an explicit IN join OUT. INOUT is matched
                // first: it shares a prefix with IN, so the order is load-bearing.
                // IN is optional — an unmarked slot is an input — but a struct slot
                // reads better spelled out next to its INOUT sibling.
                let direction = if self.match_identifier_ci("INOUT") {
                    crate::ir::AbiDirection::InOut
                } else if self.match_identifier_ci("OUT") {
                    crate::ir::AbiDirection::Out
                } else {
                    // `IN` is a keyword (FOR EACH x IN xs), not an identifier.
                    self.match_keyword(Keyword::In);
                    crate::ir::AbiDirection::In
                };
                let ctype = self.parse_c_type_name()?;
                slots.push(AbiSlot {
                    name,
                    ctype,
                    direction,
                    line: slot_line,
                });
                if !self.match_kind(TokenKind::Comma) {
                    break;
                }
                // bug-821: a trailing comma before the closer is allowed.
                if self.check_kind(&TokenKind::RParen) {
                    break;
                }
            }
        }
        if !self.consume_kind(TokenKind::RParen, "ABI slot list must close with `)`.") {
            self.synchronize();
            return None;
        }
        if !self.consume_keyword(
            Keyword::As,
            "ABI requires `AS <name> <ctype>` for the native return.",
        ) {
            self.synchronize();
            return None;
        }
        let return_name = self.parse_abi_slot_name()?;
        if self.is_statement_end() {
            // The one identifier is the C type (`AS CVoid`), not a name: the return
            // is `AS <name> <ctype>`, so the name is what is missing.
            let token = self.previous().clone();
            self.report(
                "MFB_PARSE_INVALID_IDENTIFIER",
                "The ABI native return must be `AS <name> <ctype>`: a name, then its C type (e.g. `AS r CVoid`).",
                &token,
            );
            return None;
        }
        let return_ctype = self.parse_c_type_name()?;
        Some(AbiSpec {
            slots,
            return_name,
            return_ctype,
            line,
        })
    }

    /// Parse an ABI slot name: an identifier, or the `return` keyword (the
    /// wrapper-result marker, 17_native-libraries.md).
    /// An ABI slot name is an ordinary identifier.
    ///
    /// plan-50-H deleted the `return` special case: the result is named by the
    /// `RETURN <expr>` clause, so `return` carries no meaning here and is simply
    /// a keyword the parser will not accept as a name.
    pub(super) fn parse_abi_slot_name(&mut self) -> Option<String> {
        self.consume_identifier("Expected an ABI slot name.")
    }

    pub(super) fn parse_c_type_name(&mut self) -> Option<String> {
        self.consume_identifier("Expected an ABI slot C type (e.g. CPtr, CString, CInt32).")
    }

    pub(super) fn parse_const_pin(&mut self) -> Option<ConstPin> {
        let line = self.peek().line;
        let Some(slot) = self.consume_identifier("CONST requires an ABI slot name.") else {
            self.synchronize();
            return None;
        };
        if !self.consume_kind(TokenKind::Equal, "CONST requires `= <value>`.") {
            self.synchronize();
            return None;
        }
        // plan-50-E/G: `SIZEOF <CStruct>` pins a struct's computed size. The C
        // library often validates it (libsndfile fails the call when `datasize`
        // is not sizeof(SF_FORMAT_INFO)), and the compiler already knows the
        // number — hardcoding it in every binding is the fragility
        // `compute_c_layout` exists to remove.
        if self.match_identifier_ci("SIZEOF") {
            let (line2, col) = (self.previous().line, self.previous().start);
            let name = self.consume_identifier("SIZEOF requires a CSTRUCT name.")?;
            return Some(ConstPin {
                slot,
                value: Expression::Unary {
                    operator: UnaryOp::SizeOf,
                    operand: Box::new(Expression::Identifier(name, Default::default())),
                    line: line2,
                    column: col,
                },
                line,
            });
        }
        let value = self.parse_expression()?;
        Some(ConstPin { slot, value, line })
    }

    pub(super) fn parse_string_literal(&mut self, detail: &str) -> Option<String> {
        match self.peek().kind.clone() {
            TokenKind::String(value) => {
                self.advance();
                Some(value)
            }
            _ => {
                let token = self.peek().clone();
                self.report("MFB_PARSE_UNEXPECTED_TOKEN", detail, &token);
                None
            }
        }
    }

    /// Parse an optional `STATE T` clause that follows a `RES` type. `STATE` is a
    /// contextual keyword (so `state` remains usable as an identifier).
    pub(super) fn parse_optional_state(&mut self) -> Option<String> {
        if self.check_identifier_ci("STATE") {
            self.advance();
            self.parse_type_name()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    fn parse(src: &str) -> Result<crate::ast::AstFile, ()> {
        crate::ast::parse_source(Path::new("main.mfb"), "main.mfb", src)
    }

    /// Wrap `body` (native-FUNC clause lines) in a `LINK … FUNC … END LINK`.
    fn link_fn(body: &str) -> String {
        format!("LINK \"x\" AS l\n  FUNC f() AS Integer\n{body}  END FUNC\nEND LINK\n")
    }

    // ---- parse_cstruct error arms (each also drives the LINK-block CSTRUCT
    // else-synchronize branch when parse_cstruct returns None) ----

    #[test]
    fn cstruct_end_must_name_cstruct() {
        // END not naming CSTRUCT (109-116).
        assert!(parse("LINK \"x\" AS l\n  CSTRUCT Foo AS Rec\n  END BADNAME\nEND LINK\n").is_err());
    }

    #[test]
    fn cstruct_field_missing_name() {
        // A field line starting with a non-identifier (128-130).
        assert!(parse(
            "LINK \"x\" AS l\n  CSTRUCT Foo AS Rec\n    123 CInt32\n  END CSTRUCT\nEND LINK\n"
        )
        .is_err());
    }

    #[test]
    fn cstruct_field_missing_ctype() {
        // A field name with no valid C type after it (133-135).
        assert!(parse(
            "LINK \"x\" AS l\n  CSTRUCT Foo AS Rec\n    field 123\n  END CSTRUCT\nEND LINK\n"
        )
        .is_err());
    }

    #[test]
    fn cstruct_unterminated() {
        // EOF before END CSTRUCT (145-151).
        assert!(parse("LINK \"x\" AS l\n  CSTRUCT Foo AS Rec\n").is_err());
    }

    // ---- native-FUNC clause error arms ----

    #[test]
    fn duplicate_bind_state_is_rejected() {
        // Two BIND STATE clauses trip the "at most one" arm (287-291).
        assert!(parse(&link_fn("    BIND STATE r = s\n    BIND STATE r = t\n")).is_err());
    }

    #[test]
    fn buffer_missing_slot_name() {
        // BUFFER with no slot name (375-376).
        assert!(parse(&link_fn("    BUFFER\n")).is_err());
    }

    #[test]
    fn buffer_missing_size() {
        // BUFFER slot with no SIZE (379-386).
        assert!(parse(&link_fn("    BUFFER out\n")).is_err());
    }

    #[test]
    fn bind_state_missing_equals() {
        // BIND STATE resource-slot with no `=` (402-403).
        assert!(parse(&link_fn("    BIND STATE r x\n")).is_err());
    }

    #[test]
    fn bind_missing_direction() {
        // BIND without STATE or IN takes parse_bind_in, which rejects a missing
        // `IN` keyword (424-431).
        assert!(parse(&link_fn("    BIND OUT slot\n")).is_err());
    }

    #[test]
    fn bind_in_end_must_name_bind() {
        // A BIND IN block closed with `END WRONG` (442-449).
        assert!(parse(&link_fn("    BIND IN slot\n    END WRONG\n")).is_err());
    }

    #[test]
    fn bind_in_field_missing_name() {
        // A BIND IN field line starting with a non-identifier (456-458).
        assert!(parse(&link_fn("    BIND IN slot\n      123 = 1\n    END BIND\n")).is_err());
    }

    #[test]
    fn bind_in_field_missing_equals() {
        // A BIND IN field with no `=` (461-463).
        assert!(parse(&link_fn("    BIND IN slot\n      fld 1\n    END BIND\n")).is_err());
    }

    #[test]
    fn bind_in_field_missing_value() {
        // A BIND IN field whose value fails to parse (466-468).
        assert!(parse(&link_fn("    BIND IN slot\n      fld =\n    END BIND\n")).is_err());
    }

    #[test]
    fn bind_in_unterminated() {
        // A BIND IN block that reaches EOF before END BIND (478-484): the block
        // must be the last thing in the file so no outer END is mistaken for it.
        assert!(parse("LINK \"x\" AS l\n  FUNC f() AS Integer\n    BIND IN slot\n").is_err());
    }

    // ---- parse_const_pin SIZEOF (a successful parse) ----

    #[test]
    fn const_pin_sizeof() {
        // `CONST slot = SIZEOF <CStruct>` builds a SIZEOF unary pin (677-688).
        let src = "LINK \"x\" AS l\n  CSTRUCT Foo AS Rec\n    a CInt32\n  END CSTRUCT\n  FUNC f() AS Integer\n    SYMBOL \"s\"\n    CONST datasize = SIZEOF Foo\n    ABI (datasize CInt32) AS r CInt32\n  END FUNC\nEND LINK\n";
        let file = crate::testutil::parse_file(src);
        let json = crate::ast::AstProject {
            name: "t".to_string(),
            files: vec![file],
        }
        .to_json();
        assert!(json.contains("SIZEOF"), "expected a SIZEOF pin in: {json}");
    }
}
