//! The END-pairing contract: an `END <kind>` / `NEXT` / `LOOP` pairs with the innermost
//! open block of that kind (bug-1681, bug-1886, bug-1587).
//!
//! The parser keeps a stack of the blocks it is inside ([`OpenBlock`], outermost first).
//! A block's body loop stops at its own closer, at the closer of any ENCLOSING block, or
//! at end-of-file. When it stops at anything but its own closer the block is missing its
//! END: it is reported ONCE, at its own header, the closer is left unconsumed, and the
//! enclosing block pairs with it. A closer that matches no open block closes nothing: it
//! is reported once where it stands and its line is skipped.

use super::*;

/// What closes a block: an `END <kind>` line, `NEXT` (a `FOR`/`FOR EACH`), or `LOOP`
/// (a `DO`, with its optional `UNTIL`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Closer {
    Func,
    If,
    Match,
    While,
    Trap,
    Testing,
    Tgroup,
    Tcase,
    Next,
    Loop,
}

impl Closer {
    fn spelling(self) -> &'static str {
        match self {
            Closer::Func => "END FUNC",
            Closer::If => "END IF",
            Closer::Match => "END MATCH",
            Closer::While => "END WHILE",
            Closer::Trap => "END TRAP",
            Closer::Testing => "END TESTING",
            Closer::Tgroup => "END TGROUP",
            Closer::Tcase => "END TCASE",
            Closer::Next => "NEXT",
            Closer::Loop => "LOOP",
        }
    }
}

/// A block the parser is inside: the closer that ends it and the header it began at.
pub(super) struct OpenBlock {
    closer: Closer,
    header: Token,
}

impl<'a> FileParser<'a> {
    /// The block closer the cursor is on, if it is on one.
    pub(super) fn closer_at_cursor(&self) -> Option<Closer> {
        match &self.peek().kind {
            TokenKind::Keyword(Keyword::Next) => Some(Closer::Next),
            TokenKind::Keyword(Keyword::Loop) => Some(Closer::Loop),
            TokenKind::Keyword(Keyword::End) => match self.peek_next().map(|token| &token.kind) {
                Some(TokenKind::Keyword(Keyword::Func)) => Some(Closer::Func),
                Some(TokenKind::Keyword(Keyword::If)) => Some(Closer::If),
                Some(TokenKind::Keyword(Keyword::Match)) => Some(Closer::Match),
                Some(TokenKind::Keyword(Keyword::While)) => Some(Closer::While),
                Some(TokenKind::Keyword(Keyword::Trap)) => Some(Closer::Trap),
                Some(TokenKind::Keyword(Keyword::Testing)) => Some(Closer::Testing),
                Some(TokenKind::Identifier(name)) if name.eq_ignore_ascii_case("TGROUP") => {
                    Some(Closer::Tgroup)
                }
                Some(TokenKind::Identifier(name)) if name.eq_ignore_ascii_case("TCASE") => {
                    Some(Closer::Tcase)
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether the cursor is on the closer of a block that is open (its own block's or an
    /// enclosing one's).
    fn at_open_closer(&self) -> bool {
        self.closer_at_cursor()
            .is_some_and(|closer| self.open_blocks.iter().any(|block| block.closer == closer))
    }

    /// Whether the cursor is on the start of a top-level function or type declaration,
    /// which no block can contain: the block it was found in is missing its END.
    pub(super) fn at_declaration_start(&self) -> bool {
        self.check_top_level_item_start() || self.check_top_level_type_start()
    }

    /// Where a block's body loop stops, besides its own terminators and end-of-file: at
    /// the END of any open block (its own, or an enclosing one it is missing) or at a
    /// declaration start.
    pub(super) fn at_block_end(&self) -> bool {
        self.at_open_closer() || self.at_declaration_start()
    }

    /// Enter a block whose header is `header`; pair with [`close_block`](Self::close_block).
    pub(super) fn open_block(&mut self, closer: Closer, header: &Token) {
        self.open_blocks.push(OpenBlock {
            closer,
            header: header.clone(),
        });
    }

    /// Leave the innermost open block, which `closer` names. When the cursor is on that
    /// closer, returns `true` and the caller consumes it. Otherwise the block is missing
    /// its END: report `detail` once at the block's header and return `false`, leaving the
    /// cursor on whatever stopped the body so the enclosing block (or the end of the file)
    /// meets it.
    pub(super) fn close_block(&mut self, closer: Closer, detail: &str) -> bool {
        let block = self
            .open_blocks
            .pop()
            .expect("close_block pairs with open_block");
        debug_assert!(block.closer == closer);
        if self.closer_at_cursor() == Some(closer) {
            return true;
        }
        self.report("MFB_PARSE_UNTERMINATED_BLOCK", detail, &block.header);
        false
    }

    /// A statement cannot begin with a block closer: report it once and let the caller
    /// fail the statement (its line is then skipped). A closer whose block is open can
    /// only be met here inside an inline `IF` branch; any other closes nothing.
    pub(super) fn reject_stray_closer(&mut self) -> bool {
        let token = self.peek().clone();
        if let Some(closer) = self.closer_at_cursor() {
            let spelling = closer.spelling();
            let detail = if self.open_blocks.iter().any(|block| block.closer == closer) {
                format!("{spelling} must begin its own line; it cannot follow THEN or ELSE.")
            } else {
                format!("{spelling} closes no open block.")
            };
            self.report("MFB_PARSE_UNEXPECTED_TOKEN", &detail, &token);
            return true;
        }
        if !self.check_keyword(Keyword::End) {
            return false;
        }
        let named = match self.peek_next().map(|token| token.kind.clone()) {
            Some(TokenKind::Keyword(keyword)) => Some(lexer::keyword_lexeme(keyword).to_string()),
            Some(TokenKind::Identifier(name)) => Some(name),
            _ => None,
        };
        let detail = match named {
            Some(name) => format!("END {name} closes no open block."),
            None => "END must name the block kind it closes.".to_string(),
        };
        self.report("MFB_PARSE_UNEXPECTED_TOKEN", &detail, &token);
        true
    }

    /// Resume after a statement that failed to parse, at the start of the next line. A
    /// statement that already consumed its own terminator (a block parsed through its
    /// END) is already there; anything else discards the rest of its line
    /// ([`synchronize_statement`](Self::synchronize_statement)). `start` is where the
    /// statement began: a failure that consumed nothing still discards its first token.
    pub(super) fn recover_failed_statement(&mut self, start: usize) {
        let at_line_start = self.current > start
            && matches!(
                self.tokens[self.current - 1].kind,
                TokenKind::Newline | TokenKind::Colon
            );
        if !at_line_start {
            self.synchronize_statement();
        }
    }

    /// Discard the rest of the statement's line. An inline `TRAP(e)` header that ends the
    /// line takes its handler block with it, so the handler's `END TRAP` is not left
    /// stray (bug-1587).
    pub(super) fn synchronize_statement(&mut self) {
        self.synchronize();
        if let Some(trap_at) = self.trailing_trap_header() {
            self.current = trap_at;
            let _ = self.parse_trap_handler();
        }
    }

    /// The index of a postfix `TRAP` / `TRAP(ident)` header that ends the line the cursor
    /// is at the end of.
    fn trailing_trap_header(&self) -> Option<usize> {
        let kind_at = |back: usize| {
            self.current
                .checked_sub(back)
                .and_then(|index| self.tokens.get(index))
                .map(|token| &token.kind)
        };
        let at = match kind_at(1)? {
            TokenKind::Keyword(Keyword::Trap) => self.current - 1,
            TokenKind::RParen
                if matches!(kind_at(2), Some(TokenKind::Identifier(_)))
                    && matches!(kind_at(3), Some(TokenKind::LParen))
                    && matches!(kind_at(4), Some(TokenKind::Keyword(Keyword::Trap))) =>
            {
                self.current - 4
            }
            _ => return None,
        };
        // `END TRAP` is a closer, not a header.
        let after_end = at.checked_sub(1).is_some_and(|before| {
            matches!(self.tokens[before].kind, TokenKind::Keyword(Keyword::End))
        });
        (!after_end).then_some(at)
    }

    /// Whether the cursor is on a bare `END` (one that names no block kind) that is the
    /// last thing in the function body: only separators, then the end of the file or a
    /// declaration, follow it. Such an `END` is the function's own, written without its
    /// `FUNC`.
    pub(super) fn at_bare_end_of_function(&mut self) -> bool {
        if !self.check_keyword(Keyword::End)
            || self.closer_at_cursor().is_some()
            || !self.peek_next().is_some_and(|token| {
                matches!(
                    token.kind,
                    TokenKind::Newline | TokenKind::Colon | TokenKind::Eof
                )
            })
        {
            return false;
        }
        let saved = self.current;
        self.current += 1;
        self.skip_separators();
        let at_end = self.is_at_end() || self.at_declaration_start();
        self.current = saved;
        at_end
    }
}
