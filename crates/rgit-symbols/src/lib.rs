//! Where a class, a function or a member is defined.
//!
//! It works on any version of any file, also of projects that are not installed here, so there is
//! no compiler and no language server behind it. Each file is read once into an [`Outline`]: what
//! it defines, what it imports, and which types it names. [`Symbols`] puts them together and
//! follows a name the way the language does. Where the code does not tell, it offers everything
//! that has this name.

mod brace;
mod indent;
mod language;
mod lexer;
mod outline;
mod php;
mod reader;
mod resolve;
mod script;
mod search;
mod symbols;

pub use language::{Family, Language};
pub use outline::{Definition, Import, Kind, Outline, outline};
pub use resolve::{Answer, Place};
pub use symbols::{Hit, Symbols};
