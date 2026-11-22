use super::*;

impl<'a> FileParser<'a> {
    pub(super) fn parse_top_level_binding(
        &mut self,
        visibility: Visibility,
    ) -> Option<TopLevelBinding> {
        let keyword = self.advance().clone();
        let mutable = matches!(keyword.kind, TokenKind::Keyword(Keyword::Mut));
        let resource = matches!(keyword.kind, TokenKind::Keyword(Keyword::Res));
        let Some(name) = self.consume_identifier("Binding name must be an identifier.") else {
            self.synchronize();
            return None;
        };
        let type_name = if self.match_keyword(Keyword::As) {
            self.parse_type_name()
        } else {
            None
        };
        // A `STATE` clause is parsed on every binding; one placed on a `LET`/`MUT`
        // is refused by `TYPE_STATE_REQUIRES_RESOURCE` (bug-1032), not by the parser.
        let state_type = self.parse_optional_state();
        let value = if self.match_kind(TokenKind::Equal) {
            self.parse_expression()
        } else {
            None
        };
        self.consume_statement_end("Expected end of statement after binding.");
        Some(TopLevelBinding {
            visibility,
            mutable,
            resource,
            state_type,
            name,
            type_name,
            value,
            line: keyword.line,
        })
    }

    pub(super) fn parse_function(&mut self) -> Option<Function> {
        let isolated = self.match_keyword(Keyword::Isolated);
        let kind_token = self.advance().clone();
        // Anything that is not FUNC is rejected outright (bug-292). This used to
        // default to a FUNC, so any garbage token in this position was silently
        // treated as a function header —
        // `PUBLIC ISOLATED BOGUS name(...)` compiled and linked as if it read
        // FUNC. Only `check_top_level_item_start` guarded the visibility-less
        // spelling, so the misparse was reachable exactly through a visibility or
        // ISOLATED prefix.
        if !matches!(kind_token.kind, TokenKind::Keyword(Keyword::Func)) {
            self.report(
                "MFB_PARSE_UNEXPECTED_TOKEN",
                "A function declaration must begin with FUNC.",
                &kind_token,
            );
            self.synchronize();
            return None;
        }

        let Some(name) = self.consume_identifier("Function name must be an identifier.") else {
            self.synchronize();
            return None;
        };
        let template_params = self.parse_template_params();

        let params = if self.match_kind(TokenKind::LParen) {
            let params = self.parse_params();
            if !self.consume_kind(
                TokenKind::RParen,
                "Function declarations must close the parameter list.",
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
            let return_state_type = if return_resource {
                self.parse_optional_state()
            } else {
                None
            };
            (return_type, return_resource, return_state_type)
        } else {
            (None, false, None)
        };

        self.consume_statement_end("Expected end of function header.");
        self.skip_separators();

        let mut body = Vec::new();
        let mut trap = None;
        self.open_block(Closer::Func, &kind_token);
        while !self.is_at_end() {
            if self.check_keyword(Keyword::Trap) {
                if trap.is_some() {
                    let token = self.peek().clone();
                    self.report(
                        "MFB_PARSE_UNEXPECTED_STATEMENT",
                        "Each function may declare at most one TRAP.",
                        &token,
                    );
                    self.parse_trap();
                } else {
                    trap = self.parse_trap();
                }
                self.skip_separators();
                continue;
            }
            // A declaration start no function can contain: this function is missing its
            // `END FUNC`. Reported once, at the function's header, and left for the
            // top level to parse the declaration.
            if self.at_declaration_start() {
                self.open_blocks.pop();
                self.report(
                    "MFB_PARSE_UNTERMINATED_BLOCK",
                    "Function block is missing its END FUNC before the next declaration.",
                    &kind_token,
                );
                return None;
            }
            // The function's own `END FUNC`, or a bare `END` that ends the body: that is this
            // function's own END written without its `FUNC`, reported once. Any other END
            // met here closes no open block and is reported by the statement parser
            // without ending the function.
            let closes = if self.is_end_block(Keyword::Func) {
                self.advance();
                self.advance();
                true
            } else if self.at_bare_end_of_function() {
                let token = self.advance().clone();
                self.report(
                    "MFB_PARSE_UNEXPECTED_TOKEN",
                    "END must name the block kind it closes.",
                    &token,
                );
                true
            } else {
                false
            };
            if closes {
                self.open_blocks.pop();
                self.consume_statement_end("Expected end of statement after END.");
                return Some(Function {
                    visibility: Visibility::Private,
                    isolated,
                    name,
                    template_params,
                    params,
                    return_type,
                    return_resource,
                    return_state_type,
                    body,
                    trap,
                    line: kind_token.line,
                });
            }

            if trap.is_some() && !self.check_keyword(Keyword::End) {
                let token = self.peek().clone();
                self.report(
                    "MFB_PARSE_UNEXPECTED_STATEMENT",
                    "TRAP must appear at the bottom of the function after normal flow.",
                    &token,
                );
            }

            let start = self.current;
            if let Some(statement) = self.parse_statement() {
                body.push(statement);
            } else {
                self.recover_failed_statement(start);
            }
            self.skip_separators();
        }

        self.open_blocks.pop();
        self.report(
            "MFB_PARSE_UNTERMINATED_BLOCK",
            "Function block reached end-of-file before its END statement.",
            &kind_token,
        );
        None
    }

    pub(super) fn parse_trap(&mut self) -> Option<Trap> {
        let token = self.advance().clone();
        // The `(ident)` binding is optional: a bare `TRAP` synthesizes a
        // reserved, non-collidable name so the caught error stays internally
        // bound (PROPAGATE and slot-keyed cleanup keep working) while the user
        // has no name for it.
        let name = if self.check_kind(&TokenKind::LParen) {
            self.advance();
            let Some(name) = self.consume_identifier("TRAP must bind an error identifier.") else {
                self.synchronize();
                return None;
            };
            if !self.consume_kind(TokenKind::RParen, "TRAP error binding must close with `)`.") {
                self.synchronize();
                return None;
            }
            name
        } else {
            synthetic_trap_binding(self.bare_trap_depth)
        };
        self.consume_statement_end("Expected end of statement after TRAP header.");
        self.skip_separators();

        // A function-level handler is a block like an inline one: its `END TRAP` pairs with
        // it, and one missing its END is reported at its header when the function's own
        // `END FUNC` (an enclosing closer) is met first (`block_pairing`).
        self.open_block(Closer::Trap, &token);
        let mut body = Vec::new();
        self.bare_trap_depth += usize::from(is_synthetic_trap_binding(&name));
        while !self.is_at_end() && !self.at_block_end() {
            let start = self.current;
            if let Some(statement) = self.parse_statement() {
                body.push(statement);
            } else {
                self.recover_failed_statement(start);
            }
            self.skip_separators();
        }
        self.bare_trap_depth -= usize::from(is_synthetic_trap_binding(&name));
        if self.close_block(Closer::Trap, "TRAP block must end with END TRAP.") {
            self.consume_end_block(Keyword::Trap, "TRAP block must end with END TRAP.");
        }
        Some(Trap {
            name,
            body,
            line: token.line,
        })
    }

    pub(super) fn parse_type_decl(&mut self) -> Option<TypeDecl> {
        let kind_token = self.advance().clone();
        let (kind, end_keyword) = match kind_token.kind {
            TokenKind::Keyword(Keyword::Type) => (TypeDeclKind::Type, Keyword::Type),
            TokenKind::Keyword(Keyword::Union) => (TypeDeclKind::Union, Keyword::Union),
            TokenKind::Keyword(Keyword::Enum) => (TypeDeclKind::Enum, Keyword::Enum),
            _ => unreachable!(),
        };
        let Some(name) = self.consume_identifier("Type declaration name must be an identifier.")
        else {
            self.synchronize();
            return None;
        };
        // bug-480 Phase 4b: inside a built-in package's injected companion the
        // DECLARED identity of a value type is package-qualified (`net.PingStatus`),
        // the same way a RESOURCE has been addressed since plan-97. The companion
        // still writes it bare, because the package's own members are local to it
        // and the governing rule says a local name carries no prefix; the prefix
        // is supplied here. User source is untouched -- a project's own
        // `TYPE Account` stays `Account`.
        let name = self.qualify_own_builtin_type(name);
        let template_params = if matches!(kind, TypeDeclKind::Enum) {
            Vec::new()
        } else {
            self.parse_template_params()
        };

        let includes =
            if matches!(kind, TypeDeclKind::Union) && self.check_identifier_ci("INCLUDES") {
                self.advance();
                self.parse_union_includes()
            } else {
                Vec::new()
            };

        self.consume_statement_end("Expected end of type declaration header.");
        self.skip_separators();

        let mut fields = Vec::new();
        let mut variants = Vec::new();
        let mut members = Vec::new();
        while !self.is_at_end() {
            if self.match_keyword(Keyword::End) {
                if !self
                    .consume_keyword(end_keyword, "END must name the type block kind it closes.")
                {
                    self.synchronize();
                    return None;
                }
                self.consume_statement_end("Expected end of statement after END.");
                return Some(TypeDecl {
                    kind,
                    visibility: Visibility::Private,
                    name,
                    template_params,
                    fields,
                    includes,
                    variants,
                    members,
                    line: kind_token.line,
                });
            }

            match kind {
                TypeDeclKind::Type => {
                    if let Some(field) = self.parse_type_field() {
                        fields.push(field);
                    } else {
                        self.synchronize();
                    }
                }
                TypeDeclKind::Union => {
                    if let Some(variant) = self.parse_union_variant() {
                        variants.push(variant);
                    } else {
                        self.synchronize();
                    }
                }
                TypeDeclKind::Enum => {
                    let parsed = self.parse_enum_members();
                    if parsed.is_empty() {
                        self.synchronize();
                    }
                    members.extend(parsed);
                }
            }
            self.skip_separators();
        }

        self.report(
            "MFB_PARSE_UNTERMINATED_BLOCK",
            "Type block reached end-of-file before its END statement.",
            &kind_token,
        );
        None
    }

    pub(super) fn parse_union_includes(&mut self) -> Vec<String> {
        let mut includes = Vec::new();
        self.type_list_depth += 1;
        loop {
            // An included union may be a template instantiation
            // (`INCLUDES Opt OF T`), so it is read by the one type grammar, as a
            // union member is (bug-680).
            if let Some(name) = self.parse_type_name() {
                includes.push(name);
            }
            if !self.match_kind(TokenKind::Comma) {
                break;
            }
        }
        self.type_list_depth -= 1;
        includes
    }

    /// A declaration's template parameters: `OF T`, or a parenthesized list
    /// `OF (A, B)` (bug-833, the same spelling every use of the template takes).
    pub(super) fn parse_template_params(&mut self) -> Vec<String> {
        if !self.check_identifier_ci("OF") {
            return Vec::new();
        }
        self.advance();
        if !self.match_kind(TokenKind::LParen) {
            let Some(name) = self.consume_identifier("Expected template parameter name after OF.")
            else {
                self.synchronize();
                return Vec::new();
            };
            if self.check_kind(&TokenKind::Comma) {
                let token = self.peek().clone();
                let mut names = vec![name];
                while self.match_kind(TokenKind::Comma) {
                    let Some(next) = self.consume_identifier("Expected template parameter name.")
                    else {
                        break;
                    };
                    names.push(next);
                }
                self.report(
                    "MFB_PARSE_UNEXPECTED_TOKEN",
                    &format!(
                        "A template with more than one type parameter takes a parenthesized list: write `OF ({})`.",
                        names.join(", ")
                    ),
                    &token,
                );
                return names;
            }
            return vec![name];
        }
        let mut params = Vec::new();
        loop {
            if let Some(name) = self.consume_identifier("Expected a template parameter name.") {
                params.push(name);
            } else {
                self.synchronize();
                return params;
            }
            if !self.match_kind(TokenKind::Comma) {
                break;
            }
        }
        if !self.consume_kind(
            TokenKind::RParen,
            "Expected `)` after the template parameter names.",
        ) {
            self.synchronize();
        }
        params
    }

    pub(super) fn parse_type_field(&mut self) -> Option<TypeField> {
        let line = self.peek().line;
        let visibility = self.parse_visibility();
        let name = self.consume_identifier("Field name must be an identifier.")?;
        if !self.consume_keyword(Keyword::As, "Field declarations must include an `AS` type.") {
            return None;
        }
        // plan-114-D: a field type may carry the `RES` ownership marker
        // (`handle AS RES fs::File`, §15.6). The slot holds a copy of the one
        // handle pointer, exactly as a collection element's does, and it is
        // governed by the same two marker rules in `ir::verify`
        // (`TYPE_RESOURCE_REQUIRES_RES` / `TYPE_RES_REQUIRES_RESOURCE`).
        //
        // Same shape as the `List OF RES …` element arm (`expr.rs:775`): match the
        // marker, parse the type, then fold an optional ` STATE T` clause into the
        // type string. The marker is a prefix on the rendered type so that
        // `ParameterType::parse` yields `Res(inner)` — the one type grammar stays
        // the only parser of it.
        let field_res = self.match_keyword(Keyword::Res);
        let type_name = self.parse_type_name()?;
        let type_name = self.parse_optional_field_state(type_name, field_res)?;
        let type_name = if field_res {
            format!("RES {type_name}")
        } else {
            type_name
        };
        self.consume_statement_end("Expected end of statement after field declaration.");
        Some(TypeField {
            visibility,
            name,
            type_name,
            line,
        })
    }

    /// A record field's optional ` STATE T` clause (plan-114-D/E).
    ///
    /// Accepted on a **`RES`** field — `handle AS RES fs::File STATE Cursor` —
    /// and folded into the field's own type string, exactly as a collection
    /// element's clause is (`parse_optional_element_state`). The `STATE` rides
    /// the field, not the binding, so an extracted handle types `.state`.
    ///
    /// Rejected on a **non-`RES`** field, permanently: `STATE` rides a resource,
    /// so a data field cannot carry one. Same rule the collection element takes.
    fn parse_optional_field_state(&mut self, field: String, field_res: bool) -> Option<String> {
        if !self.check_identifier_ci("STATE") {
            return Some(field);
        }
        if !field_res {
            let token = self.peek().clone();
            self.report(
                "MFB_PARSE_UNEXPECTED_TOKEN",
                "A `STATE` clause requires a `RES` record field; a non-resource \
                 field cannot carry state.",
                &token,
            );
            return None;
        }
        let state = self.parse_optional_state()?;
        Some(format!("{field} STATE {state}"))
    }

    pub(super) fn parse_union_variant(&mut self) -> Option<UnionVariant> {
        let line = self.peek().line;
        // A union variant NAMES another declared type, possibly a template
        // instantiation (`Some OF T`, `Box OF Integer`), so it is read by the one
        // type grammar every other type position uses (bug-680). The head of the
        // path is normalized there like any other type reference: a qualified
        // spelling maps to the declared id, and inside a built-in companion a
        // bare sibling (`JsonBool` within `json`) picks up its package (bug-480
        // Phase 4b). Whether the named type may be a union member at all is the
        // verifier's call (`TYPE_UNION_MEMBER_REQUIRES_TYPE`), not the grammar's.
        let name = self.parse_type_name()?;
        self.consume_statement_end("Expected end of statement after union member type.");
        Some(UnionVariant { name, line })
    }

    pub(super) fn parse_enum_members(&mut self) -> Vec<EnumMember> {
        let mut members = Vec::new();
        loop {
            let line = self.peek().line;
            let Some(name) = self.consume_identifier("Enum member name must be an identifier.")
            else {
                break;
            };
            members.push(EnumMember { name, line });
            if !self.match_kind(TokenKind::Comma) {
                break;
            }
        }
        self.consume_statement_end("Expected end of statement after enum member declaration.");
        members
    }

    pub(super) fn parse_params(&mut self) -> Vec<Param> {
        self.type_list_depth += 1;
        let params = self.parse_params_list();
        self.type_list_depth -= 1;
        params
    }

    fn parse_params_list(&mut self) -> Vec<Param> {
        let mut params = Vec::new();
        if self.check_kind(&TokenKind::RParen) {
            return params;
        }

        loop {
            let line = self.peek().line;
            // bug-976: a parameter is a resource because its TYPE is one, so there is
            // no `RES` keyword on a parameter. Reject it where it is written and keep
            // parsing the parameter, so one stray keyword reports once rather than
            // cascading through the rest of the declaration.
            let res_keyword = self
                .check_keyword(Keyword::Res)
                .then(|| self.advance().clone());
            let Some(name) = self.consume_identifier("Parameter name must be an identifier.")
            else {
                self.synchronize();
                return params;
            };
            let type_name = if self.match_keyword(Keyword::As) {
                self.parse_type_name()
            } else {
                None
            };
            if let Some(keyword) = res_keyword {
                let detail = match &type_name {
                    Some(type_name) => {
                        let shown = type_name.replace('.', "::");
                        format!(
                            "Remove `RES` from parameter `{name}`: its type `{shown}` already makes it a resource. Write `{name} AS {shown}`."
                        )
                    }
                    None => format!(
                        "Remove `RES` from parameter `{name}`: a parameter is a resource because its type is one."
                    ),
                };
                self.report("MFB_PARSE_PARAMETER_RES", &detail, &keyword);
            }
            // bug-976: `STATE` may follow any parameter type. Whether the type is a
            // resource (a user `RESOURCE`, a resource union, an imported resource) is
            // not knowable from the spelling, so it is decided after the parse
            // (`hir::ResourceTypes`), exactly as a `RES`-spelled parameter's was.
            let state_type = self.parse_optional_state();
            let default_start = self.current + 1;
            let default = if self.match_kind(TokenKind::Equal) {
                self.parse_expression()
            } else {
                None
            };
            let default_source = default
                .as_ref()
                .and_then(|_| self.source_text_since(default_start));
            params.push(Param {
                name,
                type_name,
                state_type,
                default,
                default_source,
                line,
            });
            if !self.match_kind(TokenKind::Comma) {
                break;
            }
            // bug-821: a trailing comma before the closer is allowed.
            if self.check_kind(&TokenKind::RParen) {
                break;
            }
        }

        params
    }

    pub(super) fn parse_visibility(&mut self) -> Option<Visibility> {
        if self.match_keyword(Keyword::Private) {
            Some(Visibility::Private)
        } else if self.match_keyword(Keyword::Public) {
            Some(Visibility::Public)
        } else if self.match_keyword(Keyword::Export) {
            Some(Visibility::Export)
        } else {
            None
        }
    }

    pub(super) fn check_top_level_item_start(&self) -> bool {
        self.check_keyword(Keyword::Func)
            || (self.check_keyword(Keyword::Isolated)
                && self
                    .tokens
                    .get(self.current + 1)
                    .is_some_and(|token| matches!(token.kind, TokenKind::Keyword(Keyword::Func))))
            || (self.check_visibility()
                && self.tokens.get(self.current + 1).is_some_and(|token| {
                    matches!(
                        token.kind,
                        TokenKind::Keyword(Keyword::Func) | TokenKind::Keyword(Keyword::Isolated)
                    )
                }))
    }

    pub(super) fn check_top_level_type_start(&self) -> bool {
        self.check_keyword(Keyword::Type)
            || self.check_keyword(Keyword::Union)
            || self.check_keyword(Keyword::Enum)
            || (self.check_visibility()
                && self.tokens.get(self.current + 1).is_some_and(|token| {
                    matches!(
                        token.kind,
                        TokenKind::Keyword(Keyword::Type)
                            | TokenKind::Keyword(Keyword::Union)
                            | TokenKind::Keyword(Keyword::Enum)
                    )
                }))
    }

    pub(super) fn check_top_level_binding_start(&self) -> bool {
        self.check_keyword(Keyword::Let)
            || self.check_keyword(Keyword::Mut)
            || self.check_keyword(Keyword::Res)
            || (self.check_visibility()
                && self.tokens.get(self.current + 1).is_some_and(|token| {
                    matches!(
                        token.kind,
                        TokenKind::Keyword(Keyword::Let)
                            | TokenKind::Keyword(Keyword::Mut)
                            | TokenKind::Keyword(Keyword::Res)
                    )
                }))
    }

    pub(super) fn check_top_level_resource_start(&self) -> bool {
        self.check_identifier_ci("RESOURCE")
            || (self.check_visibility()
                && self.peek_next().is_some_and(|token| {
                    matches!(&token.kind, TokenKind::Identifier(value) if value.eq_ignore_ascii_case("RESOURCE"))
                }))
    }

    pub(super) fn check_top_level_link_start(&self) -> bool {
        self.check_identifier_ci("LINK")
    }

    /// Detect a function-alias item: `[vis] FUNC name AS qualified::func`. The
    /// `::`-qualified target distinguishes the alias (17_native-libraries.md)
    /// from an ordinary function declaration with a body.
    pub(super) fn check_top_level_func_alias(&self) -> bool {
        let mut index = self.current;
        if matches!(
            self.tokens.get(index).map(|token| &token.kind),
            Some(TokenKind::Keyword(
                Keyword::Private | Keyword::Public | Keyword::Export
            ))
        ) {
            index += 1;
        }
        if !matches!(
            self.tokens.get(index).map(|token| &token.kind),
            Some(TokenKind::Keyword(Keyword::Func))
        ) {
            return false;
        }
        index += 1;
        if !matches!(
            self.tokens.get(index).map(|token| &token.kind),
            Some(TokenKind::Identifier(_))
        ) {
            return false;
        }
        index += 1;
        if !matches!(
            self.tokens.get(index).map(|token| &token.kind),
            Some(TokenKind::Keyword(Keyword::As))
        ) {
            return false;
        }
        index += 1;
        let Some(TokenKind::Identifier(target_package)) =
            self.tokens.get(index).map(|token| &token.kind)
        else {
            return false;
        };
        index += 1;
        if !matches!(
            self.tokens.get(index).map(|token| &token.kind),
            Some(TokenKind::DoubleColon)
        ) {
            return false;
        }
        // bug-480: `FUNC name AS pkg::X` is ambiguous. It is a func ALIAS when
        // `pkg::X` names a function, and an ordinary PARAMETERLESS function whose
        // RETURN TYPE is qualified when it names a type — the two spellings are
        // identical up to this point, and committing to the alias reading turned
        // `FUNC bad AS term::TermColor` into an alias declaration, leaving its body
        // as top-level garbage (two MFB_PARSE_UNEXPECTED_STATEMENT errors and no
        // function at all).
        //
        // The spec settles which reading wins: a function alias exists ONLY as a
        // transparent re-export of a native `LINK` function, and the resolver
        // requires the target to resolve to a LINK signature
        // (13_modules-and-packages.md §"function alias", 17_native-libraries.md).
        // A built-in TYPE is therefore never a valid alias target, so recognizing
        // one here decides the parse with no lookahead into the body.
        //
        // Latent until now only because nothing in the tree had written a
        // qualified return type on a parameterless FUNC; the parenthesized form
        // (`FUNC name() AS pkg::X`) never matched this pattern and always parsed.
        let Some(TokenKind::Identifier(target_member)) =
            self.tokens.get(index + 1).map(|token| &token.kind)
        else {
            return true;
        };
        let qualified = format!("{target_package}.{target_member}");
        !crate::codegen::builtins::is_qualified_builtin_resource(&qualified)
            && crate::codegen::builtins::qualified_builtin_type(&qualified).is_none()
    }

    pub(super) fn parse_top_level_resource(&mut self) -> Option<ResourceDecl> {
        let visibility = self.parse_visibility().unwrap_or(Visibility::Public);
        let keyword = self.advance().clone(); // the `RESOURCE` contextual keyword
        let Some(name) = self.consume_identifier("Resource name must be an identifier.") else {
            self.synchronize();
            return None;
        };
        if !self.consume_contextual(
            "CLOSE",
            "RESOURCE declaration requires `CLOSE BY <closeFn>`.",
        ) {
            self.synchronize();
            return None;
        }
        if !self.consume_contextual("BY", "RESOURCE `CLOSE` must be followed by `BY`.") {
            self.synchronize();
            return None;
        }
        let Some(close_fn) = self.parse_qualified_name("Expected a close op after `CLOSE BY`.")
        else {
            self.synchronize();
            return None;
        };
        let thread_sendable = self.match_identifier_ci("THREAD_SENDABLE");
        self.consume_statement_end("Expected end of statement after RESOURCE declaration.");
        Some(ResourceDecl {
            visibility,
            name,
            close_fn,
            thread_sendable,
            line: keyword.line,
        })
    }

    pub(super) fn parse_top_level_func_alias(&mut self) -> Option<FuncAlias> {
        let visibility = self.parse_visibility().unwrap_or(Visibility::Public);
        let func_token = self.advance().clone(); // FUNC
        let Some(name) = self.consume_identifier("Function alias name must be an identifier.")
        else {
            self.synchronize();
            return None;
        };
        if !self.consume_keyword(Keyword::As, "Function alias requires `AS qualified::func`.") {
            self.synchronize();
            return None;
        }
        let Some(target) = self.parse_qualified_name("Expected `qualified::func` after `AS`.")
        else {
            self.synchronize();
            return None;
        };
        self.consume_statement_end("Expected end of statement after function alias.");
        Some(FuncAlias {
            visibility,
            name,
            target,
            line: func_token.line,
        })
    }
}
