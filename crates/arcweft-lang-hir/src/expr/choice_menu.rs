//! Canonical source order of a finite choice. Both forms of an option
//! share one identity, one label and a selection action. Only the branch
//! that owns an option evaluates its operands.

use super::{
    HirChoiceBody, HirChoiceCompactAction, HirChoiceExpr, HirChoiceItem, HirChoiceOption,
    HirChoiceOptionField, HirExprKind, HirThreadFlowItem,
};
use crate::identity::ExprId;
use crate::leaf::HirIdRefValue;
use crate::module::HirModule;
use crate::stmt::HirStmtKind;

/// Reference to one outcome of an earlier test. An unvisited test has
/// neither outcome, so negating an inactive parent never activates a child.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct HirChoiceBranch {
    pub condition: ExprId,
    pub taken: bool,
}

/// A choice expression is evaluated in lexical order before suspension.
/// A selection value belongs to the resumed path.
#[derive(Debug, Clone, Copy)]
pub enum HirChoiceStep<'a> {
    Test {
        parent: Option<HirChoiceBranch>,
        condition: ExprId,
    },
    Offer(HirChoiceOffer<'a>),
}

#[derive(Debug, Clone, Copy)]
pub struct HirChoiceOffer<'a> {
    pub parent: Option<HirChoiceBranch>,
    pub id: &'a HirIdRefValue,
    pub id_expression: Option<ExprId>,
    pub label: ExprId,
    pub enabled: Option<ExprId>,
    pub visible: Option<ExprId>,
    pub action: HirChoiceAction<'a>,
}

#[derive(Debug, Clone, Copy)]
pub enum HirChoiceAction<'a> {
    Goto {
        reference: &'a HirIdRefValue,
        select: Option<(&'a super::HirThreadBody, ExprId)>,
    },
    Out(ExprId),
}

/// Authored conditions, options and final empty-set transfer. Ordinals
/// count offers only, independently of tests and branch outcomes.
#[derive(Debug)]
pub struct HirChoiceMenu<'a> {
    pub steps: Vec<HirChoiceStep<'a>>,
    pub fallback: Option<&'a HirIdRefValue>,
}

impl<'a> HirChoiceMenu<'a> {
    pub fn offers(&self) -> impl Iterator<Item = &HirChoiceOffer<'a>> {
        self.steps.iter().filter_map(|step| match step {
            HirChoiceStep::Test { .. } => None,
            HirChoiceStep::Offer(offer) => Some(offer),
        })
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, thiserror::Error)]
pub enum HirChoiceMenuError {
    #[error("put a single `else -> @flow.target` at the end of the choice")]
    FallbackPosition,
    #[error("expected a static option ID, a label and one select block containing a goto")]
    OptionShape,
    #[error("a static choice supports options, conditional groups and a final fallback")]
    DynamicGroup,
    #[error("the choice contains an incomplete item")]
    Incomplete,
}

enum Work<'a> {
    Step(HirChoiceStep<'a>),
    Item(&'a HirChoiceItem, Option<HirChoiceBranch>),
}

fn push_body<'a>(
    work: &mut Vec<Work<'a>>,
    body: &'a HirChoiceBody,
    parent: Option<HirChoiceBranch>,
) {
    work.extend(
        body.items()
            .iter()
            .rev()
            .map(|item| Work::Item(item, parent)),
    );
}

impl HirChoiceExpr {
    /// Project the finite subset once for analysis, sealing, and execution.
    pub fn static_menu<'a>(
        &'a self,
        module: &'a HirModule,
    ) -> Result<HirChoiceMenu<'a>, HirChoiceMenuError> {
        let (items, fallback) = match self.body().items() {
            [items @ .., HirChoiceItem::Fallback(target)] => (items, Some(target)),
            items => (items, None),
        };
        let mut work = items
            .iter()
            .rev()
            .map(|item| Work::Item(item, None))
            .collect::<Vec<_>>();
        let mut steps = Vec::with_capacity(items.len());
        while let Some(next) = work.pop() {
            let (item, parent) = match next {
                Work::Step(step) => {
                    steps.push(step);
                    continue;
                }
                Work::Item(item, parent) => (item, parent),
            };
            let offer = match item {
                HirChoiceItem::If(group) => {
                    let branches = group.branches();
                    let otherwise = |index: usize| {
                        index
                            .checked_sub(1)
                            .map(|i| HirChoiceBranch {
                                condition: branches[i].condition(),
                                taken: false,
                            })
                            .or(parent)
                    };
                    if let Some(body) = group.else_body() {
                        push_body(&mut work, body, otherwise(branches.len()));
                    }
                    for (index, branch) in branches.iter().enumerate().rev() {
                        let condition = branch.condition();
                        push_body(
                            &mut work,
                            branch.body(),
                            Some(HirChoiceBranch {
                                condition,
                                taken: true,
                            }),
                        );
                        work.push(Work::Step(HirChoiceStep::Test {
                            parent: otherwise(index),
                            condition,
                        }));
                    }
                    continue;
                }
                HirChoiceItem::CompactArm(arm) => HirChoiceOffer {
                    parent,
                    id: arm.id(),
                    id_expression: None,
                    label: arm.label(),
                    enabled: arm.condition(),
                    visible: None,
                    action: match arm.action() {
                        HirChoiceCompactAction::Goto(reference) => HirChoiceAction::Goto {
                            reference,
                            select: None,
                        },
                        HirChoiceCompactAction::Out(value) => HirChoiceAction::Out(*value),
                        HirChoiceCompactAction::Missing => {
                            return Err(HirChoiceMenuError::Incomplete);
                        }
                    },
                },
                HirChoiceItem::Option(option) => option.static_offer(module, parent)?,
                HirChoiceItem::Fallback(_) => return Err(HirChoiceMenuError::FallbackPosition),
                HirChoiceItem::Error => return Err(HirChoiceMenuError::Incomplete),
                HirChoiceItem::For(_)
                | HirChoiceItem::Match(_)
                | HirChoiceItem::OptionFor(_)
                | HirChoiceItem::Let(_) => return Err(HirChoiceMenuError::DynamicGroup),
            };
            steps.push(HirChoiceStep::Offer(offer));
        }
        Ok(HirChoiceMenu { steps, fallback })
    }
}

fn reference(module: &HirModule, expression: ExprId) -> Result<&HirIdRefValue, HirChoiceMenuError> {
    match module
        .resolve_expr(expression)
        .map_err(|_| HirChoiceMenuError::Incomplete)?
        .kind()
    {
        HirExprKind::EntityReference(value) => Ok(value),
        _ => Err(HirChoiceMenuError::OptionShape),
    }
}

impl HirChoiceOption {
    fn static_offer<'a>(
        &'a self,
        module: &'a HirModule,
        parent: Option<HirChoiceBranch>,
    ) -> Result<HirChoiceOffer<'a>, HirChoiceMenuError> {
        use HirChoiceMenuError::OptionShape;
        let mut label = None;
        let mut enabled = None;
        let mut visible = None;
        let mut action = None;
        for field in self.body().fields() {
            match field {
                HirChoiceOptionField::Label {
                    value,
                    text_key: None,
                } if label.is_none() => label = Some(*value),
                HirChoiceOptionField::Enabled(value) if enabled.is_none() => enabled = Some(*value),
                HirChoiceOptionField::Visible(value) if visible.is_none() => visible = Some(*value),
                HirChoiceOptionField::Select(body) if action.is_none() => {
                    let [HirThreadFlowItem::Statement(statement)] = body.items() else {
                        return Err(OptionShape);
                    };
                    let HirStmtKind::Goto { target } = module
                        .resolve_stmt(*statement)
                        .map_err(|_| HirChoiceMenuError::Incomplete)?
                        .kind()
                    else {
                        return Err(OptionShape);
                    };
                    action = Some(HirChoiceAction::Goto {
                        reference: reference(module, *target)?,
                        select: Some((body, *target)),
                    });
                }
                _ => return Err(OptionShape),
            }
        }
        Ok(HirChoiceOffer {
            parent,
            id: reference(module, self.id())?,
            id_expression: Some(self.id()),
            label: label.ok_or(OptionShape)?,
            enabled,
            visible,
            action: action.ok_or(OptionShape)?,
        })
    }
}
