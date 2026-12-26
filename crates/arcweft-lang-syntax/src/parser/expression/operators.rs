//! Concrete operator site retained while parsing the two operands.

use crate::expressions::SyntaxInfixOperator;
use arcweft_source::SourceRange;

#[derive(Clone, Copy)]
pub(super) struct InfixOperator {
    pub(super) index: usize,
    pub(super) range: SourceRange,
    pub(super) operation: SyntaxInfixOperator,
}

pub(super) fn is_postfix_operator(operator: &str) -> bool {
    matches!(operator, "(" | "[" | "." | "?")
}
