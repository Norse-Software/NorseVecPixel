//! Expressions: a small language that computes a property's value at a time.
//!
//! A track's value is its keys, then its modifiers, then its expression (`Track::expression`),
//! which sees the value so far as `value`. The language (`parse.rs` has the grammar) is pure:
//! no I/O, no clock, no loops or functions of its own, random numbers only from seeds, so a
//! property has exactly one value at each time whatever order things are worked out in.
//! Hostile text is refused with a line and column (`check`), and evaluation counts its steps.
//!
//! Text is compiled once and kept (`Cache`); a document's expressions are tied to its layers
//! and put in dependency order once per change of the animation or of the layer tree
//! (`plan.rs`), with a property that ends up reading itself through others refused as a cycle.
//! Posing then evaluates them in that order without allocating (`stage`), and skips one whose
//! inputs have not changed since the last pose when it does not depend on time.

pub mod compile;
mod edit;
pub mod eval;
mod lex;
pub mod noise;
pub mod parse;
pub mod plan;

#[cfg(test)]
mod tests;

use std::sync::Arc;

pub use plan::{
    Cache, ClipScratch, Curve, Frames, MAX_NEST, Plan, Problem, ProblemKind, Scratch, World,
    diagnose, stage, stage_clip,
};

use super::Prop;

/// Most tokens in one expression.
pub const MAX_TOKENS: usize = 4096;
/// Most nodes of compiled code.
pub const MAX_NODES: usize = 4096;
/// How deeply the text may nest (brackets, operators).
pub const MAX_DEPTH: usize = 64;
/// How deep the compiled tree may be (evaluation recurses on it).
pub const MAX_TREE: usize = 200;
/// Most named values in one expression.
pub const MAX_LOCALS: usize = 32;
/// Most evaluation steps of one expression at one time.
pub const MAX_STEPS: usize = 100_000;
/// Most expressions in a document.
pub const MAX_EXPRESSIONS: usize = 4000;
/// Most properties one expression reads.
pub const MAX_REFS: usize = 64;

/// A mistake in an expression, with where it is (line and column from 1; 0 = while running).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExprError {
    pub line: u32,
    pub col: u32,
    pub msg: String,
}

impl std::fmt::Display for ExprError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 {
            write!(f, "{}", self.msg)
        } else {
            write!(f, "line {}, column {}: {}", self.line, self.col, self.msg)
        }
    }
}

/// Reads and compiles an expression for property `own`.
pub fn compile_text(text: &str, own: Prop) -> Result<compile::Code, ExprError> {
    if text.len() > super::MAX_EXPRESSION {
        return Err(ExprError {
            line: 1,
            col: 1,
            msg: format!(
                "the expression is longer than {} bytes",
                super::MAX_EXPRESSION
            ),
        });
    }
    let tokens = lex::lex(text)?;
    let body = parse::parse(&tokens)?;
    compile::compile(&body, own, text)
}

/// What a correct expression reads: the layers it names and whether it changes with time.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub layers: Vec<String>,
    pub props: Vec<String>,
    pub uses_time: bool,
}

/// Checks an expression without a document.
pub fn check(text: &str, own: Prop) -> Result<Info, ExprError> {
    let code = compile_text(text, own)?;
    let layers = code
        .layers
        .iter()
        .map(|l| match l {
            compile::LayerSel::This => "thisLayer".to_string(),
            compile::LayerSel::Parent => "parent".to_string(),
            compile::LayerSel::Name(n) => n.clone(),
            compile::LayerSel::Abs(n) => format!("#{n}"),
            compile::LayerSel::Rel(k) => format!("index{k:+}"),
        })
        .collect();
    let props = code.refs.iter().map(|r| r.prop.id()).collect();
    Ok(Info {
        layers,
        props,
        uses_time: code.uses_time,
    })
}

/// The text inserted by the pick-whip for property `prop` of the layer called `layer`.
pub fn pick_whip_text(layer: &str, prop: Prop) -> String {
    let name = layer.replace('\\', "\\\\").replace('"', "\\\"");
    match compile::PROP_NAMES.iter().find(|(_, p)| *p == prop) {
        Some((n, _)) => format!("layer(\"{name}\").{n}"),
        None => format!("layer(\"{name}\").prop(\"{}\")", prop.id()),
    }
}

/// A compiled expression shared by documents.
pub type Shared = Arc<Result<compile::Code, ExprError>>;
