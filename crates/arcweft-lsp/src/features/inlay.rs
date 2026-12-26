use crate::documents::DocumentSnapshot;
use crate::profiles::LspProfile;
use arcweft_lang_hir::{
    expr::HirExprKind,
    identity::ExprId,
    module::HirModule,
    pattern::{HirPatternBinding, HirPatternKind},
    source_index::{
        HirExprSourceRole, HirPatternSourceRole, HirSourcePresence, HirSourceQuery, HirSourceSite,
    },
    stmt::HirStmtKind,
};
use arcweft_lang_sema::{final_analysis::CheckedTypeSelection, types::TypeKind};
use arcweft_lang_syntax::ast::common::TextRange;
use lsp_types::{InlayHint, InlayHintKind, InlayHintLabel};
use std::collections::BTreeSet;

/// Computes Arcweft inlay hints for one source snapshot.
pub fn hints(profile: &LspProfile, document: &DocumentSnapshot) -> Vec<InlayHint> {
    let Some(accepted) = profile.accepted_environment() else {
        return Vec::new();
    };
    let Some(semantic) = accepted.analysis() else {
        return Vec::new();
    };
    let project = accepted.project();
    let Some(module) = project.hir_for_open_document(document.uri(), document.source_document())
    else {
        return Vec::new();
    };
    let module = module.as_ref();
    let analysis = semantic.final_analysis();

    let mut hints = BTreeSet::new();
    let mut fallbacks = Vec::new();
    for (id, expression) in module.expressions() {
        let Some(checked) = analysis.expression(id) else {
            continue;
        };
        let fallback =
            checked.type_selection() == Some(CheckedTypeSelection::DefaultNumericFallback);
        let label_type = checked.value_type().filter(|ty| {
            profile.arbitrary_expression_type_inlays()
                && should_emit_expression_type_inlay(expression.kind(), ty)
        });
        if !fallback && label_type.is_none() {
            continue;
        }
        let Some(range) = expression_range(module, id) else {
            continue;
        };
        if fallback {
            fallbacks.push(range);
        }
        if let Some(ty) = label_type
            && range.start() < range.end()
            && document.text().get(range.start()..range.end()).is_some()
        {
            hints.insert((range.end(), ty.source_label()));
        }
    }

    // Sweep from right to left. Among all numeric defaults starting
    // inside or after this initializer, the earliest end tells us whether
    // one lies entirely inside it. Nested let sites share the same sweep.
    fallbacks.sort_unstable_by_key(arcweft_lang_syntax::ast::common::TextRange::start);
    let mut remaining = fallbacks.into_iter().rev().peekable();
    let mut earliest_end = usize::MAX;
    for site in final_hir_let_sites(module).into_iter().rev() {
        while let Some(range) = remaining.next_if(|range| range.start() >= site.expr_range.start())
        {
            earliest_end = earliest_end.min(range.end());
        }
        let Some(ty) = analysis
            .expression(site.initializer)
            .and_then(|checked| checked.value_type())
        else {
            continue;
        };
        if matches!(ty, TypeKind::Function { .. }) || earliest_end <= site.expr_range.end() {
            hints.insert((site.position, ty.source_label()));
        }
    }

    hints
        .into_iter()
        .map(|(offset, label)| InlayHint {
            position: document.line_index().position_from_byte_offset(offset),
            label: InlayHintLabel::String(format!(": {label}")),
            kind: Some(InlayHintKind::TYPE),
            text_edits: None,
            tooltip: None,
            padding_left: None,
            padding_right: None,
            data: None,
        })
        .collect()
}

fn should_emit_expression_type_inlay(kind: &HirExprKind, ty: &TypeKind) -> bool {
    !matches!(ty, TypeKind::Function { .. } | TypeKind::Never)
        && !matches!(
            kind,
            HirExprKind::Unit
                | HirExprKind::Literal(_)
                | HirExprKind::EntityReference(_)
                | HirExprKind::LifetimePath(_)
                | HirExprKind::Path(_)
                | HirExprKind::ShortVariant(_)
                | HirExprKind::Placeholder(_)
                | HirExprKind::Tuple(_)
                | HirExprKind::BracketSequence(_)
                | HirExprKind::NumericBracketSequence(_)
                | HirExprKind::Record(_)
                | HirExprKind::RecordLiteral(_)
                | HirExprKind::Error(_)
        )
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct LetTypeInlaySite {
    initializer: ExprId,
    position: usize,
    expr_range: TextRange,
}

fn final_hir_let_sites(module: &HirModule) -> Vec<LetTypeInlaySite> {
    let mut sites = module
        .statements()
        .filter_map(|(_, statement)| {
            let HirStmtKind::Let {
                pattern,
                annotation: None,
                initializer,
                ..
            } = statement.kind()
            else {
                return None;
            };
            let pattern_value = module.resolve_pattern(*pattern).ok()?;
            let (HirPatternKind::Binding(binding) | HirPatternKind::MutableBinding(binding)) =
                pattern_value.kind()
            else {
                return None;
            };
            if !matches!(binding, HirPatternBinding::Bound { .. }) {
                return None;
            }
            let pattern_range = source_range(
                module,
                HirSourceQuery::Pattern {
                    owner: *pattern,
                    role: HirPatternSourceRole::Whole,
                },
            )?;
            let expr_range = expression_range(module, *initializer)?;
            Some(LetTypeInlaySite {
                initializer: *initializer,
                position: pattern_range.end(),
                expr_range,
            })
        })
        .collect::<Vec<_>>();
    sites.sort_unstable_by_key(|site| (site.expr_range.start(), site.expr_range.end()));
    sites
}

fn expression_range(module: &HirModule, owner: ExprId) -> Option<TextRange> {
    source_range(
        module,
        HirSourceQuery::Expr {
            owner,
            role: HirExprSourceRole::Whole,
        },
    )
}

fn source_range(module: &HirModule, query: HirSourceQuery) -> Option<TextRange> {
    let lookup = module
        .source_site(module.provenance().source_identity(), query)
        .ok()?;
    let HirSourcePresence::Present(HirSourceSite::Span(span)) = lookup.presence() else {
        return None;
    };
    Some(TextRange::new(span.range().start(), span.range().end()))
}
