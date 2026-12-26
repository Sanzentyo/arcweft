use crate::documents::DocumentSnapshot;
use crate::features::dialogue_view_metadata::dialogue_view_types;
use crate::profiles::LspProfile;
use arcweft_character::manifest::{CharacterManifest, CharacterPart, CharacterVariant};
use arcweft_lang_sema::types::TypeKind;
use arcweft_lang_syntax::attachment::{
    AttachedExpressionNode, AttachedStyleBody, AttachedStyleExpression, AttachedStyleMember,
    TypedItemNode,
};
use arcweft_lang_syntax::expressions::{
    ExpressionComponentRole as Role, ExpressionProjection, SyntaxCallArgumentPart,
    SyntaxCallArgumentProjection,
};
use arcweft_source::SourceRange;
use arcweft_verify_lsp::{LspPositionMapper, profile_completions};
use arcweft_view::style::ViewPropertyKind;
use lsp_types::{CompletionItem, CompletionItemKind, Documentation, Position, TextEdit};
use std::collections::BTreeSet;

/// Computes completion items from resolved adapter, runtime-host, and character facts.
pub fn completions(
    profile: &LspProfile,
    document: Option<&DocumentSnapshot>,
) -> Vec<CompletionItem> {
    let mut seen_accepted_nominal_labels = BTreeSet::new();
    let accepted_nominals = document
        .map(|document| crate::features::nominal_types::completions(profile, document))
        .unwrap_or_default()
        .into_iter()
        .filter(|item| seen_accepted_nominal_labels.insert(item.label.clone()))
        .collect::<Vec<_>>();
    let mut items = accepted_nominals;
    items.extend(
        profile_completions(&profile.context())
            .into_iter()
            .filter(|item| !seen_accepted_nominal_labels.contains(item.label.as_str())),
    );
    items.extend(crate::features::entry_roles::callable_completions(profile));
    items.extend(character_metadata_completions(profile));
    items.extend(enum_variant_completions(profile));
    items.extend(dialogue_view_completions(profile, document));
    dedup_completion_items(items)
}

/// Computes position-sensitive completion items for an open document.
pub fn completions_at(
    profile: &LspProfile,
    document: Option<&DocumentSnapshot>,
    position: Position,
) -> Vec<CompletionItem> {
    let Some(document) = document else {
        return completions(profile, None);
    };
    let Ok(offset) = document
        .line_index()
        .try_byte_offset_from_position(position)
    else {
        return Vec::new();
    };
    let style = style_transition_completions(document, offset);
    if !style.is_empty() {
        return style;
    }
    if let Some(interpolation) = dialogue_interpolation_completion(document, offset) {
        return vec![interpolation];
    }
    let mut items = completions(profile, Some(document));
    items.extend(crate::features::nominal_types::contextual_completions(
        profile, document, offset,
    ));
    dedup_completion_items(items)
}

/// A lone hash in a dialogue text node starts a new interpolation. Restrict
/// replacement to that token in the open revision, including after non-BMP text.
fn dialogue_interpolation_completion(
    document: &DocumentSnapshot,
    offset: usize,
) -> Option<CompletionItem> {
    let start = offset.checked_sub('#'.len_utf8())?;
    if document.text().get(start..offset)? != "#" {
        return None;
    }
    let parsed = document.parsed_source();
    let parent = parsed
        .root_syntax()
        .rowan()
        .token_at_offset(u32::try_from(start).ok()?.into())
        .right_biased()?
        .parent()?;
    let owner = parsed.bind_rowan(&parent).ok()?;
    if owner.kind() != arcweft_lang_syntax::grammar::SyntaxKind::DialogueText {
        return None;
    }
    let insertion = "#[名前]";
    Some(CompletionItem {
        label: insertion.to_owned(),
        kind: Some(CompletionItemKind::TEXT),
        detail: Some("Dialogue interpolation · #[名前]さん".to_owned()),
        text_edit: Some(
            TextEdit::new(
                document.line_index().range_from_byte_span(start, offset),
                insertion.to_owned(),
            )
            .into(),
        ),
        ..CompletionItem::default()
    })
}

fn style_transition_completions(document: &DocumentSnapshot, offset: usize) -> Vec<CompletionItem> {
    let Some(range) = document.parsed_source().items().ok().and_then(|items| {
        items.into_iter().find_map(|item| {
            let TypedItemNode::Style(style) = item else {
                return None;
            };
            contains_cursor(style.source_span().range(), offset).then_some(())?;
            style_operand_at(style.semantics().ok()?.body(), document.text(), offset)
        })
    }) else {
        return Vec::new();
    };
    let range = document
        .line_index()
        .range_from_byte_span(range.start(), range.end());
    ViewPropertyKind::ALL
        .iter()
        .filter(|property| property.is_transitionable())
        .map(|property| {
            let label = format!(".{}", property.source_name());
            CompletionItem {
                label: label.clone(),
                kind: Some(CompletionItemKind::PROPERTY),
                detail: Some("Style transition property".to_owned()),
                text_edit: Some(
                    TextEdit {
                        range,
                        new_text: label,
                    }
                    .into(),
                ),
                ..CompletionItem::default()
            }
        })
        .collect()
}

fn style_operand_at(body: &AttachedStyleBody, source: &str, offset: usize) -> Option<SourceRange> {
    let in_value =
        |value: &AttachedStyleExpression| transition_operand_at(value.authored()?, source, offset);
    contains_cursor(body.source_span().range(), offset).then_some(())?;
    body.members().iter().find_map(|member| match member {
        AttachedStyleMember::Token(token) => in_value(token.value()),
        AttachedStyleMember::Rule(rule) => rule
            .body()
            .declarations()
            .iter()
            .find_map(|property| in_value(property.value())),
        AttachedStyleMember::Environment(environment) => {
            style_operand_at(environment.body(), source, offset)
        }
        AttachedStyleMember::Error { .. } => None,
    })
}

fn transition_operand_at(
    expression: &AttachedExpressionNode,
    source: &str,
    offset: usize,
) -> Option<SourceRange> {
    contains_cursor(expression.whole_source_span().range(), offset).then_some(())?;
    if let ExpressionProjection::Call(call) = expression.projection()
        && let Some(call) = call.parenthesized()
        && let Some(callee) = expression
            .component(Role::CallCallee)
            .map(|span| span.range())
        && source.get(callee.start()..callee.end()) == Some("transition")
    {
        if call.arguments().is_empty() {
            let open = expression
                .component(Role::CallArgumentListOpen)?
                .range()
                .end();
            let close = expression
                .component(Role::CallArgumentListClose)
                .or_else(|| expression.component(Role::CallArgumentListRecoveryEnd))?
                .range()
                .start();
            return (open..=close)
                .contains(&offset)
                .then_some(SourceRange::new(offset, offset));
        }
        return call
            .arguments()
            .iter()
            .enumerate()
            .find_map(|(index, argument)| {
                match argument {
                    SyntaxCallArgumentProjection::Positional { .. } if index == 0 => {}
                    SyntaxCallArgumentProjection::Named { name: Ok(name), .. }
                        if name.as_str() == "property" => {}
                    _ => return None,
                }
                let range = expression
                    .component(Role::CallArgument {
                        argument: u16::try_from(index).ok()?,
                        part: SyntaxCallArgumentPart::Value,
                    })?
                    .range();
                contains_cursor(range, offset).then_some(range)
            });
    }
    expression.children().iter().find_map(|child| {
        contains_cursor(child.source_span().range(), offset).then_some(())?;
        transition_operand_at(&child.authored_semantic().ok()??, source, offset)
    })
}

fn contains_cursor(range: SourceRange, offset: usize) -> bool {
    (range.start()..=range.end()).contains(&offset)
}

fn dialogue_view_completions(
    profile: &LspProfile,
    document: Option<&DocumentSnapshot>,
) -> Vec<CompletionItem> {
    dialogue_view_types(profile, document)
        .into_iter()
        .flat_map(|model| {
            let declaration = model.declaration();
            let mut items = vec![CompletionItem {
                label: model.name.clone(),
                kind: Some(CompletionItemKind::STRUCT),
                detail: Some(declaration.clone()),
                documentation: Some(Documentation::String(format!(
                    "Dialogue View input model.\n\n{declaration}"
                ))),
                ..CompletionItem::default()
            }];
            items.extend(
                arcweft_lang_sema::dialogue_view::dialogue_view_fields().map(|(field, ty)| {
                    CompletionItem {
                        label: field.to_owned(),
                        kind: Some(CompletionItemKind::FIELD),
                        detail: Some(format!("{}.{}: {}", model.name, field, ty.source_label())),
                        documentation: Some(Documentation::String(format!(
                            "Runtime-supplied `{}` field of dialogue View model `{}`.",
                            field, model.name
                        ))),
                        ..CompletionItem::default()
                    }
                }),
            );
            items.extend(
                arcweft_lang_sema::dialogue_view::dialogue_character_fields().map(|(field, ty)| {
                    CompletionItem {
                        label: field.to_owned(),
                        kind: Some(CompletionItemKind::FIELD),
                        detail: Some(format!("DialogueCharacter.{field}: {}", ty.source_label())),
                        documentation: Some(Documentation::String(format!(
                            "Runtime-supplied `{field}` field of the nested dialogue Character."
                        ))),
                        ..CompletionItem::default()
                    }
                }),
            );
            items
        })
        .collect()
}

fn character_metadata_completions(profile: &LspProfile) -> Vec<CompletionItem> {
    profile
        .characters()
        .manifests()
        .flat_map(|manifest| {
            let mut items = vec![character_completion(manifest)];
            items.extend(manifest.looks().iter().map(|look| CompletionItem {
                label: format!(".{}", look.id().as_str()),
                kind: Some(CompletionItemKind::ENUM_MEMBER),
                detail: Some(format!(
                    "{}.{}",
                    TypeKind::character_look(manifest.character().clone()).source_label(),
                    look.id().as_str()
                )),
                documentation: Some(Documentation::String(format!(
                    "Look `{}` for `{}`.\n{}",
                    look.id(),
                    manifest.character(),
                    look
                        .selections()
                        .iter()
                        .map(|selection| format!(
                            "- {} = {}",
                            selection.part(),
                            selection.variant()
                        ))
                        .collect::<Vec<_>>()
                        .join("\n")
                ))),
                filter_text: Some(format!(".{}", look.id().as_str())),
                insert_text: Some(format!(".{}", look.id().as_str())),
                ..CompletionItem::default()
            }));
            items.extend(
                manifest
                    .parts()
                    .iter()
                    .map(|part| part_completion(manifest, part)),
            );
            items.extend(manifest.parts().iter().flat_map(|part| {
                part.variants()
                    .iter()
                    .map(move |variant| variant_completion(manifest, part, variant))
            }));
            items
        })
        .collect()
}

fn character_completion(manifest: &CharacterManifest) -> CompletionItem {
    CompletionItem {
        label: format!("@{}", manifest.character().as_str()),
        kind: Some(CompletionItemKind::CLASS),
        detail: Some(".awchar character".to_owned()),
        documentation: Some(Documentation::String(format!(
            "Character package `{}`\ncanvas: {}x{}\nanchor: {},{}\ndefault look: {}",
            manifest.character(),
            manifest.canvas().width(),
            manifest.canvas().height(),
            manifest.anchor().x(),
            manifest.anchor().y(),
            manifest.default_look()
        ))),
        filter_text: Some(manifest.character().as_str().to_owned()),
        insert_text: Some(format!("@{}", manifest.character().as_str())),
        ..CompletionItem::default()
    }
}

fn part_completion(manifest: &CharacterManifest, part: &CharacterPart) -> CompletionItem {
    CompletionItem {
        label: format!(".{}", part.id().as_str()),
        kind: Some(CompletionItemKind::PROPERTY),
        detail: Some(format!(
            "{}.{}",
            TypeKind::character_part(manifest.character().clone()).source_label(),
            part.id().as_str()
        )),
        documentation: Some(Documentation::String(format!(
            "Part `{}` for `{}` with {} variant(s).",
            part.id(),
            manifest.character(),
            part.variants().len()
        ))),
        filter_text: Some(format!(".{}", part.id().as_str())),
        insert_text: Some(format!(".{}", part.id().as_str())),
        ..CompletionItem::default()
    }
}

fn variant_completion(
    manifest: &CharacterManifest,
    part: &CharacterPart,
    variant: &CharacterVariant,
) -> CompletionItem {
    CompletionItem {
        label: format!(".{}", variant.id().as_str()),
        kind: Some(CompletionItemKind::ENUM_MEMBER),
        detail: Some(format!(
            "{}.{}",
            TypeKind::character_variant(manifest.character().clone(), part.id().clone())
                .source_label(),
            variant.id().as_str()
        )),
        documentation: Some(Documentation::String(variant_documentation(part, variant))),
        filter_text: Some(format!(".{}", variant.id().as_str())),
        insert_text: Some(format!(".{}", variant.id().as_str())),
        ..CompletionItem::default()
    }
}

fn variant_documentation(part: &CharacterPart, variant: &CharacterVariant) -> String {
    let rect = variant.rect();
    let mut lines = vec![format!(
        "Variant `{}.{}`\nasset: {}\nrect: {},{} {}x{}\nz: {}",
        part.id(),
        variant.id(),
        variant.asset().as_str(),
        rect.x(),
        rect.y(),
        rect.width(),
        rect.height(),
        part.z()
    )];
    if let Some(source) = variant.source_layer() {
        lines.push(format!(
            "source PSD layer: {} / {} (#{})",
            source.group(),
            source.layer(),
            source.index()
        ));
    }
    lines.join("\n")
}

fn enum_variant_completions(profile: &LspProfile) -> Vec<CompletionItem> {
    let Some(accepted) = profile.accepted_environment() else {
        return Vec::new();
    };
    let Some(world) = accepted.registered_world() else {
        return Vec::new();
    };
    world
        .environment()
        .typecheck_env()
        .enum_variant_sets()
        .into_iter()
        .flat_map(|(ty, variants)| {
            let ty_label = ty.source_label();
            variants.into_iter().map(move |variant| {
                let label = format!(".{variant}");
                let qualified = format!("{ty_label}.{variant}");
                CompletionItem {
                    label: label.clone(),
                    kind: Some(CompletionItemKind::ENUM_MEMBER),
                    detail: Some(qualified.clone()),
                    documentation: Some(Documentation::String(format!(
                        "Short enum variant for `{qualified}` when `{ty_label}` is expected."
                    ))),
                    filter_text: Some(label.clone()),
                    insert_text: Some(label),
                    ..CompletionItem::default()
                }
            })
        })
        .collect()
}

fn dedup_completion_items(items: Vec<CompletionItem>) -> Vec<CompletionItem> {
    let mut seen = BTreeSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert((item.label.clone(), item.detail.clone())))
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::documents::DocumentStore;
    use crate::positions::PositionEncoding;
    use arcweft_adapter_context::capabilities::RuntimeHostRunnerKind;
    use arcweft_verify_lsp::LspPositionMapper;
    use arcweft_view::style::ViewPropertyKind;
    use lsp_types::{CompletionTextEdit, DidOpenTextDocumentParams, TextDocumentItem};

    use super::{LspProfile, completions_at, enum_variant_completions};

    #[test]
    fn bracketed_name_completion_replaces_only_the_hash_in_dialogue_text() {
        let profile = LspProfile::default_for_runner(RuntimeHostRunnerKind::Native);
        for (line, should_offer) in [
            ("alice: 🌅 #", true),
            ("alice()[🌅 # ]", true),
            ("alice: #strong()[🌅 # ]", true),
            ("alice: #raw()[🌅 # ]", false),
            (r#"let s = "🌅 #""#, false),
        ] {
            let text = format!("flow main() {{\n    {line}\n}}\n");
            let start = text.rfind('#').unwrap();
            let offset = start + 1;
            let utf16 = text[..start]
                .rsplit_once('\n')
                .unwrap()
                .1
                .encode_utf16()
                .count();
            let document = DocumentStore::default()
                .open(
                    DidOpenTextDocumentParams {
                        text_document: TextDocumentItem {
                            uri: "file:///interpolation.arcw".parse().unwrap(),
                            language_id: "arcweft".to_owned(),
                            version: 1,
                            text,
                        },
                    },
                    PositionEncoding::Utf16,
                )
                .unwrap();
            let items = completions_at(
                &profile,
                Some(&document),
                document.line_index().position_from_byte_offset(offset),
            );
            let item = items.iter().find(|item| item.label == "#[名前]");
            assert_eq!(item.is_some(), should_offer, "{line}");
            if let Some(item) = item {
                let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else {
                    panic!("missing text edit for {line}");
                };
                let column = u32::try_from(utf16).unwrap();
                assert_eq!(edit.range.start, lsp_types::Position::new(1, column));
                assert_eq!(edit.range.end, lsp_types::Position::new(1, column + 1));
                assert_eq!(edit.new_text, "#[名前]");
            }
        }
    }

    #[test]
    fn style_transition_completes_typed_positional_and_named_operands() {
        let profile = LspProfile::default_for_runner(RuntimeHostRunnerKind::Native);
        for (expression, cursor) in [
            ("transition()", "transition("),
            ("transition(.op, 120ms)", "transition(.op"),
            (
                "transition(duration = 120ms, property = .op)",
                "property = .op",
            ),
        ] {
            let text = format!("style demo {{ Button {{ transition = [{expression}] }} }}");
            let offset = text.find(cursor).unwrap() + cursor.len();
            let document = DocumentStore::default()
                .open(
                    DidOpenTextDocumentParams {
                        text_document: TextDocumentItem {
                            uri: "file:///style_completion.arcw".parse().unwrap(),
                            language_id: "arcweft".to_owned(),
                            version: 1,
                            text,
                        },
                    },
                    PositionEncoding::Utf16,
                )
                .unwrap();
            let items = completions_at(
                &profile,
                Some(&document),
                document.line_index().position_from_byte_offset(offset),
            );
            let expected: Vec<_> = ViewPropertyKind::ALL
                .iter()
                .filter(|property| property.is_transitionable())
                .map(|property| format!(".{}", property.source_name()))
                .collect();
            assert_eq!(
                items
                    .iter()
                    .map(|item| item.label.clone())
                    .collect::<Vec<_>>(),
                expected,
                "{expression}"
            );
            let item = items
                .iter()
                .find(|item| item.label == ".background_color")
                .unwrap();
            let Some(CompletionTextEdit::Edit(edit)) = &item.text_edit else {
                panic!("ordinary text edit")
            };
            let start = if cursor.ends_with(".op") {
                offset - ".op".len()
            } else {
                offset
            };
            assert_eq!(
                edit.range,
                document.line_index().range_from_byte_span(start, offset)
            );
            assert_eq!(edit.new_text, ".background_color");
        }
    }

    #[test]
    fn enum_variants_are_not_reconstructed_before_semantic_acceptance() {
        let profile = LspProfile::default_for_runner(RuntimeHostRunnerKind::Native);
        assert!(enum_variant_completions(&profile).is_empty());
    }
}
