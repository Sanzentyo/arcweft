use crate::documents::DocumentSnapshot;
use crate::features::character_metadata::character_hover_markdown;
use crate::features::dialogue_view_metadata::dialogue_view_types;
use crate::profiles::LspProfile;
use arcweft_lang_hir::{
    dialogue_application::HirAttachedContentApplicationFamily,
    expr::HirExprKind,
    identity::ItemId,
    item::{HirAttachedContentPresence, HirAttachedContentRole, HirItemKind},
    module::HirModule,
    source_index::{
        HirCallableAttachedContentSourcePart, HirCallableSourceOwner, HirCallableSourceRole,
        HirExprSourceRole, HirFlowSourceRole, HirItemSourceRole, HirSourcePresence, HirSourceQuery,
        HirSourceSite,
    },
};
use arcweft_lang_sema::{
    callable::{CheckedCallableSourceCategory, CheckedCallableSourceKey},
    effect_row::EffectRow,
    final_analysis::{CheckedExpressionResolution, FinalSemanticAnalysis},
    types::TypeKind,
};
use arcweft_lang_syntax::ast::common::TextRange;
use arcweft_source::SourceSpan;
use arcweft_verify_lsp::{LspPositionMapper, profile_hover};
use lsp_types::{Hover, HoverContents, MarkedString, Position};
use std::sync::Arc;

/// Computes hover text for the word under the cursor.
pub fn hover(
    profile: &LspProfile,
    document: &DocumentSnapshot,
    position: Position,
) -> Option<Hover> {
    let offset = document
        .line_index()
        .try_byte_offset_from_position(position)
        .ok()?;
    if let Some(hover) = attached_content_declaration_hover(profile, document, offset) {
        return Some(hover);
    }
    let word = word_at_position_range(document, position);
    if let Some((word, word_range)) = word.as_ref()
        && let Some(hover) = callable_effect_row_hover(profile, document, word, *word_range)
    {
        return Some(hover);
    }
    if let Some(hover) = crate::features::entry_roles::hover(profile, document, offset) {
        return Some(hover);
    }
    if let Some((word, _)) = word.as_ref()
        && let Some(hover) = dialogue_view_model_hover(profile, document, word)
    {
        return Some(hover);
    }
    if let Some(hover) = crate::features::nominal_types::hover(profile, document, offset) {
        return Some(hover);
    }
    if let Some(hover) = closure_effect_row_hover(profile, document, offset) {
        return Some(hover);
    }
    if let Some(hover) = dialogue_application_hover(profile, document, offset) {
        return Some(hover);
    }
    let (word, word_range) = word?;
    let expected_character_type = word
        .starts_with('.')
        .then(|| character_nominal_type_at(profile, document, word_range))
        .flatten();
    if let Some(text) = character_hover_markdown(profile, &word, expected_character_type.as_ref()) {
        return Some(Hover {
            contents: HoverContents::Scalar(MarkedString::String(text)),
            range: None,
        });
    }
    if let Some(hover) = dialogue_view_hover(profile, document, &word) {
        return Some(hover);
    }
    profile_hover(&profile.context(), &word)
}

fn attached_content_declaration_hover(
    profile: &LspProfile,
    document: &DocumentSnapshot,
    offset: usize,
) -> Option<Hover> {
    let (module, _) = accepted_module_and_analysis(profile, document)?;
    module.source_ordered_items().iter().find_map(|owner| {
        let item = module.resolve_item(*owner).ok()?;
        item.kind()
            .attached_content_callable_parameters()
            .find_map(|(callable_owner, attached)| {
                let source_range = source_range_for_query(
                    module.as_ref(),
                    HirSourceQuery::Item {
                        owner: *owner,
                        role: HirItemSourceRole::Callable(
                            HirCallableSourceRole::AttachedContent {
                                owner: callable_owner,
                                part: HirCallableAttachedContentSourcePart::Whole,
                            },
                        ),
                    },
                )?;
                if offset < source_range.start() || offset >= source_range.end() {
                    return None;
                }
                let binding = module.resolve_local(attached.binding()).ok()?.name().as_str();
                let role = match attached.role() {
                    HirAttachedContentRole::Inline => "InlineContent",
                    HirAttachedContentRole::Rich => "RichContent",
                    HirAttachedContentRole::Dialogue => "DialogueContent",
                };
                let (marker, suffix) = match attached.presence() {
                    HirAttachedContentPresence::Required => ("", "required"),
                    HirAttachedContentPresence::Optional => ("?", "optional"),
                    HirAttachedContentPresence::Defaulted { .. } => ("", "defaulted"),
                };
                let default = attached
                    .presence()
                    .default_value()
                    .map_or_else(String::new, |_| " = …".to_owned());
                let text = format!(
                    "attached content parameter\n\n`[{binding}{marker}: {role}{default}]` ({suffix})"
                );
                Some(Hover {
                    contents: HoverContents::Scalar(MarkedString::String(text)),
                    range: Some(
                        document
                            .line_index()
                            .range_from_byte_span(source_range.start(), source_range.end()),
                    ),
                })
            })
    })
}

fn dialogue_application_hover(
    profile: &LspProfile,
    document: &DocumentSnapshot,
    offset: usize,
) -> Option<Hover> {
    let (module, analysis) = accepted_module_and_analysis(profile, document)?;
    analysis
        .expressions()
        .filter_map(|(owner, checked)| {
            if owner.module() != module.module_id() {
                return None;
            }
            let HirExprKind::AttachedContentApplication(application) =
                module.resolve_expr(owner).ok()?.kind()
            else {
                return None;
            };
            if !matches!(
                application.family(),
                HirAttachedContentApplicationFamily::DialogueLine { .. }
            ) {
                return None;
            }
            let CheckedExpressionResolution::DialogueApplication { target, .. } =
                checked.resolution()
            else {
                return None;
            };
            let target_range = source_range_for_query(
                module.as_ref(),
                HirSourceQuery::Expr {
                    owner,
                    role: HirExprSourceRole::Target,
                },
            )?;
            if offset < target_range.start() || offset >= target_range.end() {
                return None;
            }
            let character = target
                .character()
                .exact()
                .map_or_else(|| "any character".to_owned(), |id| format!("@{}", id.as_str()));
            Some((target_range, character))
        })
        .min_by_key(|(range, _)| range.end() - range.start())
        .map(|(range, character)| Hover {
            contents: HoverContents::Scalar(MarkedString::String(format!(
                "CharacterDialogue content application\n\ncharacter: `{character}`\n\nresult: `DialogueLine`"
            ))),
            range: Some(
                document
                    .line_index()
                    .range_from_byte_span(range.start(), range.end()),
            ),
        })
}

fn character_nominal_type_at(
    profile: &LspProfile,
    document: &DocumentSnapshot,
    word_range: TextRange,
) -> Option<TypeKind> {
    let (module, analysis) = accepted_module_and_analysis(profile, document)?;
    analysis
        .expressions()
        .filter(|(id, _)| {
            source_range_for_query(
                module.as_ref(),
                HirSourceQuery::Expr {
                    owner: *id,
                    role: HirExprSourceRole::Whole,
                },
            )
            .is_some_and(|range| {
                range.start() <= word_range.start() && word_range.end() <= range.end()
            })
        })
        .filter_map(|(id, checked)| {
            let range = source_range_for_query(
                module.as_ref(),
                HirSourceQuery::Expr {
                    owner: id,
                    role: HirExprSourceRole::Whole,
                },
            )?;
            let ty = checked.value_type()?;
            ty.character_nominal()
                .is_some()
                .then(|| (range.end() - range.start(), ty.clone()))
        })
        .min_by_key(|(span, _)| *span)
        .map(|(_, ty)| ty)
}

fn dialogue_view_hover(
    profile: &LspProfile,
    document: &DocumentSnapshot,
    word: &str,
) -> Option<Hover> {
    if let Some(hover) = dialogue_view_model_hover(profile, document, word) {
        return Some(hover);
    }
    for model in dialogue_view_types(profile, Some(document)) {
        if let Some((field, ty)) = arcweft_lang_sema::dialogue_view::dialogue_character_fields()
            .into_iter()
            .find(|(field, _)| *field == word)
        {
            return Some(Hover {
                contents: HoverContents::Scalar(MarkedString::String(format!(
                    "DialogueCharacter.{field}: {ty}\n\nRuntime-supplied nested Character field."
                ))),
                range: None,
            });
        }
        if let Some((field, ty)) = arcweft_lang_sema::dialogue_view::dialogue_view_fields()
            .into_iter()
            .find(|(field, _)| *field == word)
        {
            return Some(Hover {
                contents: HoverContents::Scalar(MarkedString::String(format!(
                    "{}.{}: {ty}\n\nRuntime-supplied dialogue View field.",
                    model.name, field
                ))),
                range: None,
            });
        }
    }
    None
}

fn dialogue_view_model_hover(
    profile: &LspProfile,
    document: &DocumentSnapshot,
    word: &str,
) -> Option<Hover> {
    let model = dialogue_view_types(profile, Some(document))
        .into_iter()
        .find(|model| model.name == word)?;
    Some(Hover {
        contents: HoverContents::Scalar(MarkedString::String(format!(
            "Dialogue View input model\n\n{}",
            model.declaration()
        ))),
        range: None,
    })
}

fn closure_effect_row_hover(
    profile: &LspProfile,
    document: &DocumentSnapshot,
    offset: usize,
) -> Option<Hover> {
    let (module, analysis) = accepted_module_and_analysis(profile, document)?;
    let target = closure_effect_hover_target(module.as_ref(), analysis.as_ref(), offset)?;
    let effects = analysis
        .checked_callables()
        .closure_at_source(&target.source)
        .ok()?;
    Some(Hover {
        contents: HoverContents::Scalar(MarkedString::String(checked_effect_hover_text(
            "closure expression",
            effects,
        ))),
        range: Some(
            document
                .line_index()
                .range_from_byte_span(target.header_range.start(), target.header_range.end()),
        ),
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ClosureEffectHoverTarget {
    source: SourceSpan,
    header_range: TextRange,
}

fn closure_effect_hover_target(
    module: &HirModule,
    analysis: &FinalSemanticAnalysis,
    offset: usize,
) -> Option<ClosureEffectHoverTarget> {
    analysis
        .expressions()
        .filter_map(|(id, _)| {
            if id.module() != module.module_id()
                || !matches!(
                    module.resolve_expr(id).ok()?.kind(),
                    HirExprKind::Closure(_)
                )
            {
                return None;
            }
            let lookup = module
                .source_site(
                    module.provenance().source_identity(),
                    HirSourceQuery::Expr {
                        owner: id,
                        role: HirExprSourceRole::Whole,
                    },
                )
                .ok()?;
            let HirSourcePresence::Present(HirSourceSite::Span(source)) = lookup.presence() else {
                return None;
            };
            let whole = TextRange::new(source.range().start(), source.range().end());
            let body = source_range_for_query(
                module,
                HirSourceQuery::Expr {
                    owner: id,
                    role: HirExprSourceRole::Body,
                },
            )?;
            let header_range = TextRange::new(whole.start(), body.start());
            if offset < header_range.start() || offset >= header_range.end() {
                return None;
            }
            Some(ClosureEffectHoverTarget {
                source: source.clone(),
                header_range,
            })
        })
        .min_by_key(|target| target.header_range.end() - target.header_range.start())
}

fn callable_effect_row_hover(
    profile: &LspProfile,
    document: &DocumentSnapshot,
    word: &str,
    word_range: TextRange,
) -> Option<Hover> {
    let (module, analysis) = accepted_module_and_analysis(profile, document)?;
    let callable = callable_at_word(module.as_ref(), word, word_range)?;
    let effects = callable.effects(&analysis)?;
    Some(Hover {
        contents: HoverContents::Scalar(MarkedString::String(checked_effect_hover_text(
            word, &effects,
        ))),
        range: Some(
            document
                .line_index()
                .range_from_byte_span(word_range.start(), word_range.end()),
        ),
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum CallableEffectOwner {
    Flow(ItemId),
    CheckedCallable(CheckedCallableSourceKey),
}

impl CallableEffectOwner {
    fn effects(self, analysis: &FinalSemanticAnalysis) -> Option<EffectRow> {
        match self {
            Self::Flow(owner) => Some(EffectRow::closed(analysis.item(owner)?.effects().clone())),
            Self::CheckedCallable(source) => Some(
                analysis
                    .checked_callables()
                    .callable_at_source(&source)
                    .ok()?
                    .exposed_row()
                    .clone(),
            ),
        }
    }
}

fn callable_at_word(
    module: &HirModule,
    word: &str,
    word_range: TextRange,
) -> Option<CallableEffectOwner> {
    module.source_ordered_items().iter().find_map(|owner| {
        let item = module.resolve_item(*owner).ok()?;
        let (name, role) = match item.kind() {
            HirItemKind::Flow(flow) => (
                flow.identity().name()?.as_str(),
                HirItemSourceRole::Flow(HirFlowSourceRole::Name),
            ),
            HirItemKind::Function(function) => (
                function.name().resolved()?.as_str(),
                HirItemSourceRole::Callable(HirCallableSourceRole::Name {
                    owner: HirCallableSourceOwner::Item,
                }),
            ),
            _ => return None,
        };
        if name != word {
            return None;
        }
        let lookup = module
            .source_site(
                module.provenance().source_identity(),
                HirSourceQuery::Item {
                    owner: *owner,
                    role,
                },
            )
            .ok()?;
        let HirSourcePresence::Present(HirSourceSite::Span(span)) = lookup.presence() else {
            return None;
        };
        let range = TextRange::new(span.range().start(), span.range().end());
        (range.start() <= word_range.start() && word_range.end() <= range.end()).then(|| match item
            .kind()
        {
            HirItemKind::Flow(_) => CallableEffectOwner::Flow(*owner),
            HirItemKind::Function(_) => CallableEffectOwner::CheckedCallable(
                CheckedCallableSourceKey::from_span(CheckedCallableSourceCategory::Name, span),
            ),
            _ => unreachable!("callable kind was filtered above"),
        })
    })
}

fn accepted_module_and_analysis(
    profile: &LspProfile,
    document: &DocumentSnapshot,
) -> Option<(Arc<HirModule>, Arc<FinalSemanticAnalysis>)> {
    let accepted = profile.accepted_environment()?;
    let semantic = accepted.analysis()?;
    let project = accepted.project();
    let module =
        Arc::clone(project.hir_for_open_document(document.uri(), document.source_document())?);
    Some((module, Arc::clone(semantic.final_analysis())))
}

fn source_range_for_query(module: &HirModule, query: HirSourceQuery) -> Option<TextRange> {
    let lookup = module
        .source_site(module.provenance().source_identity(), query)
        .ok()?;
    let HirSourcePresence::Present(HirSourceSite::Span(span)) = lookup.presence() else {
        return None;
    };
    Some(TextRange::new(span.range().start(), span.range().end()))
}

fn checked_effect_hover_text(label: &str, effects: &EffectRow) -> String {
    let effects = effects.display_label();
    format!("checked effects for `{label}`\n\neffects: {effects}")
}

fn word_at_position_range(
    document: &DocumentSnapshot,
    position: Position,
) -> Option<(String, TextRange)> {
    let offset = document
        .line_index()
        .try_byte_offset_from_position(position)
        .ok()?;
    let text = document.text();
    let start = text[..offset]
        .char_indices()
        .rev()
        .find_map(|(index, ch)| (!is_symbol_char(ch)).then_some(index + ch.len_utf8()))
        .unwrap_or(0);
    let end = text[offset..]
        .char_indices()
        .find_map(|(index, ch)| (!is_symbol_char(ch)).then_some(offset + index))
        .unwrap_or(text.len());
    (start < end).then(|| (text[start..end].to_owned(), TextRange::new(start, end)))
}

fn is_symbol_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '@' | ':' | '-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        positions::PositionEncoding,
        test_support::{TestProject, agent_source},
    };
    use arcweft_lang_sema::effects::EffectSet;

    #[test]
    fn hover_describes_distinct_closed_flow_and_function_effect_rows() {
        let source = r"
extern capability fixture_filesystem {
    fn read() -> Unit effects { fs.read }
}

fn load_story() -> Unit
effects { fs.read }
{
    let _observed = fixture_filesystem.read()
    ()
}

flow @flow.opening opening
effects { network.request }
{}
";
        let fixture = accepted_effect_hover_fixture("effect-row-hover", source);
        fixture.assert_callable("opening\n", "network.request");
        fixture.assert_callable("load_story", "fs.read");
    }

    #[test]
    fn hover_describes_inferred_function_effect_row() {
        let source = r"
extern capability fixture_filesystem {
    fn read() -> Unit effects { fs.read }
}

fn load_story() -> Unit
{
    fixture_filesystem.read()
    ()
}
";
        accepted_effect_hover_fixture("inferred-effect-row-hover", source)
            .assert_callable("load_story", "fs.read");
    }

    #[test]
    fn hover_describes_typed_attached_content_presence_and_role() {
        let authored = r#"
fn required(seed: DialogueContent)[body: InlineContent] -> DialogueContent { body }
fn optional(seed: DialogueContent)[body?: RichContent] -> DialogueContent { seed }
fn defaulted()[body: DialogueContent = defaulted()] -> DialogueContent { body }
"#;
        let fixture = accepted_effect_hover_fixture("attached-content-hover", authored);
        let source = fixture.document.text();
        for (authored, spelling, expected) in [
            ("[body: InlineContent]", "[body: InlineContent]", "required"),
            ("[body?: RichContent]", "[body?: RichContent]", "optional"),
            (
                "[body: DialogueContent = defaulted()]",
                "[body: DialogueContent = …]",
                "defaulted",
            ),
        ] {
            let offset = source.find(authored).expect("attached declaration span");
            let position = fixture
                .document
                .line_index()
                .position_from_byte_offset(offset + 1);
            let attached_hover = hover(&fixture.profile, &fixture.document, position)
                .expect("attached-content hover");
            match attached_hover.contents {
                HoverContents::Scalar(MarkedString::String(text)) => {
                    assert!(
                        text.contains(spelling),
                        "unexpected {expected} hover: {text}"
                    );
                    assert!(text.contains(&format!("({expected})")));
                }
                other => panic!("unexpected hover contents: {other:?}"),
            }
        }
    }

    #[test]
    fn callable_effect_row_hover_ignores_body_name_references() {
        let source = r"
extern capability fixture_filesystem {
    fn read() -> Unit effects { fs.read }
}

fn load_story() -> Unit
effects { fs.read }
{
    fixture_filesystem.read()
    ()
}

fn invoke_story() -> Unit
effects { fs.read }
{
    let _body = load_story()
    ()
}
";
        let fixture = accepted_effect_hover_fixture("effect-row-body-hover", source);
        let source = fixture.document.text();
        let document = &fixture.document;
        let offset = source.rfind("load_story").expect("body call offset");
        let position = document.line_index().position_from_byte_offset(offset);
        let (word, word_range) =
            word_at_position_range(document, position).expect("body call word");

        assert!(
            callable_effect_row_hover(&fixture.profile, document, &word, word_range).is_none(),
            "body call references must not be treated as callable declarations"
        );
    }

    #[test]
    fn closure_hover_is_limited_to_the_header_and_uses_the_inferred_row() {
        for binding in ["later", "later: (Unit) -> Unit effects { fs.read }"] {
            let source = format!(
                r"
extern capability fixture_filesystem {{
    fn read() -> Unit effects {{ fs.read }}
}}
fn retain_callback() -> Unit effects {{}} {{
    let {binding} = |_unit: Unit| -> Unit {{ () }}
    ()
}}
"
            );
            let fixture = accepted_effect_hover_fixture("closure-hover", &source);
            let start = source.find("|_unit").unwrap();
            let body = source.find("{ () }").unwrap();
            let (module, analysis) =
                accepted_module_and_analysis(&fixture.profile, &fixture.document).unwrap();
            let target = closure_effect_hover_target(&module, &analysis, start + 1).unwrap();
            assert_eq!(target.header_range, TextRange::new(start, body));
            let checked = analysis
                .checked_callables()
                .closure_at_source(&target.source)
                .unwrap();
            assert!(checked.is_empty());
            let hovered = fixture.hover_at(start + 1, target.header_range);
            assert!(hovered.contains(&checked.display_label()), "{hovered}");
            for offset in [body, body + 2, body + 5] {
                assert!(
                    closure_effect_row_hover(&fixture.profile, &fixture.document, offset).is_none()
                );
            }
        }
    }

    struct EffectHoverFixture {
        _project: TestProject,
        profile: LspProfile,
        document: DocumentSnapshot,
    }

    impl EffectHoverFixture {
        #[track_caller]
        fn hover_at(&self, offset: usize, range: TextRange) -> String {
            let index = self.document.line_index();
            let result = hover(
                &self.profile,
                &self.document,
                index.position_from_byte_offset(offset),
            )
            .unwrap();
            assert_eq!(
                result.range,
                Some(index.range_from_byte_span(range.start(), range.end()))
            );
            let HoverContents::Scalar(MarkedString::String(text)) = result.contents else {
                panic!("expected effect hover")
            };
            text
        }

        #[track_caller]
        fn assert_callable(&self, anchor: &str, effect: &str) {
            let start = self.document.text().find(anchor).unwrap();
            let name = anchor.trim_end();
            let range = TextRange::new(start, start + name.len());
            let (module, analysis) =
                accepted_module_and_analysis(&self.profile, &self.document).unwrap();
            let target = callable_at_word(&module, name, range).unwrap();
            let expected = EffectSet::from_labels([effect]).unwrap();
            let checked = target.effects(&analysis).unwrap();
            assert_eq!(checked.closed_value(), Some(expected));
            let text = self.hover_at(start, range);
            assert!(text.contains(name), "{text}");
            assert!(text.contains(&checked.display_label()), "{text}");
        }
    }

    fn accepted_effect_hover_fixture(label: &str, authored: &str) -> EffectHoverFixture {
        let project = TestProject::new(label);
        project.write(
            "arcw.toml",
            &format!("{}adapter = \"native-file\"\n", TestProject::AGENT_MANIFEST),
        );
        let (profile, document) =
            project.open_agent(&agent_source(authored), PositionEncoding::Utf16);
        assert!(
            profile.diagnostics().is_empty(),
            "{:?}",
            profile.diagnostics()
        );
        EffectHoverFixture {
            _project: project,
            profile,
            document,
        }
    }
}
