//! Parser for textual LLVM IR, as produced by clang.
//!
//! Only what code generation needs is kept: types, globals, functions and instructions.
//! Debug info, metadata and most attributes are skipped, which keeps the parser tolerant of
//! output from different clang versions.

pub mod ast;
pub mod lex;
pub mod parse;

pub use ast::*;
pub use parse::parse_module;
