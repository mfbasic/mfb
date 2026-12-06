use crate::json::json_string;
use crate::lexer::{self, Keyword, Token, TokenKind};
use crate::rules;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use tinyjson::JsonValue;

mod block_pairing;
mod block_stmts;
pub(crate) mod build;
mod doc_items;
mod expr;
pub(crate) mod included_members;
mod items;
mod lexical;
mod link_items;
pub(crate) mod manifest;
mod overloads;
mod parser;
mod pipeline;
pub(crate) mod scope_privates;
mod serialize;
mod source_text;
mod stmt;
mod testing;
mod types;
pub(crate) mod visit;

#[cfg(test)]
mod tests;

pub use manifest::{
    parse_project, parse_source, parse_source_builtin, parse_source_internal,
    selected_source_paths, write_ast, BUILTIN_PRELUDE_PATH,
};
pub use overloads::{normalize_types, normalize_ws, param_types};
pub use source_text::read_source_file;
pub use types::*;

use block_pairing::{Closer, OpenBlock};
pub use parser::is_synthetic_trap_binding;
use parser::{synthetic_trap_binding, BlockTerminator, FileParser};

#[cfg(test)]
pub use manifest::augment_with_prelude;
#[cfg(test)]
use manifest::{collect_selected_source_files, glob_matches, SelectedSource};
