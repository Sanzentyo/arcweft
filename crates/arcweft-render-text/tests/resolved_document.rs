use arcweft_character::id::CharacterId;
use arcweft_core::effect::RuntimeArtifactFingerprint;
use arcweft_core::value::RuntimeDialogueContentValue;
use arcweft_core::{plan::RuntimeLineId, runtime_id::RuntimeDialogueValueSlotId};
use arcweft_dialogue::{InlineFailurePolicy, InlineFailureSelection};
use arcweft_id::TextKey;
use arcweft_id::view::ViewId;
use arcweft_render_text::{
    LanguageTag, ResolvedTextDocument, ResolvedTextRun, ResolvedTextRunSource, ResolvedTextStyle,
    RuntimeLineContext, TextColor, TextDocumentRevision, TextFontFamily, TextResolveError,
    TextStyleCascade, TextWeight, resolve_document, resolve_frame_with_template,
    resolve_stage_document,
};
use arcweft_source::{ProductSourceRef, SourceDocument, SourceDocumentId, SourceName};
use arcweft_text_model::{
    CharacterDialoguePresentationConfig, CheckedLength, DialogueContentFragmentTemplate,
    DialogueContentSpec, DialoguePresentationCharacter, Milli, RichTextColor, RichTextControl,
    RichTextDocument, RichTextFontFamily, RichTextInlineDirection, RichTextLayoutUpdate,
    RichTextNode, RichTextPresentation, RichTextPresentationStyle, RichTextRange,
    RichTextRubyPosition, RichTextStyle, RichTextWritingMode,
};

mod support;

#[test]
fn shaping_language_uses_the_shared_canonical_locale_owner() {
    let language = LanguageTag::new("zh-hant-tw").unwrap();
    assert_eq!(language.as_str(), "zh-Hant-TW");
    assert_eq!(language.locale_tag().as_str(), "zh-Hant-TW");
    assert_eq!(LanguageTag::new("de-de").unwrap().as_str(), "de-DE");
    assert!(LanguageTag::new("e").is_err());
    assert!(LanguageTag::new("en-abcdefghi").is_err());
    assert!(LanguageTag::new("é-JP").is_err());
    assert!(serde_json::from_str::<LanguageTag>("\"zh-hant-tw\"").is_err());
}

fn style() -> ResolvedTextStyle {
    ResolvedTextStyle::new(vec![TextFontFamily::SansSerif], 20_000, 27_000)
        .expect("valid test style")
}

fn source_ref() -> ProductSourceRef {
    let source = SourceDocument::try_new(
        SourceDocumentId::try_new("render-text-resolved-document-test").expect("document ID"),
        SourceName::Memory,
        "resolved document test",
    )
    .expect("test document");
    ProductSourceRef::try_for_identity(source.identity()).expect("product source identity")
}

fn context() -> RuntimeLineContext {
    RuntimeLineContext::new(
        Vec::new(),
        DialoguePresentationCharacter {
            id: CharacterId::try_new("character.narrator").expect("character identity"),
            display_name: "Narrator".to_owned(),
        },
        CharacterDialoguePresentationConfig::standalone(
            ViewId::try_new("view.resolved-document.test").expect("View identity"),
            InlineFailurePolicy::FailLine,
        ),
        Vec::new(),
    )
}

struct TestLine {
    spec: DialogueContentSpec,
    template: DialogueContentFragmentTemplate,
}

fn line(nodes: Vec<RichTextNode>) -> TestLine {
    let template = DialogueContentFragmentTemplate::try_new_canonical(
        arcweft_core::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0).unwrap(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        RichTextDocument::new(nodes),
    )
    .expect("test dialogue template");
    let spec = DialogueContentSpec::try_new(
        RuntimeLineId::canonical("resolved.document.test").expect("canonical test line"),
        arcweft_text_model::DialogueLineIdOrigin::ExplicitAbsolute,
        TextKey::try_new("text.resolved.document.test").expect("text key"),
        &template,
        support::character_plan("character.test"),
        arcweft_text_model::DialoguePresentationSnapshot::new(
            support::dialogue_profile(),
            support::dialogue_profile_revision(),
        ),
        source_ref(),
    )
    .expect("test dialogue spec");
    TestLine { spec, template }
}

#[test]
fn validated_document_exposes_borrowed_text_and_exact_source_mapping() {
    let text = "Arcweft";
    let run = ResolvedTextRun::new(
        RichTextRange::new(0, text.len()),
        RichTextRange::new(11, 11 + text.len()),
        style(),
        RichTextPresentation::default(),
        ResolvedTextRunSource::Plain,
    )
    .expect("run is structurally valid");
    let revision = TextDocumentRevision::new(7);

    let document = ResolvedTextDocument::new(text, 11, vec![run], Vec::new(), revision)
        .expect("document is valid");

    assert_eq!(document.text(), text);
    assert!(std::ptr::eq(document.text().as_ptr(), text.as_ptr()));
    assert_eq!(document.source_origin(), 11);
    assert_eq!(document.source_range(), RichTextRange::new(11, 18));
    assert_eq!(document.runs()[0].source_range(), document.source_range());
    assert_eq!(document.revision(), revision);
}

#[test]
fn document_rejects_a_run_boundary_inside_utf8() {
    let run = ResolvedTextRun::new(
        RichTextRange::new(0, 1),
        RichTextRange::new(0, 1),
        style(),
        RichTextPresentation::default(),
        ResolvedTextRunSource::Plain,
    )
    .expect("range shape is valid before it is checked against text");

    assert!(matches!(
        ResolvedTextDocument::new("夢", 0, vec![run], Vec::new(), TextDocumentRevision::new(0),),
        Err(TextResolveError::InvalidUtf8Range {
            kind: "text run",
            index: 0,
            start: 0,
            end: 1,
            ..
        })
    ));
}

#[test]
fn document_rejects_noncontiguous_and_inexact_source_ranges() {
    let skipped_prefix = ResolvedTextRun::new(
        RichTextRange::new(1, 2),
        RichTextRange::new(5, 6),
        style(),
        RichTextPresentation::default(),
        ResolvedTextRunSource::Plain,
    )
    .expect("run shape is valid");
    assert!(matches!(
        ResolvedTextDocument::new(
            "ab",
            4,
            vec![skipped_prefix],
            Vec::new(),
            TextDocumentRevision::new(0),
        ),
        Err(TextResolveError::RunDiscontinuity {
            expected_start: 0,
            actual_start: 1,
            ..
        })
    ));

    let wrong_source = ResolvedTextRun::new(
        RichTextRange::new(0, 2),
        RichTextRange::new(0, 2),
        style(),
        RichTextPresentation::default(),
        ResolvedTextRunSource::Plain,
    )
    .expect("run shape is valid");
    assert!(matches!(
        ResolvedTextDocument::new(
            "ab",
            4,
            vec![wrong_source],
            Vec::new(),
            TextDocumentRevision::new(0),
        ),
        Err(TextResolveError::SourceRangeMismatch {
            expected_start: 4,
            expected_end: 6,
            actual_start: 0,
            actual_end: 2,
            ..
        })
    ));
}

#[test]
fn stage_resolution_borrows_the_frame_slice_and_retains_full_source_ranges() {
    let line = line(vec![
        RichTextNode::Text {
            text: "夢".to_owned(),
        },
        RichTextNode::Control {
            control: RichTextControl::Page,
        },
        RichTextNode::Text {
            text: "続き".to_owned(),
        },
    ]);
    let frame = resolve_frame_with_template(
        &line.spec,
        &line.template,
        &support::content_value(&line.template),
        &context(),
    )
    .expect("frame resolves");
    let stage = frame.stage(1).expect("second stage");

    let document = resolve_stage_document(&frame, stage, &TextStyleCascade::default())
        .expect("stage resolves");

    assert_eq!(document.text(), "続き");
    assert!(std::ptr::eq(
        document.text().as_ptr(),
        frame.text["夢".len()..].as_ptr()
    ));
    assert_eq!(document.source_origin(), "夢".len());
    assert_eq!(
        document.runs()[0].range(),
        RichTextRange::new(0, "続き".len())
    );
    assert_eq!(
        document.runs()[0].source_range(),
        RichTextRange::new("夢".len(), "夢続き".len())
    );
    assert_eq!(
        document.runs()[0].source(),
        ResolvedTextRunSource::Dialogue { node_index: 2 }
    );
}

#[test]
fn dialogue_revision_tracks_the_displayed_source_not_the_issuing_artifact() {
    let line = line(vec![
        RichTextNode::Text {
            text: "続く".to_owned(),
        },
        RichTextNode::Control {
            control: RichTextControl::Page,
        },
        RichTextNode::Text {
            text: "続く".to_owned(),
        },
    ]);
    let resolve = |artifact| {
        let content = RuntimeDialogueContentValue::try_new(
            RuntimeArtifactFingerprint::try_from_bytes(artifact).unwrap(),
            line.template.id(),
            line.template.digest(),
            [],
        )
        .unwrap();
        resolve_frame_with_template(&line.spec, &line.template, &content, &context()).unwrap()
    };
    let first = resolve([1; 32]);
    let rebound = resolve([2; 32]);
    assert_ne!(first.content.artifact(), rebound.content.artifact());
    let cascade = TextStyleCascade::default();
    let first_page = resolve_stage_document(&first, first.stage(0).unwrap(), &cascade).unwrap();
    let rebound_page =
        resolve_stage_document(&rebound, rebound.stage(0).unwrap(), &cascade).unwrap();
    let next_page = resolve_stage_document(&first, first.stage(1).unwrap(), &cascade).unwrap();
    assert_eq!(first_page.text(), next_page.text());
    assert_ne!(first_page.source_range(), next_page.source_range());
    assert_eq!(first_page.revision(), rebound_page.revision());
    assert_ne!(first_page.revision(), next_page.revision());
}

#[test]
fn document_projection_rebases_runs_and_ruby_without_cloning_text() {
    let source = RichTextDocument::new(vec![
        RichTextNode::Text {
            text: "前".to_owned(),
        },
        RichTextNode::Ruby {
            body: vec![RichTextNode::Text {
                text: "漢字".to_owned(),
            }],
            ruby: "かんじ".to_owned(),
        },
        RichTextNode::Text {
            text: "後".to_owned(),
        },
    ]);
    let document =
        resolve_document(&source, &TextStyleCascade::default()).expect("document resolves");
    let prefix = "前".len();

    let projected = document
        .project(RichTextRange::new(prefix, document.text().len()))
        .expect("projection resolves");

    assert_eq!(projected.text(), "漢字後");
    assert!(std::ptr::eq(
        projected.text().as_ptr(),
        document.text()[prefix..].as_ptr()
    ));
    assert_eq!(projected.source_origin(), prefix);
    assert_eq!(projected.runs()[0].range(), RichTextRange::new(0, 6));
    assert_eq!(
        projected.runs()[0].source_range(),
        RichTextRange::new(prefix, prefix + 6)
    );
    assert_eq!(projected.ruby()[0].base_range(), RichTextRange::new(0, 6));
    assert_eq!(
        projected.ruby()[0].source_base_range(),
        RichTextRange::new(prefix, prefix + 6)
    );
}

#[test]
fn direct_rich_text_resolution_preserves_ruby_style_and_presentation() {
    let layout = RichTextLayoutUpdate {
        writing_mode: Some(RichTextWritingMode::VerticalRl),
        direction: Some(RichTextInlineDirection::Rtl),
        ..RichTextLayoutUpdate::default()
    };
    let document = RichTextDocument::new(vec![RichTextNode::Scope {
        origin: arcweft_text_model::RichTextStyleOrigin::Generated,
        style: Box::new(RichTextStyle::Strong),
        body: vec![RichTextNode::Scope {
            origin: arcweft_text_model::RichTextStyleOrigin::Generated,
            style: Box::new(RichTextStyle::Layout {
                layout: layout.clone(),
            }),
            body: vec![RichTextNode::Scope {
                origin: arcweft_text_model::RichTextStyleOrigin::Generated,
                style: Box::new(RichTextStyle::Presentation {
                    presentation: RichTextPresentationStyle {
                        opacity: Some(Milli(625)),
                        layer: Some("dialogue".to_owned()),
                        z_index: Some(3),
                    },
                }),
                body: vec![RichTextNode::Ruby {
                    body: vec![RichTextNode::Text {
                        text: "漢字".to_owned(),
                    }],
                    ruby: "かんじ".to_owned(),
                }],
            }],
        }],
    }]);

    let resolved = resolve_document(&document, &TextStyleCascade::new(style()))
        .expect("static document resolves");

    assert_eq!(resolved.text(), "漢字");
    assert!(std::ptr::eq(
        resolved.text().as_ptr(),
        document.resolved_text().as_ptr()
    ));
    assert_eq!(resolved.runs().len(), 1);
    assert_eq!(resolved.runs()[0].style().weight(), TextWeight::Bold);
    assert_eq!(
        resolved.runs()[0].style().writing_mode(),
        RichTextWritingMode::VerticalRl
    );
    assert_eq!(
        resolved.runs()[0].style().direction(),
        RichTextInlineDirection::Rtl
    );
    assert_eq!(resolved.runs()[0].presentation().opacity, Some(Milli(625)));
    assert_eq!(
        resolved.runs()[0]
            .presentation()
            .layout
            .as_ref()
            .expect("layout presentation")
            .writing_mode,
        RichTextWritingMode::VerticalRl
    );
    assert_eq!(resolved.ruby().len(), 1);
    assert_eq!(resolved.ruby()[0].text(), "かんじ");
    assert_eq!(resolved.ruby()[0].base_range(), RichTextRange::new(0, 6));
    assert_eq!(resolved.ruby()[0].style(), resolved.runs()[0].style());
    assert_eq!(
        resolved.ruby()[0].presentation(),
        resolved.runs()[0].presentation()
    );
}

#[test]
fn cascade_applies_closed_color_and_font_values_without_losing_presentation() {
    let document = RichTextDocument::new(vec![RichTextNode::Scope {
        origin: arcweft_text_model::RichTextStyleOrigin::Generated,
        style: Box::new(RichTextStyle::Font {
            family: RichTextFontFamily::Monospace,
        }),
        body: vec![RichTextNode::Scope {
            origin: arcweft_text_model::RichTextStyleOrigin::Generated,
            style: Box::new(RichTextStyle::Color {
                value: RichTextColor::Rgba8 {
                    value: [0x12, 0x34, 0x56, 0xff],
                },
            }),
            body: vec![RichTextNode::Scope {
                origin: arcweft_text_model::RichTextStyleOrigin::Generated,
                style: Box::new(RichTextStyle::Presentation {
                    presentation: RichTextPresentationStyle {
                        opacity: Some(Milli(500)),
                        ..RichTextPresentationStyle::default()
                    },
                }),
                body: vec![RichTextNode::Text {
                    text: "styled".to_owned(),
                }],
            }],
        }],
    }]);

    let resolved = resolve_document(&document, &TextStyleCascade::default())
        .expect("styled document resolves");
    let run = &resolved.runs()[0];

    assert_eq!(run.style().font_families(), &[TextFontFamily::Monospace]);
    assert_eq!(run.style().color(), TextColor::rgba(0x12, 0x34, 0x56, 255));
    assert_eq!(run.presentation().opacity, Some(Milli(500)));
}

#[test]
fn a_ruby_base_borrows_inner_styles_without_leaking_them_to_the_reading_or_siblings() {
    let strong = RichTextNode::Scope {
        origin: arcweft_text_model::RichTextStyleOrigin::Generated,
        style: Box::new(RichTextStyle::Strong),
        body: vec![RichTextNode::Raw { text: "星".into() }],
    };
    let source = RichTextDocument::new(vec![
        RichTextNode::Scope {
            origin: arcweft_text_model::RichTextStyleOrigin::Generated,
            style: Box::new(RichTextStyle::Color {
                value: RichTextColor::Rgba8 {
                    value: [192, 20, 70, 255],
                },
            }),
            body: vec![
                RichTextNode::Ruby {
                    body: vec![strong],
                    ruby: "ほし".into(),
                },
                RichTextNode::Text { text: "空".into() },
            ],
        },
        RichTextNode::Text { text: "。".into() },
    ]);
    let inherited = style().with_color(TextColor::rgba(13, 39, 80, 255));
    let cascade = TextStyleCascade::new(inherited.clone());
    let resolved = resolve_document(&source, &cascade).unwrap();
    let [base, sibling, outside] = resolved.runs() else {
        panic!("three source runs")
    };
    let [reading] = resolved.ruby() else {
        panic!("one ruby annotation")
    };
    assert_eq!(resolved.text(), "星空。");
    assert_eq!(base.style().weight(), TextWeight::Bold);
    assert_eq!(base.style().color(), TextColor::rgba(192, 20, 70, 255));
    assert_eq!(reading.base_range(), base.range());
    assert_eq!(reading.style(), sibling.style());
    assert_eq!(sibling.style().weight(), inherited.weight());
    assert_eq!(sibling.style().color(), base.style().color());
    assert_eq!(outside.style(), &inherited);
}

#[test]
fn nested_ruby_layout_does_not_reset_the_inherited_vertical_flow() {
    let document = RichTextDocument::new(vec![RichTextNode::Scope {
        origin: arcweft_text_model::RichTextStyleOrigin::Generated,
        style: Box::new(RichTextStyle::Layout {
            layout: RichTextLayoutUpdate {
                writing_mode: Some(RichTextWritingMode::VerticalRl),
                ..RichTextLayoutUpdate::default()
            },
        }),
        body: vec![RichTextNode::Scope {
            origin: arcweft_text_model::RichTextStyleOrigin::Generated,
            style: Box::new(RichTextStyle::Layout {
                layout: RichTextLayoutUpdate {
                    ruby_position: Some(RichTextRubyPosition::Under),
                    ..RichTextLayoutUpdate::default()
                },
            }),
            body: vec![RichTextNode::Text {
                text: "夢".to_owned(),
            }],
        }],
    }]);

    let resolved =
        resolve_document(&document, &TextStyleCascade::default()).expect("nested layout resolves");
    let run = &resolved.runs()[0];

    assert_eq!(run.style().writing_mode(), RichTextWritingMode::VerticalRl);
    let layout = run
        .presentation()
        .layout
        .as_ref()
        .expect("layout presentation is retained");
    assert_eq!(layout.writing_mode, RichTextWritingMode::VerticalRl);
    assert_eq!(layout.ruby_position, RichTextRubyPosition::Under);
}

#[test]
fn nested_explicit_horizontal_layout_resets_the_resolved_vertical_flow() {
    let document = RichTextDocument::new(vec![RichTextNode::Scope {
        origin: arcweft_text_model::RichTextStyleOrigin::Generated,
        style: Box::new(RichTextStyle::Layout {
            layout: RichTextLayoutUpdate {
                writing_mode: Some(RichTextWritingMode::VerticalRl),
                direction: Some(RichTextInlineDirection::Rtl),
                ..RichTextLayoutUpdate::default()
            },
        }),
        body: vec![RichTextNode::Scope {
            origin: arcweft_text_model::RichTextStyleOrigin::Generated,
            style: Box::new(RichTextStyle::Layout {
                layout: RichTextLayoutUpdate {
                    writing_mode: Some(RichTextWritingMode::HorizontalTb),
                    direction: Some(RichTextInlineDirection::Auto),
                    ..RichTextLayoutUpdate::default()
                },
            }),
            body: vec![RichTextNode::Text {
                text: "夢".to_owned(),
            }],
        }],
    }]);
    let resolved = resolve_document(&document, &TextStyleCascade::default()).unwrap();
    let run = &resolved.runs()[0];
    assert_eq!(
        run.style().writing_mode(),
        RichTextWritingMode::HorizontalTb
    );
    assert_eq!(run.style().direction(), RichTextInlineDirection::Auto);
    let layout = run.presentation().layout.as_ref().unwrap();
    assert_eq!(layout.writing_mode, RichTextWritingMode::HorizontalTb);
    assert_eq!(layout.direction, RichTextInlineDirection::Auto);
}

#[test]
fn direct_document_rejects_dynamic_nodes() {
    let document = RichTextDocument::new(vec![RichTextNode::Interpolation {
        slot: RuntimeDialogueValueSlotId::from_zero_based(0).expect("test slot"),
        label: "condition".to_owned(),
        on_error: InlineFailureSelection::Explicit {
            policy: InlineFailurePolicy::FailLine,
        },
    }]);

    assert!(matches!(
        resolve_document(&document, &TextStyleCascade::default()),
        Err(TextResolveError::DynamicNode { node_index: 0 })
    ));
}

#[test]
fn direct_document_rejects_public_node_mutation_that_would_stale_the_borrowed_text() {
    let mut document = RichTextDocument::new(vec![RichTextNode::Text {
        text: "old".to_owned(),
    }]);
    document.nodes[0] = RichTextNode::Text {
        text: "new".to_owned(),
    };

    assert!(matches!(
        resolve_document(&document, &TextStyleCascade::default()),
        Err(TextResolveError::SourceTextMismatch {
            node_index: 0,
            start: 0,
            end: 3,
        })
    ));
}

#[test]
fn authored_point_and_pixel_sizes_resolve_to_the_same_logical_metrics() {
    let cascade = TextStyleCascade::default();
    for length in [CheckedLength::pt(18_000), CheckedLength::px(24_000)] {
        let authored = RichTextStyle::Size { length };
        let restored: RichTextStyle =
            serde_json::from_slice(&serde_json::to_vec(&authored).unwrap()).unwrap();
        assert_eq!(restored, authored);
        let resolved = cascade.resolve_style([&restored]).unwrap();
        assert_eq!(resolved.font_size_milli(), 24_000);
        assert_eq!(resolved.line_height_milli(), 32_400);
    }
    for length in [
        CheckedLength::px(-1),
        CheckedLength {
            milli: 1_000,
            unit: arcweft_text_model::LengthUnit::Em,
        },
    ] {
        assert!(matches!(
            cascade.resolve_style([&RichTextStyle::Size { length }]),
            Err(TextResolveError::Length(_))
        ));
    }
}

#[test]
fn style_resolution_rejects_zero_sized_authored_text() {
    let document = RichTextDocument::new(vec![RichTextNode::Scope {
        origin: arcweft_text_model::RichTextStyleOrigin::Generated,
        style: Box::new(RichTextStyle::Size {
            length: CheckedLength::px(0),
        }),
        body: vec![RichTextNode::Text {
            text: "invalid".to_owned(),
        }],
    }]);

    assert!(matches!(
        resolve_document(&document, &TextStyleCascade::default()),
        Err(TextResolveError::ZeroFontSize)
    ));
}

#[test]
fn source_revision_changes_when_ruby_text_changes_without_base_text_changes() {
    let first = RichTextDocument::new(vec![RichTextNode::Ruby {
        body: vec![RichTextNode::Text {
            text: "漢字".to_owned(),
        }],
        ruby: "かんじ".to_owned(),
    }]);
    let second = RichTextDocument::new(vec![RichTextNode::Ruby {
        body: vec![RichTextNode::Text {
            text: "漢字".to_owned(),
        }],
        ruby: "kanji".to_owned(),
    }]);

    let first_revision = resolve_document(&first, &TextStyleCascade::default())
        .expect("first document resolves")
        .revision();
    let second_revision = resolve_document(&second, &TextStyleCascade::default())
        .expect("second document resolves")
        .revision();

    assert_ne!(first_revision, second_revision);
}
