//! Where a diagnostic's caret goes when the pass reporting it knows a node, not a
//! token range (bug-1892): the resolver, the monomorphizer, `ir::shape`,
//! `ir::verify` and the other rules that run over a parsed tree.

/// The 1-based line and column a tree node starts at. Column 0: the node carries no
/// position (a literal, a statement, a node the compiler synthesized).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SourcePos {
    pub line: usize,
    pub column: usize,
}

impl SourcePos {
    pub fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }

    /// The column naming this node in a diagnostic reported at `line`: its own when
    /// it starts on that line, else 0 — the statement the diagnostic names.
    pub fn column_on(self, line: usize) -> usize {
        if self.line == line {
            self.column
        } else {
            0
        }
    }
}

/// The caret `(start, end)` columns under `text` for a node at `column`: the token
/// that starts there. A column at or before the line's first non-blank one — 0, or a
/// statement-level position — names the statement: its first token.
pub(super) fn caret(text: &str, column: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    let first = chars
        .iter()
        .position(|ch| !ch.is_whitespace())
        .map_or(1, |index| index + 1);
    let start = column.max(first);
    (
        start,
        start + token_width(chars.get(start - 1..).unwrap_or(&[])),
    )
}

/// How many characters the token at the head of `rest` spans: a name with its
/// `::`/`.` qualifications, a number, a quoted or backtick literal, a two-character
/// operator, else one character.
fn token_width(rest: &[char]) -> usize {
    let word = |ch: &char| ch.is_alphanumeric() || *ch == '_';
    match rest.first() {
        Some(first) if first.is_alphabetic() || *first == '_' => {
            let mut width = rest.iter().take_while(|ch| word(ch)).count();
            loop {
                let joint = match (rest.get(width), rest.get(width + 1)) {
                    (Some(':'), Some(':')) => 2,
                    (Some('.'), _) => 1,
                    _ => break,
                };
                let tail = rest.get(width + joint..).unwrap_or(&[]);
                if !tail
                    .first()
                    .is_some_and(|ch| ch.is_alphabetic() || *ch == '_')
                {
                    break;
                }
                width += joint + tail.iter().take_while(|ch| word(ch)).count();
            }
            width
        }
        Some(first) if first.is_ascii_digit() => {
            rest.iter().take_while(|ch| word(ch) || **ch == '.').count()
        }
        Some(quote @ ('"' | '`')) => {
            let mut escaped = false;
            for (index, ch) in rest.iter().enumerate().skip(1) {
                if ch == quote && !escaped {
                    return index + 1;
                }
                escaped = *ch == '\\' && !escaped;
            }
            rest.len()
        }
        Some(first) => match (first, rest.get(1)) {
            ('<', Some('>' | '=')) | ('>', Some('=')) | ('-', Some('>')) | (':', Some('=')) => 2,
            _ => 1,
        },
        None => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_names_its_node_only_on_the_reported_line() {
        let pos = SourcePos::new(4, 9);
        assert_eq!(pos.column_on(4), 9);
        assert_eq!(pos.column_on(5), 0);
        assert_eq!(SourcePos::default().column_on(1), 0);
    }

    #[test]
    fn a_caret_spans_the_token_at_the_column() {
        let line = "  LET x = math::abs(point.zz) <> \"a\\\"b\" + 12.5";
        let under = |column| {
            let (start, end) = caret(line, column);
            line.chars()
                .skip(start - 1)
                .take(end - start)
                .collect::<String>()
        };
        assert_eq!(under(11), "math::abs");
        assert_eq!(under(21), "point.zz");
        assert_eq!(under(31), "<>");
        assert_eq!(under(34), "\"a\\\"b\"");
        assert_eq!(under(43), "12.5");
    }

    #[test]
    fn a_statement_position_carets_the_first_token_never_the_indentation() {
        assert_eq!(caret("    RETURN 1", 0), (5, 11));
        assert_eq!(caret("    RETURN 1", 1), (5, 11));
        assert_eq!(caret("RETURN 1", 0), (1, 7));
        assert_eq!(caret("", 0), (1, 2));
        assert_eq!(caret("  x", 40), (40, 41));
    }
}
