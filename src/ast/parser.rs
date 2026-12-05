use super::*;

pub(super) struct ParsedFile {
    pub(super) imports: Vec<Import>,
    pub(super) items: Vec<Item>,
}

/// Reserved error binding synthesized for a bare `TRAP` (one written without the
/// `(ident)` binding, in either the function-level or inline postfix position).
/// The `#` prefix is the internal-sentinel convention: the lexer can never emit
/// it in a user identifier, so this name cannot collide with a real one. The
/// caught `Error` stays internally bound to this name, so `PROPAGATE` and the
/// slot-keyed scope-drop cleanup work identically to a named-but-unused
/// `TRAP(e)`; the user simply has no name for it.
const SYNTHETIC_TRAP_BINDING: &str = "#err";

/// The synthesized error binding of a bare `TRAP` written inside `enclosing` other BARE
/// handlers (function-level or inline). A handler's error binding is a local of the
/// handler's own scope, and a nested handler is inside the scope of every handler around
/// it, so a bare handler needs a name no enclosing handler uses. A NAMED enclosing handler
/// cannot collide (its name is the user's, and `#` cannot start one), so only enclosing
/// bare handlers count. The outermost bare handler keeps [`SYNTHETIC_TRAP_BINDING`]
/// itself; each bare handler inside it appends the number of bare handlers around it, so
/// handlers that are not nested (siblings) share a name exactly as before.
pub(super) fn synthetic_trap_binding(enclosing: usize) -> String {
    if enclosing == 0 {
        SYNTHETIC_TRAP_BINDING.to_string()
    } else {
        format!("{SYNTHETIC_TRAP_BINDING}{enclosing}")
    }
}

/// Whether `name` is a bare `TRAP`'s synthesized binding at any bare-nesting depth
/// ([`synthetic_trap_binding`]). The `#` prefix is lexically impossible in a user
/// identifier, so the prefix test cannot match a name the user wrote.
pub fn is_synthetic_trap_binding(name: &str) -> bool {
    name.starts_with(SYNTHETIC_TRAP_BINDING)
}

/// Collect `binding -> package` for every `IMPORT` in a token stream (bug-480).
///
/// A pre-scan rather than a fold over the parsed `Import`s: the qualifier on a
/// package-qualified name is normalized while the *body* is parsed, and the
/// grammar does not require every `IMPORT` to precede the first item, so the
/// bindings have to be known before parsing starts. `IMPORT p` binds `p` to
/// itself; `IMPORT p AS b` binds `b`. A malformed import contributes nothing —
/// the parser proper reports it.
/// The built-in package a compiler-injected file belongs to, recovered from the
/// synthetic path label `Registry::synthetic_files` stamps on it
/// (`<builtin-net>` -> `net`). `None` for ordinary user source.
///
/// bug-480 Phase 4b: a package's OWN value types are declared locally, so its
/// injected companion writes them bare (`EXPORT ENUM PingStatus`, `AS Url`) —
/// the governing rule says a local name needs no prefix, and hand-qualifying
/// every reference inside `builtins/<pkg>.mfb` would contradict it. But the
/// DECLARED name has to carry its package once the namespace is package-scoped,
/// or `http.Stream` and `process.Stream` collide again. Knowing the owning
/// package here lets the parser qualify both the declaration and the
/// package-internal references, so the injected source stays written the way
/// the rule says it should be.
pub(super) fn builtin_package_of(path: &Path) -> Option<String> {
    let label = path.to_str()?;
    let inner = label.strip_prefix("<builtin-")?.strip_suffix('>')?;
    if inner.is_empty() {
        return None;
    }
    Some(inner.to_string())
}

fn scan_import_bindings(tokens: &[Token]) -> HashMap<String, String> {
    let mut bindings = HashMap::new();
    let mut i = 0;
    while i < tokens.len() {
        if !matches!(tokens[i].kind, TokenKind::Keyword(Keyword::Import)) {
            i += 1;
            continue;
        }
        let Some(TokenKind::Identifier(package)) = tokens.get(i + 1).map(|t| &t.kind) else {
            i += 1;
            continue;
        };
        let package = package.clone();
        let binding = match (
            tokens.get(i + 2).map(|t| &t.kind),
            tokens.get(i + 3).map(|t| &t.kind),
        ) {
            (Some(TokenKind::Keyword(Keyword::As)), Some(TokenKind::Identifier(alias))) => {
                alias.clone()
            }
            _ => package.clone(),
        };
        bindings.insert(binding, package);
        i += 2;
    }
    bindings
}

pub(super) struct FileParser<'a> {
    pub(super) path: &'a Path,
    pub(super) tokens: Vec<Token>,
    pub(super) current: usize,
    pub(super) had_error: bool,
    /// Current expression-nesting depth, bumped at each recursive re-entry of the
    /// expression grammar so pathologically nested input (e.g. `((((…))))`) is
    /// rejected with a diagnostic instead of overflowing the native stack
    /// (bug-171 finding A).
    pub(super) expr_depth: usize,
    /// Current statement-block-nesting depth, bumped at each recursive re-entry of
    /// `parse_statement_block` (every IF/FOR/WHILE/DO/MATCH body) so pathologically
    /// nested control flow is rejected with a diagnostic instead of overflowing the
    /// native stack here or in any downstream pass that re-walks the AST (audit-2
    /// FE-03 / bug-183). `expr_depth` guards only the expression grammar.
    pub(super) stmt_depth: usize,
    /// Current type-annotation-nesting depth, bumped at each recursive re-entry of
    /// `parse_type_name` (grouped `(…)`, `Map`/`List`/`Result`/`Thread` element
    /// types, template args, and function-type params/return) so a pathologically
    /// nested **type** annotation is rejected with a diagnostic instead of
    /// overflowing the native stack (bug-191). `expr_depth`/`stmt_depth` guard only
    /// the expression and statement grammars respectively.
    pub(super) type_depth: usize,
    /// How many comma-separated lists (parameter lists, function-type parameters,
    /// parenthesized template arguments, union `INCLUDES`) enclose the type being
    /// parsed. Inside one, a comma after a bare `Name OF T` is that list's
    /// separator; outside every one, it is the retired bare multi-argument
    /// template spelling, which the type grammar reports (bug-833).
    pub(super) type_list_depth: usize,
    /// Latched once statement nesting hits the cap (bug-183). It fast-forwards the
    /// cursor to `Eof` and suppresses every subsequent diagnostic, so the deeply
    /// nested block unwinds through its ~256 enclosing `consume_end_block` calls
    /// emitting exactly one `MFB_PARSE_BLOCK_TOO_DEEP` instead of a cascade.
    pub(super) depth_exceeded: bool,
    /// Tree depth (0 for a leaf, `1 + max(children)` for a node) of the
    /// expression the grammar most recently completed. `expr_depth` bounds the
    /// parser's own recursion, but the left-associative loops (`a+b+c…`,
    /// `a.b.c…`) and `|>` deepen the tree by one per iteration WITHOUT
    /// recursing — and every pass after the parser walks the tree recursively,
    /// so a flat 5 000-term `1+1+…` overflowed the native stack in lowering
    /// with no diagnostic (audit-3 FE-01 / bug-501). Every node-building site
    /// records its depth through `note_expr_tree_depth`, which rejects a tree
    /// deeper than `MAX_EXPR_DEPTH` — the same cap, in the same convention, as
    /// `ir::verify::check_value_depth`, so nothing that verified before is
    /// rejected now.
    pub(super) expr_tree_depth: usize,
    /// How many BARE `TRAP` handlers (function-level or inline) enclose the statement
    /// being parsed; names a bare handler's synthesized binding (`synthetic_trap_binding`).
    pub(super) bare_trap_depth: usize,
    /// This file's import BINDINGS — `binding -> package` for every `IMPORT p`
    /// (binding == package) and `IMPORT p AS b` (binding `b`).
    ///
    /// bug-480: the qualifier a package-qualified name carries is the import
    /// binding, not the package name (`IMPORT io AS console` makes it
    /// `console::flush()`), so the parse-time type normalization has to resolve
    /// the binding before it can ask the registry anything. Collected by a
    /// pre-scan of the token stream rather than as the `IMPORT` statements are
    /// parsed, because the grammar permits an `IMPORT` after the first item and
    /// a name may be written before the line that binds it.
    pub(super) import_bindings: HashMap<String, String>,
    /// The TYPE names each imported non-builtin package exports, keyed by package
    /// name (`crate::manifest::package::imported_type_names`).
    ///
    /// Only the project parse path can supply this — it is read off the
    /// dependencies' `.mfp`s, which `build` has already resolved by then — so
    /// every other entry point leaves it EMPTY, and an empty index simply means
    /// "no `pkg::Leaf` is known to be that package's type". That is the safe
    /// direction: the name stays qualified and name resolution reports the
    /// spelling the author wrote. See
    /// [`normalize_qualified_type_name`](FileParser::normalize_qualified_type_name).
    pub(super) package_type_names: HashMap<String, HashSet<String>>,
    /// The built-in package this file is the injected companion of, or `None` for
    /// user source. See [`builtin_package_of`].
    pub(super) builtin_package: Option<String>,
    /// The text the tokens were lexed from, so a construct's spelling can be
    /// recorded as written (`source_text_since`). Empty for a parser built over
    /// tokens alone, which then records no spelling.
    pub(super) source: &'a str,
    /// Token indexes of written package roots already refused by
    /// [`check_written_package_root`](FileParser::check_written_package_root), so a
    /// speculative parse that backtracks (a union `CASE` probe) and then re-reads the
    /// same name reports it once.
    pub(super) refused_package_roots: HashSet<usize>,
    /// The blocks the parser is inside, outermost first, each with the header it was
    /// opened by. An `END <kind>` / `NEXT` / `LOOP` pairs with the innermost open block
    /// of its kind (`block_pairing`).
    pub(super) open_blocks: Vec<OpenBlock>,
    /// How many diagnostics `report`/`report_at` have issued so far, counting the ones
    /// the depth latch swallowed. A statement that has already reported something is
    /// not reported again for the same mistake (`statement_mark`).
    pub(super) diagnostics: usize,
    /// The value of `diagnostics` when the simple statement being parsed began
    /// (`usize::MAX` outside one). A statement-end check or the generic "statement is
    /// not recognized" fallback that finds `diagnostics` past it stays silent: the
    /// statement's mistake was already reported once.
    pub(super) statement_mark: usize,
}

#[derive(Clone, Copy)]
pub(super) enum BlockTerminator {
    Case,
    Else,
    ElseIf,
    EndIf,
    EndMatch,
    EndWhile,
    Loop,
    Next,
}

impl<'a> FileParser<'a> {
    pub(super) fn new(path: &'a Path, tokens: Vec<Token>) -> Self {
        // `peek`/`previous` index `tokens` unchecked; the whole parser relies on
        // an `Eof`-terminated stream (the sole invariant `lexer::lex` upholds).
        // Assert it here so a hand-built, empty, or non-`Eof`-terminated token
        // vector fails loudly at construction rather than panicking mid-parse on
        // an out-of-bounds index / `current - 1` underflow (bug-171 finding D).
        assert!(
            matches!(tokens.last().map(|token| &token.kind), Some(TokenKind::Eof)),
            "FileParser requires an Eof-terminated token stream"
        );
        let import_bindings = scan_import_bindings(&tokens);
        let builtin_package = builtin_package_of(path);
        Self {
            path,
            tokens,
            current: 0,
            had_error: false,
            expr_depth: 0,
            stmt_depth: 0,
            type_depth: 0,
            type_list_depth: 0,
            depth_exceeded: false,
            expr_tree_depth: 0,
            bare_trap_depth: 0,
            import_bindings,
            package_type_names: HashMap::new(),
            builtin_package,
            source: "",
            refused_package_roots: HashSet::new(),
            open_blocks: Vec::new(),
            diagnostics: 0,
            statement_mark: usize::MAX,
        }
    }

    /// The source text of the tokens `from..self.current`, as written: a token's
    /// `line` and 1-based character `start`/`end` columns index the lexed text. A
    /// span over several lines is joined with single spaces (each line trimmed).
    /// `None` when the parser has no source or the span is empty.
    pub(super) fn source_text_since(&self, from: usize) -> Option<String> {
        if self.source.is_empty() || from >= self.current {
            return None;
        }
        let first = &self.tokens[from];
        let last = &self.tokens[self.current - 1];
        let lines: Vec<&str> = self.source.lines().collect();
        let piece = |line: usize, start: usize, end: Option<usize>| -> Option<String> {
            let text = lines.get(line.checked_sub(1)?)?;
            let skipped = text.chars().skip(start.saturating_sub(1));
            Some(match end {
                Some(end) => skipped.take(end.saturating_sub(start)).collect(),
                None => skipped.collect(),
            })
        };
        if first.line == last.line {
            return piece(first.line, first.start, Some(last.end))
                .map(|text| text.trim().to_string());
        }
        let mut parts = vec![piece(first.line, first.start, None)?];
        for line in first.line + 1..last.line {
            parts.push(lines.get(line - 1)?.to_string());
        }
        parts.push(piece(last.line, 1, Some(last.end))?);
        Some(
            parts
                .iter()
                .map(|part| part.trim())
                .collect::<Vec<_>>()
                .join(" "),
        )
    }

    pub(super) fn parse(&mut self) -> Result<ParsedFile, ()> {
        let mut imports = Vec::new();
        let mut items = Vec::new();
        self.skip_separators();

        while !self.is_at_end() {
            if self.match_keyword(Keyword::Import) {
                let import_token = self.previous().clone();
                let Some(module) = self.parse_qualified_name("Expected package name after IMPORT.")
                else {
                    self.synchronize();
                    self.skip_separators();
                    continue;
                };
                let alias = if self.match_keyword(Keyword::As) {
                    self.consume_identifier("Expected alias name after AS.")
                } else {
                    None
                };
                imports.push(Import {
                    module,
                    alias,
                    line: import_token.line,
                });
                self.consume_statement_end("Expected end of statement after IMPORT.");
                self.skip_separators();
                continue;
            }

            if self.check_top_level_binding_start() {
                let visibility = self.parse_visibility().unwrap_or(Visibility::Public);
                if let Some(binding) = self.parse_top_level_binding(visibility) {
                    items.push(Item::Binding(binding));
                }
                self.skip_separators();
                continue;
            }

            if self.check_top_level_func_alias() {
                if let Some(alias) = self.parse_top_level_func_alias() {
                    items.push(Item::FuncAlias(alias));
                }
                self.skip_separators();
                continue;
            }

            if self.check_top_level_item_start() {
                let visibility = self.parse_visibility().unwrap_or(Visibility::Public);
                if let Some(function) = self.parse_function() {
                    items.push(Item::Function(Function {
                        visibility,
                        ..function
                    }));
                }
                self.skip_separators();
                continue;
            }

            if self.check_top_level_resource_start() {
                if let Some(resource) = self.parse_top_level_resource() {
                    items.push(Item::Resource(resource));
                }
                self.skip_separators();
                continue;
            }

            if self.check_top_level_link_start() {
                if let Some(link) = self.parse_link_block() {
                    items.push(Item::Link(link));
                }
                self.skip_separators();
                continue;
            }

            if self.check_top_level_type_start() {
                let visibility = self.parse_visibility().unwrap_or(Visibility::Public);
                if let Some(type_decl) = self.parse_type_decl() {
                    items.push(Item::Type(TypeDecl {
                        visibility,
                        ..type_decl
                    }));
                }
                self.skip_separators();
                continue;
            }

            if self.check_keyword(Keyword::Testing) {
                if let Some(block) = self.parse_testing_block() {
                    items.push(Item::Testing(block));
                }
                self.skip_separators();
                continue;
            }

            if matches!(self.peek().kind, TokenKind::Doc(_)) {
                let token = self.advance().clone();
                if let TokenKind::Doc(raw) = token.kind {
                    if let Some(doc) = self.parse_doc_block(raw) {
                        items.push(Item::Doc(doc));
                    }
                }
                self.skip_separators();
                continue;
            }

            let token = self.peek().clone();
            self.report(
                "MFB_PARSE_UNEXPECTED_STATEMENT",
                "Expected an IMPORT, LET, MUT, FUNC, TYPE, UNION, ENUM, RESOURCE, or LINK declaration at the top level.",
                &token,
            );
            self.synchronize();
            self.skip_separators();
        }

        if self.had_error {
            Err(())
        } else {
            Ok(ParsedFile { imports, items })
        }
    }

    pub(super) fn is_end_link(&self) -> bool {
        self.check_keyword(Keyword::End)
            && self.peek_next().is_some_and(|token| {
                matches!(&token.kind, TokenKind::Identifier(value) if value.eq_ignore_ascii_case("LINK"))
            })
    }

    pub(super) fn match_identifier_ci(&mut self, expected: &str) -> bool {
        if self.check_identifier_ci(expected) {
            self.advance();
            true
        } else {
            false
        }
    }

    pub(super) fn consume_contextual(&mut self, expected: &str, detail: &str) -> bool {
        if self.match_identifier_ci(expected) {
            true
        } else {
            let token = self.peek().clone();
            self.report("MFB_PARSE_UNEXPECTED_TOKEN", detail, &token);
            false
        }
    }

    pub(super) fn check_visibility(&self) -> bool {
        self.check_keyword(Keyword::Private)
            || self.check_keyword(Keyword::Public)
            || self.check_keyword(Keyword::Export)
    }

    pub(super) fn skip_separators(&mut self) {
        while self.match_any(&[TokenKind::Newline, TokenKind::Colon]) {}
    }

    pub(super) fn synchronize(&mut self) {
        while !self.is_at_end() && !self.is_statement_end() {
            self.advance();
        }
    }

    pub(super) fn is_statement_end(&self) -> bool {
        matches!(
            self.peek().kind,
            TokenKind::Newline | TokenKind::Colon | TokenKind::Eof
        )
    }

    pub(super) fn match_keyword(&mut self, keyword: Keyword) -> bool {
        if self.check_keyword(keyword) {
            self.advance();
            true
        } else {
            false
        }
    }

    pub(super) fn check_keyword(&self, keyword: Keyword) -> bool {
        matches!(self.peek().kind, TokenKind::Keyword(current) if current == keyword)
    }

    pub(super) fn check_identifier_ci(&self, expected: &str) -> bool {
        matches!(&self.peek().kind, TokenKind::Identifier(value) if value.eq_ignore_ascii_case(expected))
    }

    pub(super) fn match_kind(&mut self, kind: TokenKind) -> bool {
        if self.check_kind(&kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    pub(super) fn match_any(&mut self, kinds: &[TokenKind]) -> bool {
        if kinds.iter().any(|kind| self.check_kind(kind)) {
            self.advance();
            true
        } else {
            false
        }
    }

    pub(super) fn match_any_keywords(&mut self, keywords: &[Keyword]) -> bool {
        if keywords.iter().any(|keyword| self.check_keyword(*keyword)) {
            self.advance();
            true
        } else {
            false
        }
    }

    pub(super) fn check_kind(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(&self.peek().kind) == std::mem::discriminant(kind)
    }

    pub(super) fn advance(&mut self) -> &Token {
        if !self.is_at_end() {
            self.current += 1;
        }
        self.previous()
    }

    pub(super) fn peek(&self) -> &Token {
        &self.tokens[self.current]
    }

    pub(super) fn peek_next(&self) -> Option<&Token> {
        self.tokens.get(self.current + 1)
    }

    pub(super) fn previous(&self) -> &Token {
        &self.tokens[self.current - 1]
    }

    pub(super) fn is_at_end(&self) -> bool {
        matches!(self.peek().kind, TokenKind::Eof)
    }

    pub(super) fn report(&mut self, rule: &str, detail: &str, token: &Token) {
        self.had_error = true;
        self.diagnostics += 1;
        // After the statement-depth cap latches, the deeply nested block unwinds
        // through ~256 `consume_end_block` calls that each see `Eof`; swallow their
        // diagnostics so only the single `MFB_PARSE_BLOCK_TOO_DEEP` is shown.
        if self.depth_exceeded {
            return;
        }
        rules::show_diagnostic(rule, detail, self.path, token.line, token.start, token.end);
    }

    /// Report about the declaration or `DOC` line at `line`, which no token held
    /// here narrows: the caret is that line's first one.
    pub(super) fn report_at(&mut self, rule: &str, detail: &str, line: usize) {
        self.had_error = true;
        self.diagnostics += 1;
        if self.depth_exceeded {
            return;
        }
        rules::show_node_diagnostic(rule, detail, self.path, line, 0);
    }

    /// Jump the cursor to the terminating `Eof` token so every enclosing parse loop
    /// unwinds immediately without consuming more input (used by the statement-depth
    /// guard, bug-183).
    pub(super) fn seek_to_end(&mut self) {
        self.current = self.tokens.len().saturating_sub(1);
    }
}
