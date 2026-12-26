#[test]
fn agent_observe_native_renderer_reports_keycap_strict_class_mix_geometry() {
    assert_native_keycap_strict_class_mix_geometry("vertical_rl");
    assert_native_keycap_strict_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_keycap_strict_class_mix_raw_crops() {
    assert_native_keycap_strict_class_mix_raw_crop("vertical_rl", NativeCaptureCase::MASK);
    assert_native_keycap_strict_class_mix_raw_crop("vertical_rl", NativeCaptureCase::OBJECT_ID);
    assert_native_keycap_strict_class_mix_raw_crop("vertical_lr", NativeCaptureCase::MASK);
    assert_native_keycap_strict_class_mix_raw_crop("vertical_lr", NativeCaptureCase::OBJECT_ID);
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_unit_symbol_class_mix_geometry() {
    for writing_mode in ["vertical_rl", "vertical_lr"] {
        for case in NativeUnitClassMixCase::SYMBOLS {
            case.assert_geometry(writing_mode);
        }
    }
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_unit_symbol_class_mix_raw_crops() {
    for writing_mode in ["vertical_rl", "vertical_lr"] {
        for kind in [NativeCaptureCase::MASK, NativeCaptureCase::OBJECT_ID] {
            for case in NativeUnitClassMixCase::SYMBOLS {
                case.assert_capture(writing_mode, kind);
            }
        }
    }
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_numeric_unit_class_mix_geometry() {
    for writing_mode in ["vertical_rl", "vertical_lr"] {
        for case in NativeUnitClassMixCase::NUMBERED {
            case.assert_geometry(writing_mode);
        }
    }
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_numeric_unit_class_mix_raw_crops() {
    for writing_mode in ["vertical_rl", "vertical_lr"] {
        for kind in [NativeCaptureCase::MASK, NativeCaptureCase::OBJECT_ID] {
            for case in NativeUnitClassMixCase::NUMBERED {
                case.assert_capture(writing_mode, kind);
            }
        }
    }
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_numeric_separator_class_mix_geometry() {
    assert_native_published_jlreq_numeric_separator_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_numeric_separator_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_numeric_separator_class_mix_raw_crops() {
    assert_native_published_jlreq_numeric_separator_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_separator_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_numeric_separator_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_separator_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_prefixed_abbreviation_class_mix_geometry()
{
    assert_native_published_jlreq_prefixed_abbreviation_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_prefixed_abbreviation_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_prefixed_abbreviation_class_mix_raw_crops()
{
    assert_native_published_jlreq_prefixed_abbreviation_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_prefixed_abbreviation_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_prefixed_abbreviation_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_prefixed_abbreviation_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_cent_prefixed_abbreviation_class_mix_geometry()
 {
    assert_native_published_jlreq_cent_prefixed_abbreviation_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_cent_prefixed_abbreviation_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_cent_prefixed_abbreviation_class_mix_raw_crops()
 {
    assert_native_published_jlreq_cent_prefixed_abbreviation_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_cent_prefixed_abbreviation_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_cent_prefixed_abbreviation_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_cent_prefixed_abbreviation_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_yen_prefixed_abbreviation_class_mix_geometry()
 {
    assert_native_published_jlreq_yen_prefixed_abbreviation_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_yen_prefixed_abbreviation_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_yen_prefixed_abbreviation_class_mix_raw_crops()
 {
    for label in ["yen-prefix", "fullwidth-yen-prefix"] {
        assert_native_published_jlreq_yen_prefixed_abbreviation_class_mix_raw_crop(
            "vertical_rl",
            label,
            NativeCaptureCase::MASK,
        );
        assert_native_published_jlreq_yen_prefixed_abbreviation_class_mix_raw_crop(
            "vertical_rl",
            label,
            NativeCaptureCase::OBJECT_ID,
        );
        assert_native_published_jlreq_yen_prefixed_abbreviation_class_mix_raw_crop(
            "vertical_lr",
            label,
            NativeCaptureCase::MASK,
        );
        assert_native_published_jlreq_yen_prefixed_abbreviation_class_mix_raw_crop(
            "vertical_lr",
            label,
            NativeCaptureCase::OBJECT_ID,
        );
    }
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_postfixed_abbreviation_class_mix_geometry()
{
    assert_native_published_jlreq_postfixed_abbreviation_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_postfixed_abbreviation_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_postfixed_abbreviation_class_mix_raw_crops()
{
    assert_native_published_jlreq_postfixed_abbreviation_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_postfixed_abbreviation_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_postfixed_abbreviation_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_postfixed_abbreviation_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_ideographic_abbreviation_class_mix_geometry()
 {
    assert_native_published_jlreq_ideographic_abbreviation_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_ideographic_abbreviation_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_ideographic_abbreviation_class_mix_raw_crops()
 {
    for label in ["prefix-ideographic", "suffix-ideographic"] {
        assert_native_published_jlreq_ideographic_abbreviation_class_mix_raw_crop(
            "vertical_rl",
            label,
            NativeCaptureCase::MASK,
        );
        assert_native_published_jlreq_ideographic_abbreviation_class_mix_raw_crop(
            "vertical_rl",
            label,
            NativeCaptureCase::OBJECT_ID,
        );
        assert_native_published_jlreq_ideographic_abbreviation_class_mix_raw_crop(
            "vertical_lr",
            label,
            NativeCaptureCase::MASK,
        );
        assert_native_published_jlreq_ideographic_abbreviation_class_mix_raw_crop(
            "vertical_lr",
            label,
            NativeCaptureCase::OBJECT_ID,
        );
    }
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_reference_mark_class_mix_geometry() {
    assert_native_published_jlreq_reference_mark_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_reference_mark_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_reference_mark_class_mix_raw_crops() {
    assert_native_published_jlreq_reference_mark_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_reference_mark_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_reference_mark_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_reference_mark_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_parenthesized_reference_mark_class_mix_geometry()
 {
    assert_native_published_jlreq_parenthesized_reference_mark_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_parenthesized_reference_mark_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_parenthesized_reference_mark_class_mix_raw_crops()
 {
    assert_native_published_jlreq_parenthesized_reference_mark_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_parenthesized_reference_mark_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_parenthesized_reference_mark_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_parenthesized_reference_mark_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_temperature_suffix_class_mix_geometry() {
    assert_native_published_jlreq_temperature_suffix_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_temperature_suffix_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_temperature_suffix_class_mix_raw_crops() {
    assert_native_published_jlreq_temperature_suffix_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_temperature_suffix_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_temperature_suffix_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_temperature_suffix_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_decomposed_temperature_class_mix_geometry()
{
    assert_native_published_jlreq_decomposed_temperature_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_decomposed_temperature_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_decomposed_temperature_class_mix_raw_crops()
{
    assert_native_published_jlreq_decomposed_temperature_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_decomposed_temperature_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_decomposed_temperature_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_decomposed_temperature_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_subscript_object_class_mix_geometry() {
    assert_native_published_jlreq_subscript_object_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_subscript_object_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_subscript_object_class_mix_raw_crops() {
    assert_native_published_jlreq_subscript_object_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_subscript_object_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_subscript_object_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_subscript_object_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_greek_subscript_object_class_mix_geometry()
{
    assert_native_published_jlreq_greek_subscript_object_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_greek_subscript_object_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_greek_subscript_object_class_mix_raw_crops()
{
    assert_native_published_jlreq_greek_subscript_object_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_greek_subscript_object_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_greek_subscript_object_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_greek_subscript_object_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_greek_superscript_object_class_mix_geometry()
 {
    assert_native_published_jlreq_greek_superscript_object_class_mix_geometry("vertical_rl");
    assert_native_published_jlreq_greek_superscript_object_class_mix_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_greek_superscript_object_class_mix_raw_crops()
 {
    assert_native_published_jlreq_greek_superscript_object_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_greek_superscript_object_class_mix_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_greek_superscript_object_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_greek_superscript_object_class_mix_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_strict_jlreq_style_split_geometry() {
    assert_native_strict_jlreq_style_split_geometry("vertical_rl");
    assert_native_strict_jlreq_style_split_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_strict_jlreq_style_split_raw_crops() {
    assert_native_strict_jlreq_style_split_raw_crop("vertical_rl", NativeCaptureCase::MASK);
    assert_native_strict_jlreq_style_split_raw_crop("vertical_rl", NativeCaptureCase::OBJECT_ID);
    assert_native_strict_jlreq_style_split_raw_crop("vertical_lr", NativeCaptureCase::MASK);
    assert_native_strict_jlreq_style_split_raw_crop("vertical_lr", NativeCaptureCase::OBJECT_ID);
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_european_numeral_sequence_geometry() {
    assert_native_published_jlreq_european_numeral_sequence_geometry("vertical_rl", false);
    assert_native_published_jlreq_european_numeral_sequence_geometry("vertical_lr", true);
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_european_numeral_sequence_raw_crops() {
    assert_native_published_jlreq_european_numeral_sequence_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_european_numeral_sequence_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_european_numeral_sequence_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_european_numeral_sequence_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_numeric_separator_geometry() {
    assert_native_published_jlreq_numeric_separator_geometry("vertical_rl", false);
    assert_native_published_jlreq_numeric_separator_geometry("vertical_lr", true);
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_numeric_separator_raw_crops() {
    assert_native_published_jlreq_numeric_separator_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_separator_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_numeric_separator_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_separator_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_numeric_abbreviation_geometry() {
    assert_native_published_jlreq_numeric_abbreviation_geometry("vertical_rl", false);
    assert_native_published_jlreq_numeric_abbreviation_geometry("vertical_lr", true);
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_numeric_prefix_abbreviation_raw_crops() {
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_rl",
        false,
        "$",
        "prefix",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 1,
                range: arcweft_text_model::RichTextRange::new(3, 4),
            },
        ),
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_rl",
        false,
        "$",
        "prefix",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 1,
                range: arcweft_text_model::RichTextRange::new(3, 4),
            },
        ),
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_lr",
        true,
        "$",
        "prefix",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 1,
                range: arcweft_text_model::RichTextRange::new(3, 4),
            },
        ),
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_lr",
        true,
        "$",
        "prefix",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 1,
                range: arcweft_text_model::RichTextRange::new(3, 4),
            },
        ),
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_rl",
        false,
        "¢",
        "cent-prefix",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 1,
                range: arcweft_text_model::RichTextRange::new(3, 5),
            },
        ),
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_rl",
        false,
        "¢",
        "cent-prefix",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 1,
                range: arcweft_text_model::RichTextRange::new(3, 5),
            },
        ),
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_lr",
        true,
        "¢",
        "cent-prefix",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 1,
                range: arcweft_text_model::RichTextRange::new(3, 5),
            },
        ),
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_lr",
        true,
        "¢",
        "cent-prefix",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 1,
                range: arcweft_text_model::RichTextRange::new(3, 5),
            },
        ),
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_numeric_suffix_abbreviation_raw_crops() {
    for (mark, label, capture_target) in [
        (
            "%",
            "suffix",
            NativeTextCaptureTarget::element(
                0,
                0,
                NativeTextElementTarget::Cluster {
                    index: 2,
                    range: arcweft_text_model::RichTextRange::new(5, 6),
                },
            ),
        ),
        (
            "℃",
            "temperature-suffix",
            NativeTextCaptureTarget::element(
                0,
                0,
                NativeTextElementTarget::Cluster {
                    index: 2,
                    range: arcweft_text_model::RichTextRange::new(5, 8),
                },
            ),
        ),
        (
            "°",
            "temperature-suffix-decomposed",
            NativeTextCaptureTarget::element(
                0,
                0,
                NativeTextElementTarget::Cluster {
                    index: 2,
                    range: arcweft_text_model::RichTextRange::new(5, 7),
                },
            ),
        ),
        (
            "C",
            "temperature-suffix-decomposed",
            NativeTextCaptureTarget::element(
                0,
                0,
                NativeTextElementTarget::Cluster {
                    index: 3,
                    range: arcweft_text_model::RichTextRange::new(7, 8),
                },
            ),
        ),
    ] {
        for (writing_mode, next_column_moves_right) in
            [("vertical_rl", false), ("vertical_lr", true)]
        {
            for capture_kind in [NativeCaptureCase::MASK, NativeCaptureCase::OBJECT_ID] {
                assert_native_published_jlreq_numeric_abbreviation_raw_crop(
                    writing_mode,
                    next_column_moves_right,
                    mark,
                    label,
                    capture_target,
                    capture_kind,
                );
            }
        }
    }
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_ideographic_numeric_abbreviation_raw_crops()
{
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_rl",
        false,
        "$",
        "prefix-ideographic",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 1,
                range: arcweft_text_model::RichTextRange::new(3, 4),
            },
        ),
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_rl",
        false,
        "$",
        "prefix-ideographic",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 1,
                range: arcweft_text_model::RichTextRange::new(3, 4),
            },
        ),
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_lr",
        true,
        "$",
        "prefix-ideographic",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 1,
                range: arcweft_text_model::RichTextRange::new(3, 4),
            },
        ),
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_lr",
        true,
        "$",
        "prefix-ideographic",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 1,
                range: arcweft_text_model::RichTextRange::new(3, 4),
            },
        ),
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_rl",
        false,
        "%",
        "suffix-ideographic",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 2,
                range: arcweft_text_model::RichTextRange::new(6, 7),
            },
        ),
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_rl",
        false,
        "%",
        "suffix-ideographic",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 2,
                range: arcweft_text_model::RichTextRange::new(6, 7),
            },
        ),
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_lr",
        true,
        "%",
        "suffix-ideographic",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 2,
                range: arcweft_text_model::RichTextRange::new(6, 7),
            },
        ),
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_abbreviation_raw_crop(
        "vertical_lr",
        true,
        "%",
        "suffix-ideographic",
        NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 2,
                range: arcweft_text_model::RichTextRange::new(6, 7),
            },
        ),
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_reference_mark_geometry() {
    assert_native_published_jlreq_reference_mark_geometry("vertical_rl");
    assert_native_published_jlreq_reference_mark_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_reference_mark_raw_crops() {
    assert_native_published_jlreq_reference_mark_raw_crop("vertical_rl", NativeCaptureCase::MASK);
    assert_native_published_jlreq_reference_mark_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_reference_mark_raw_crop("vertical_lr", NativeCaptureCase::MASK);
    assert_native_published_jlreq_reference_mark_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_parenthesized_reference_mark_geometry() {
    assert_native_published_jlreq_parenthesized_reference_mark_geometry("vertical_rl", false);
    assert_native_published_jlreq_parenthesized_reference_mark_geometry("vertical_lr", true);
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_parenthesized_reference_mark_raw_crops() {
    assert_native_published_jlreq_parenthesized_reference_mark_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_parenthesized_reference_mark_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_parenthesized_reference_mark_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_parenthesized_reference_mark_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_latin_unit_geometry() {
    assert_native_published_jlreq_latin_unit_geometry("vertical_rl", false);
    assert_native_published_jlreq_latin_unit_geometry("vertical_lr", true);
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_latin_unit_raw_crops() {
    assert_native_published_jlreq_latin_unit_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_latin_unit_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_latin_unit_raw_crop("vertical_lr", true, NativeCaptureCase::MASK);
    assert_native_published_jlreq_latin_unit_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_western_word_geometry() {
    assert_native_published_jlreq_western_word_geometry("vertical_rl", false);
    assert_native_published_jlreq_western_word_geometry("vertical_lr", true);
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_western_word_raw_crops() {
    assert_native_published_jlreq_western_word_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_western_word_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_western_word_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_western_word_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_numeric_unit_geometry() {
    assert_native_published_jlreq_numeric_unit_geometry("vertical_rl", false);
    assert_native_published_jlreq_numeric_unit_geometry("vertical_lr", true);
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_numeric_unit_raw_crops() {
    assert_native_published_jlreq_numeric_unit_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_unit_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_numeric_unit_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_numeric_unit_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_hyphenated_western_word_geometry() {
    assert_native_published_jlreq_hyphenated_western_word_geometry("vertical_rl", false);
    assert_native_published_jlreq_hyphenated_western_word_geometry("vertical_lr", true);
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_hyphenated_western_word_raw_crops() {
    assert_native_published_jlreq_hyphenated_western_word_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_hyphenated_western_word_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_hyphenated_western_word_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_hyphenated_western_word_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_apostrophe_western_word_geometry() {
    assert_native_published_jlreq_apostrophe_western_word_geometry("vertical_rl", false);
    assert_native_published_jlreq_apostrophe_western_word_geometry("vertical_lr", true);
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_apostrophe_western_word_raw_crops() {
    assert_native_published_jlreq_apostrophe_western_word_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_apostrophe_western_word_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_apostrophe_western_word_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_apostrophe_western_word_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_accented_latin_word_geometry() {
    assert_native_published_jlreq_accented_latin_word_geometry("vertical_rl");
    assert_native_published_jlreq_accented_latin_word_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_accented_latin_word_raw_crops() {
    assert_native_published_jlreq_accented_latin_word_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_accented_latin_word_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_accented_latin_word_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_accented_latin_word_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_greek_latin_unit_geometry() {
    assert_native_published_jlreq_greek_latin_unit_geometry("vertical_rl");
    assert_native_published_jlreq_greek_latin_unit_geometry("vertical_lr");
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_greek_latin_unit_raw_crops() {
    assert_native_published_jlreq_greek_latin_unit_raw_crop("vertical_rl", NativeCaptureCase::MASK);
    assert_native_published_jlreq_greek_latin_unit_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_greek_latin_unit_raw_crop("vertical_lr", NativeCaptureCase::MASK);
    assert_native_published_jlreq_greek_latin_unit_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_published_jlreq_subscript_object_geometry() {
    assert_native_published_jlreq_subscript_object_geometry("vertical_rl", false);
    assert_native_published_jlreq_subscript_object_geometry("vertical_lr", true);
}

#[test]
fn agent_observe_native_renderer_writes_published_jlreq_subscript_object_raw_crops() {
    assert_native_published_jlreq_subscript_object_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_subscript_object_raw_crop(
        "vertical_rl",
        false,
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_published_jlreq_subscript_object_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::MASK,
    );
    assert_native_published_jlreq_subscript_object_raw_crop(
        "vertical_lr",
        true,
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_strict_jlreq_ruby_text_combine_geometry() {
    assert_native_strict_jlreq_ruby_text_combine_geometry("vertical_rl", true);
    assert_native_strict_jlreq_ruby_text_combine_geometry("vertical_lr", false);
}

#[test]
fn agent_observe_native_renderer_writes_strict_jlreq_ruby_text_combine_raw_crops() {
    assert_native_strict_jlreq_ruby_text_combine_raw_crop("vertical_rl", NativeCaptureCase::MASK);
    assert_native_strict_jlreq_ruby_text_combine_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
    );
    assert_native_strict_jlreq_ruby_text_combine_raw_crop("vertical_lr", NativeCaptureCase::MASK);
    assert_native_strict_jlreq_ruby_text_combine_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
    );
}

#[test]
fn agent_observe_native_renderer_reports_strict_jlreq_hard_break_segment_geometry() {
    assert_native_strict_jlreq_hard_break_segment_geometry("vertical_rl", false);
    assert_native_strict_jlreq_hard_break_segment_geometry("vertical_lr", true);
}

#[test]
fn agent_observe_native_renderer_writes_strict_jlreq_hard_break_segment_raw_crops() {
    assert_native_strict_jlreq_hard_break_segment_raw_crop(
        "vertical_rl",
        NativeCaptureCase::MASK,
        false,
    );
    assert_native_strict_jlreq_hard_break_segment_raw_crop(
        "vertical_rl",
        NativeCaptureCase::OBJECT_ID,
        false,
    );
    assert_native_strict_jlreq_hard_break_segment_raw_crop(
        "vertical_lr",
        NativeCaptureCase::MASK,
        true,
    );
    assert_native_strict_jlreq_hard_break_segment_raw_crop(
        "vertical_lr",
        NativeCaptureCase::OBJECT_ID,
        true,
    );
}

fn assert_native_strict_jlreq_paragraph_class_mix_geometry(
    writing_mode: &str,
    next_column_moves_right: bool,
) {
    let loose = observe_native_jlreq_paragraph_class_mix_fixture(writing_mode, "loose");
    let strict = observe_native_jlreq_paragraph_class_mix_fixture(writing_mode, "strict");
    assert_native_rich_text_layer_image_has_content(&loose);
    assert_native_rich_text_layer_image_has_content(&strict);

    assert_eq!(
        first_text_run_presentation_layout(&loose)["jlreq_strictness"],
        "loose"
    );
    assert_eq!(
        first_text_run_presentation_layout(&strict)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&strict)["writing_mode"],
        writing_mode
    );

    let loose_full_stop = find_rich_text_cluster_object(&loose, "。", 36, 39);
    let loose_open = find_rich_text_cluster_object(&loose, "「", 39, 42);
    assert_next_paragraph_column(
        loose_full_stop,
        loose_open,
        next_column_moves_right,
        "loose published-style paragraph may break between closing and opening punctuation",
    );

    let person = find_rich_text_cluster_object(&strict, "人", 33, 36);
    let strict_full_stop = find_rich_text_cluster_object(&strict, "。", 36, 39);
    let strict_open = find_rich_text_cluster_object(&strict, "「", 39, 42);
    let river = find_rich_text_cluster_object(&strict, "川", 42, 45);
    let close = find_rich_text_cluster_object(&strict, "」", 45, 48);
    assert_vertical_cluster_after(
        person,
        strict_full_stop,
        "strict paragraph class mix keeps closing punctuation after its base",
    );
    assert_vertical_cluster_after(
        strict_full_stop,
        strict_open,
        "strict paragraph class mix keeps adjacent closing/opening punctuation together",
    );
    assert_vertical_cluster_after(
        strict_open,
        river,
        "strict paragraph class mix keeps opening punctuation with its base",
    );
    assert_vertical_cluster_after(
        river,
        close,
        "strict paragraph class mix keeps closing bracket with its base",
    );
    assert_eq!(
        strict_open["rich_text_ref"]["vertical_form"],
        "rotated_alternate"
    );
    assert_rich_text_object_has_mask_capture(
        strict_open,
        "strict paragraph class-mix opening cluster",
    );
}

fn observe_native_jlreq_paragraph_class_mix_fixture(
    writing_mode: &str,
    strictness: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!("agent-observe-native-{writing_mode}-jlreq-paragraph-class-mix-{strictness}"),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.{strictness})[#size(32px)[天地春夏秋冬月火、山々人。「川」あっいおーえ―中・外………終]][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report(&path)
}

fn assert_native_strict_jlreq_paragraph_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-strict-jlreq-paragraph-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[#size(32px)[天地春夏秋冬月火、山々人。「川」あっいおーえ―中・外………終]][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-strict-jlreq-paragraph-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 13,
                range: arcweft_text_model::RichTextRange::new(39, 42),
            },
        ))
        .attachment(&raw_path, capture_kind);

    let opening = assert_native_strict_jlreq_paragraph_class_mix_attached_opening(&json);
    capture_kind.assert_crop_with_transparency(&json, opening, &raw_path);
}

fn assert_native_strict_jlreq_paragraph_class_mix_attached_opening(
    json: &serde_json::Value,
) -> &serde_json::Value {
    assert_eq!(
        first_text_run_presentation_layout(json)["jlreq_strictness"],
        "strict"
    );
    let person = find_rich_text_cluster_object(json, "人", 33, 36);
    let full_stop = find_rich_text_cluster_object(json, "。", 36, 39);
    let opening = find_rich_text_cluster_object(json, "「", 39, 42);
    let river = find_rich_text_cluster_object(json, "川", 42, 45);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class-mix raw crop keeps closing punctuation after its base",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class-mix raw crop keeps adjacent closing/opening punctuation together",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class-mix raw crop keeps opening punctuation with its base",
    );
    assert_eq!(opening["rich_text_ref"]["orientation"], "sideways_cw");
    assert_eq!(
        opening["rich_text_ref"]["vertical_form"],
        "rotated_alternate"
    );
    opening
}

fn assert_native_published_jlreq_plain_western_word_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_published_jlreq_plain_western_word_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_plain_western_word_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_plain_western_word_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-plain-western-word-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬Web人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_plain_western_word_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-plain-western-word-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬Web人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-plain-western-word-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Glyph {
                index: 8,
                range: arcweft_text_model::RichTextRange::new(20, 21),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let word_end =
        assert_native_published_jlreq_plain_western_word_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, word_end, &raw_path);
}

fn assert_native_published_jlreq_plain_western_word_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    assert_atomic_sideways_word(
        json,
        "Web",
        18,
        21,
        &[("W", 18, 19), ("e", 19, 20), ("b", 20, 21)],
    );
    let last = find_rich_text_glyph_object(json, "b", 20, 21);

    let person = find_rich_text_cluster_object(json, "人", 21, 24);
    let full_stop = find_rich_text_cluster_object(json, "。", 24, 27);
    let opening = find_rich_text_cluster_object(json, "「", 27, 30);
    let river = find_rich_text_cluster_object(json, "川", 30, 33);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a plain Western word",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a plain Western word",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a plain Western word",
    );
    assert_rich_text_object_has_mask_capture(
        last,
        &format!("{writing_mode} published JLREQ plain Western word class-mix final letter"),
    );
    assert_eq!(last["rich_text_ref"]["orientation"], "sideways_cw");
    last
}

fn assert_native_published_jlreq_western_word_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_published_jlreq_western_word_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_western_word_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_western_word_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!("agent-observe-native-{writing_mode}-published-jlreq-western-word-class-mix"),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬Web-Test人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_western_word_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-western-word-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬Web-Test人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-western-word-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 7,
                range: arcweft_text_model::RichTextRange::new(21, 22),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let hyphen = assert_native_published_jlreq_western_word_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, hyphen, &raw_path);
}

fn assert_native_published_jlreq_western_word_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let before_hyphen = assert_atomic_sideways_word(
        json,
        "Web",
        18,
        21,
        &[("W", 18, 19), ("e", 19, 20), ("b", 20, 21)],
    );
    let hyphen = find_rich_text_cluster_object(json, "-", 21, 22);
    let after_hyphen = assert_atomic_sideways_word(
        json,
        "Test",
        22,
        26,
        &[("T", 22, 23), ("e", 23, 24), ("s", 24, 25), ("t", 25, 26)],
    );
    assert_vertical_cluster_after(
        before_hyphen,
        hyphen,
        "published JLREQ Western word class mix keeps the word-internal hyphen attached",
    );
    assert_vertical_cluster_after(
        hyphen,
        after_hyphen,
        "published JLREQ Western word class mix keeps letters after the hyphen attached",
    );

    let person = find_rich_text_cluster_object(json, "人", 26, 29);
    let full_stop = find_rich_text_cluster_object(json, "。", 29, 32);
    let opening = find_rich_text_cluster_object(json, "「", 32, 35);
    let river = find_rich_text_cluster_object(json, "川", 35, 38);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a Western word",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a Western word",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a Western word",
    );
    assert_rich_text_object_has_mask_capture(
        hyphen,
        &format!("{writing_mode} published JLREQ Western word class-mix hyphen"),
    );
    assert_eq!(hyphen["rich_text_ref"]["orientation"], "sideways_cw");
    hyphen
}

fn assert_native_published_jlreq_apostrophe_western_word_class_mix_geometry(writing_mode: &str) {
    for case in native_published_jlreq_apostrophe_western_word_class_mix_cases() {
        let json = observe_native_published_jlreq_apostrophe_western_word_class_mix_fixture(
            writing_mode,
            case,
        );
        assert_native_rich_text_layer_image_has_content(&json);
        assert_eq!(
            first_text_run_presentation_layout(&json)["jlreq_strictness"],
            "strict"
        );
        assert_eq!(
            first_text_run_presentation_layout(&json)["writing_mode"],
            writing_mode
        );
        assert_native_published_jlreq_apostrophe_western_word_class_mix_objects(
            &json,
            writing_mode,
            case,
        );
    }
}

fn observe_native_published_jlreq_apostrophe_western_word_class_mix_fixture(
    writing_mode: &str,
    case: NativeApostropheWesternWordClassMixCase,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-apostrophe-western-word-class-mix-{}",
            case.label
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{}][p]
}}
"#,
            case.text
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_apostrophe_western_word_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    for case in native_published_jlreq_apostrophe_western_word_class_mix_cases() {
        assert_native_published_jlreq_apostrophe_western_word_class_mix_case_raw_crop(
            writing_mode,
            capture_kind,
            case,
        );
    }
}

fn assert_native_published_jlreq_apostrophe_western_word_class_mix_case_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
    case: NativeApostropheWesternWordClassMixCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-apostrophe-western-word-class-mix-{}-{capture_kind}",
        case.label
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{}][p]
}}
"#,
            case.text
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-apostrophe-western-word-class-mix-{}-{capture_kind}.rgba",
        case.label
    ));

    let json = path
        .text_capture(case.capture_target)
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let apostrophe = assert_native_published_jlreq_apostrophe_western_word_class_mix_objects(
        &json,
        writing_mode,
        case,
    );
    capture_kind.assert_crop_with_transparency(&json, apostrophe, &raw_path);
}

fn assert_native_published_jlreq_apostrophe_western_word_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
    case: NativeApostropheWesternWordClassMixCase,
) -> &'report serde_json::Value {
    let first = find_rich_text_cluster_object(json, "O", 18, 19);
    let apostrophe = find_rich_text_cluster_object(
        json,
        case.apostrophe,
        case.apostrophe_start,
        case.apostrophe_end,
    );
    let after_apostrophe =
        find_rich_text_cluster_object(json, "K", case.after_start, case.after_end);
    assert_vertical_cluster_after(
        first,
        apostrophe,
        "published JLREQ apostrophe Western word class mix keeps apostrophe with preceding letter",
    );
    assert_vertical_cluster_after(
        apostrophe,
        after_apostrophe,
        "published JLREQ apostrophe Western word class mix keeps following letter attached",
    );

    let person = find_rich_text_cluster_object(json, "人", case.person_start, case.person_end);
    let full_stop = find_rich_text_cluster_object(json, "。", case.person_end, case.full_stop_end);
    let opening = find_rich_text_cluster_object(json, "「", case.full_stop_end, case.opening_end);
    let river = find_rich_text_cluster_object(json, "川", case.opening_end, case.river_end);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after an apostrophe Western word",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after an apostrophe Western word",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after an apostrophe Western word",
    );
    assert_rich_text_object_has_mask_capture(
        apostrophe,
        &format!(
            "{writing_mode} published JLREQ apostrophe Western word class-mix {} apostrophe",
            case.label
        ),
    );
    apostrophe
}

#[derive(Clone, Copy)]
struct NativeApostropheWesternWordClassMixCase {
    label: &'static str,
    text: &'static str,
    apostrophe: &'static str,
    capture_target: NativeTextCaptureTarget,
    apostrophe_start: u64,
    apostrophe_end: u64,
    after_start: u64,
    after_end: u64,
    person_start: u64,
    person_end: u64,
    full_stop_end: u64,
    opening_end: u64,
    river_end: u64,
}

const fn native_published_jlreq_apostrophe_western_word_class_mix_cases()
-> [NativeApostropheWesternWordClassMixCase; 2] {
    [
        NativeApostropheWesternWordClassMixCase {
            label: "ascii",
            text: "天地春夏秋冬O'K人。「川」あっいおーえ―中・外………終",
            apostrophe: "'",
            capture_target: NativeTextCaptureTarget::element(
                0,
                0,
                NativeTextElementTarget::Cluster {
                    index: 7,
                    range: arcweft_text_model::RichTextRange::new(19, 20),
                },
            ),
            apostrophe_start: 19,
            apostrophe_end: 20,
            after_start: 20,
            after_end: 21,
            person_start: 21,
            person_end: 24,
            full_stop_end: 27,
            opening_end: 30,
            river_end: 33,
        },
        NativeApostropheWesternWordClassMixCase {
            label: "typographic",
            text: "天地春夏秋冬O’K人。「川」あっいおーえ―中・外………終",
            apostrophe: "’",
            capture_target: NativeTextCaptureTarget::element(
                0,
                0,
                NativeTextElementTarget::Cluster {
                    index: 7,
                    range: arcweft_text_model::RichTextRange::new(19, 22),
                },
            ),
            apostrophe_start: 19,
            apostrophe_end: 22,
            after_start: 22,
            after_end: 23,
            person_start: 23,
            person_end: 26,
            full_stop_end: 29,
            opening_end: 32,
            river_end: 35,
        },
    ]
}

fn assert_native_published_jlreq_accented_latin_word_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_published_jlreq_accented_latin_word_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_accented_latin_word_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_accented_latin_word_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-accented-latin-word-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬café人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_accented_latin_word_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-accented-latin-word-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬café人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-accented-latin-word-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Glyph {
                index: 9,
                range: arcweft_text_model::RichTextRange::new(21, 23),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let accented =
        assert_native_published_jlreq_accented_latin_word_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, accented, &raw_path);
}

fn assert_native_published_jlreq_accented_latin_word_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    assert_atomic_sideways_word(
        json,
        "café",
        18,
        23,
        &[("c", 18, 19), ("a", 19, 20), ("f", 20, 21), ("é", 21, 23)],
    );
    let accented = find_rich_text_glyph_object(json, "é", 21, 23);

    let person = find_rich_text_cluster_object(json, "人", 23, 26);
    let full_stop = find_rich_text_cluster_object(json, "。", 26, 29);
    let opening = find_rich_text_cluster_object(json, "「", 29, 32);
    let river = find_rich_text_cluster_object(json, "川", 32, 35);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after an accented Latin word",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after an accented Latin word",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after an accented Latin word",
    );
    assert_rich_text_object_has_mask_capture(
        accented,
        &format!("{writing_mode} published JLREQ accented Latin word class-mix accented grapheme"),
    );
    accented
}

fn assert_native_published_jlreq_decomposed_accented_latin_word_class_mix_geometry(
    writing_mode: &str,
) {
    let json = observe_native_published_jlreq_decomposed_accented_latin_word_class_mix_fixture(
        writing_mode,
    );
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_decomposed_accented_latin_word_class_mix_objects(
        &json,
        writing_mode,
    );
}

fn observe_native_published_jlreq_decomposed_accented_latin_word_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let text = "天地春夏秋冬cafe\u{301}人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-decomposed-accented-latin-word-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_decomposed_accented_latin_word_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-decomposed-accented-latin-word-class-mix-{capture_kind}"
    );
    let text = "天地春夏秋冬cafe\u{301}人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-decomposed-accented-latin-word-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Glyph {
                index: 9,
                range: arcweft_text_model::RichTextRange::new(21, 24),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let accented = assert_native_published_jlreq_decomposed_accented_latin_word_class_mix_objects(
        &json,
        writing_mode,
    );
    capture_kind.assert_crop_with_transparency(&json, accented, &raw_path);
}

fn assert_native_published_jlreq_decomposed_accented_latin_word_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    assert_atomic_sideways_word(
        json,
        "cafe\u{301}",
        18,
        24,
        &[
            ("c", 18, 19),
            ("a", 19, 20),
            ("f", 20, 21),
            ("e\u{301}", 21, 24),
        ],
    );
    let accented = find_rich_text_glyph_object(json, "e\u{301}", 21, 24);

    let person = find_rich_text_cluster_object(json, "人", 24, 27);
    let full_stop = find_rich_text_cluster_object(json, "。", 27, 30);
    let opening = find_rich_text_cluster_object(json, "「", 30, 33);
    let river = find_rich_text_cluster_object(json, "川", 33, 36);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a decomposed accented Latin word",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a decomposed accented Latin word",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a decomposed accented Latin word",
    );
    assert_rich_text_object_has_mask_capture(
        accented,
        &format!(
            "{writing_mode} published JLREQ decomposed accented Latin word class-mix accented grapheme"
        ),
    );
    assert_eq!(accented["rich_text_ref"]["orientation"], "sideways_cw");
    assert_eq!(accented["rich_text_ref"]["range"]["start"], 21);
    assert_eq!(accented["rich_text_ref"]["range"]["end"], 24);
    accented
}

fn assert_native_zwj_grapheme_strict_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_zwj_grapheme_strict_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_zwj_grapheme_strict_class_mix_objects(&json, writing_mode);
}

fn observe_native_zwj_grapheme_strict_class_mix_fixture(writing_mode: &str) -> serde_json::Value {
    let text = "天地春夏秋冬👩‍💻人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &format!("agent-observe-native-{writing_mode}-zwj-grapheme-strict-class-mix"),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_zwj_grapheme_strict_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name =
        format!("agent-observe-native-{writing_mode}-zwj-grapheme-strict-class-mix-{capture_kind}");
    let text = "天地春夏秋冬👩‍💻人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-zwj-grapheme-strict-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 6,
                range: arcweft_text_model::RichTextRange::new(18, 29),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let cluster = assert_native_zwj_grapheme_strict_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, cluster, &raw_path);
}

fn assert_native_zwj_grapheme_strict_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let cluster = find_rich_text_cluster_object(json, "👩‍💻", 18, 29);
    assert_eq!(cluster["rich_text_ref"]["kind"], "glyph_cluster");
    assert_eq!(cluster["rich_text_ref"]["orientation"], "upright");
    assert_eq!(cluster["rich_text_ref"]["vertical_form"], "none");
    assert_eq!(cluster["rich_text_ref"]["range"]["start"], 18);
    assert_eq!(cluster["rich_text_ref"]["range"]["end"], 29);

    let person = find_rich_text_cluster_object(json, "人", 29, 32);
    let full_stop = find_rich_text_cluster_object(json, "。", 32, 35);
    let opening = find_rich_text_cluster_object(json, "「", 35, 38);
    let river = find_rich_text_cluster_object(json, "川", 38, 41);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a ZWJ grapheme",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a ZWJ grapheme",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a ZWJ grapheme",
    );
    assert_rich_text_object_has_mask_capture(
        cluster,
        &format!("{writing_mode} ZWJ grapheme strict class-mix cluster"),
    );
    cluster
}

fn assert_native_decomposed_kana_strict_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_decomposed_kana_strict_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_decomposed_kana_strict_class_mix_objects(&json, writing_mode);
}

fn observe_native_decomposed_kana_strict_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let text = "天地春夏秋冬か\u{3099}人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &format!("agent-observe-native-{writing_mode}-decomposed-kana-strict-class-mix"),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_decomposed_kana_strict_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-decomposed-kana-strict-class-mix-{capture_kind}"
    );
    let text = "天地春夏秋冬か\u{3099}人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-decomposed-kana-strict-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 6,
                range: arcweft_text_model::RichTextRange::new(18, 24),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let kana = assert_native_decomposed_kana_strict_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, kana, &raw_path);
}

fn assert_native_decomposed_kana_strict_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let kana = find_rich_text_cluster_object(json, "か\u{3099}", 18, 24);
    assert_eq!(kana["rich_text_ref"]["kind"], "glyph_cluster");
    assert_eq!(kana["rich_text_ref"]["orientation"], "upright");
    assert_eq!(kana["rich_text_ref"]["vertical_form"], "none");
    assert_eq!(kana["rich_text_ref"]["range"]["start"], 18);
    assert_eq!(kana["rich_text_ref"]["range"]["end"], 24);

    let person = find_rich_text_cluster_object(json, "人", 24, 27);
    let full_stop = find_rich_text_cluster_object(json, "。", 27, 30);
    let opening = find_rich_text_cluster_object(json, "「", 30, 33);
    let river = find_rich_text_cluster_object(json, "川", 33, 36);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a decomposed kana grapheme",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a decomposed kana grapheme",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a decomposed kana grapheme",
    );
    assert_rich_text_object_has_mask_capture(
        kana,
        &format!("{writing_mode} decomposed kana strict class-mix cluster"),
    );
    kana
}

fn assert_native_variation_selector_strict_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_variation_selector_strict_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_variation_selector_strict_class_mix_objects(&json, writing_mode);
}

fn observe_native_variation_selector_strict_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let text = "天地春夏秋冬漢\u{fe00}人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &format!("agent-observe-native-{writing_mode}-variation-selector-strict-class-mix"),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_variation_selector_strict_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-variation-selector-strict-class-mix-{capture_kind}"
    );
    let text = "天地春夏秋冬漢\u{fe00}人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-variation-selector-strict-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 6,
                range: arcweft_text_model::RichTextRange::new(18, 24),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let variant = assert_native_variation_selector_strict_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, variant, &raw_path);
}

fn assert_native_variation_selector_strict_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let variant = find_rich_text_cluster_object(json, "漢\u{fe00}", 18, 24);
    assert_eq!(variant["rich_text_ref"]["kind"], "glyph_cluster");
    assert_eq!(variant["rich_text_ref"]["orientation"], "upright");
    assert_eq!(variant["rich_text_ref"]["vertical_form"], "none");
    assert_eq!(variant["rich_text_ref"]["range"]["start"], 18);
    assert_eq!(variant["rich_text_ref"]["range"]["end"], 24);

    let person = find_rich_text_cluster_object(json, "人", 24, 27);
    let full_stop = find_rich_text_cluster_object(json, "。", 27, 30);
    let opening = find_rich_text_cluster_object(json, "「", 30, 33);
    let river = find_rich_text_cluster_object(json, "川", 33, 36);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a variation-selector grapheme",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a variation-selector grapheme",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a variation-selector grapheme",
    );
    assert_rich_text_object_has_mask_capture(
        variant,
        &format!("{writing_mode} variation selector strict class-mix cluster"),
    );
    variant
}

fn assert_native_emoji_modifier_strict_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_emoji_modifier_strict_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_emoji_modifier_strict_class_mix_objects(&json, writing_mode);
}

fn observe_native_emoji_modifier_strict_class_mix_fixture(writing_mode: &str) -> serde_json::Value {
    let text = "天地春夏秋冬👍🏽人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &format!("agent-observe-native-{writing_mode}-emoji-modifier-strict-class-mix"),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_emoji_modifier_strict_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-emoji-modifier-strict-class-mix-{capture_kind}"
    );
    let text = "天地春夏秋冬👍🏽人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-emoji-modifier-strict-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 6,
                range: arcweft_text_model::RichTextRange::new(18, 26),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let emoji = assert_native_emoji_modifier_strict_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, emoji, &raw_path);
}

fn assert_native_emoji_modifier_strict_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let emoji = find_rich_text_cluster_object(json, "👍🏽", 18, 26);
    assert_eq!(emoji["rich_text_ref"]["kind"], "glyph_cluster");
    assert_eq!(emoji["rich_text_ref"]["orientation"], "upright");
    assert_eq!(emoji["rich_text_ref"]["vertical_form"], "none");
    assert_eq!(emoji["rich_text_ref"]["range"]["start"], 18);
    assert_eq!(emoji["rich_text_ref"]["range"]["end"], 26);

    let person = find_rich_text_cluster_object(json, "人", 26, 29);
    let full_stop = find_rich_text_cluster_object(json, "。", 29, 32);
    let opening = find_rich_text_cluster_object(json, "「", 32, 35);
    let river = find_rich_text_cluster_object(json, "川", 35, 38);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after an emoji modifier grapheme",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after an emoji modifier grapheme",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after an emoji modifier grapheme",
    );
    assert_rich_text_object_has_mask_capture(
        emoji,
        &format!("{writing_mode} emoji modifier strict class-mix cluster"),
    );
    emoji
}

fn assert_native_regional_indicator_strict_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_regional_indicator_strict_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_regional_indicator_strict_class_mix_objects(&json, writing_mode);
}

fn observe_native_regional_indicator_strict_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let text = "天地春夏秋冬🇯🇵人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &format!("agent-observe-native-{writing_mode}-regional-indicator-strict-class-mix"),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_regional_indicator_strict_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-regional-indicator-strict-class-mix-{capture_kind}"
    );
    let text = "天地春夏秋冬🇯🇵人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-regional-indicator-strict-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 6,
                range: arcweft_text_model::RichTextRange::new(18, 26),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let flag = assert_native_regional_indicator_strict_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, flag, &raw_path);
}

fn assert_native_regional_indicator_strict_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let flag = find_rich_text_cluster_object(json, "🇯🇵", 18, 26);
    assert_eq!(flag["rich_text_ref"]["kind"], "glyph_cluster");
    assert_eq!(flag["rich_text_ref"]["orientation"], "upright");
    assert_eq!(flag["rich_text_ref"]["vertical_form"], "none");
    assert_eq!(flag["rich_text_ref"]["range"]["start"], 18);
    assert_eq!(flag["rich_text_ref"]["range"]["end"], 26);

    let person = find_rich_text_cluster_object(json, "人", 26, 29);
    let full_stop = find_rich_text_cluster_object(json, "。", 29, 32);
    let opening = find_rich_text_cluster_object(json, "「", 32, 35);
    let river = find_rich_text_cluster_object(json, "川", 35, 38);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a regional-indicator grapheme",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a regional-indicator grapheme",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a regional-indicator grapheme",
    );
    assert_rich_text_object_has_mask_capture(
        flag,
        &format!("{writing_mode} regional indicator strict class-mix cluster"),
    );
    flag
}

fn assert_native_keycap_strict_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_keycap_strict_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_keycap_strict_class_mix_objects(&json, writing_mode);
}

fn observe_native_keycap_strict_class_mix_fixture(writing_mode: &str) -> serde_json::Value {
    let text = "天地春夏秋冬1️⃣人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &format!("agent-observe-native-{writing_mode}-keycap-strict-class-mix"),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_keycap_strict_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name =
        format!("agent-observe-native-{writing_mode}-keycap-strict-class-mix-{capture_kind}");
    let text = "天地春夏秋冬1️⃣人。「川」あっいおーえ―中・外………終";
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-keycap-strict-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 6,
                range: arcweft_text_model::RichTextRange::new(18, 25),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let keycap = assert_native_keycap_strict_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, keycap, &raw_path);
}

fn assert_native_keycap_strict_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let keycap = find_rich_text_cluster_object(json, "1️⃣", 18, 25);
    assert_eq!(keycap["rich_text_ref"]["kind"], "glyph_cluster");
    assert_eq!(keycap["rich_text_ref"]["orientation"], "upright");
    assert_eq!(keycap["rich_text_ref"]["vertical_form"], "none");
    assert_eq!(keycap["rich_text_ref"]["range"]["start"], 18);
    assert_eq!(keycap["rich_text_ref"]["range"]["end"], 25);

    let person = find_rich_text_cluster_object(json, "人", 25, 28);
    let full_stop = find_rich_text_cluster_object(json, "。", 28, 31);
    let opening = find_rich_text_cluster_object(json, "「", 31, 34);
    let river = find_rich_text_cluster_object(json, "川", 34, 37);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a keycap grapheme",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a keycap grapheme",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a keycap grapheme",
    );
    assert_rich_text_object_has_mask_capture(
        keycap,
        &format!("{writing_mode} keycap strict class-mix cluster"),
    );
    keycap
}

#[derive(Clone, Copy)]
struct NativeUnitClassMixCase {
    label: &'static str,
    text: &'static str,
    number: Option<ClusterSample>,
    symbols: [&'static str; 2],
    second_glyph: usize,
}

impl NativeUnitClassMixCase {
    const SYMBOLS: [Self; 2] = [
        Self {
            label: "unit-symbol-latin",
            text: "天地春夏秋冬kg人。「川」あっいおーえ―中・外………終",
            number: None,
            symbols: ["k", "g"],
            second_glyph: 7,
        },
        Self {
            label: "unit-symbol-greek-latin",
            text: "天地春夏秋冬μm人。「川」あっいおーえ―中・外………終",
            number: None,
            symbols: ["μ", "m"],
            second_glyph: 7,
        },
    ];
    const NUMBERED: [Self; 2] = [
        Self {
            label: "numeric-unit-latin",
            text: "天地春夏秋冬3kg人。「川」あっいおーえ―中・外………終",
            number: Some(ClusterSample::at(18, "3")),
            symbols: ["k", "g"],
            second_glyph: 8,
        },
        Self {
            label: "numeric-unit-greek-latin",
            text: "天地春夏秋冬3μm人。「川」あっいおーえ―中・外………終",
            number: Some(ClusterSample::at(18, "3")),
            symbols: ["μ", "m"],
            second_glyph: 8,
        },
    ];

    fn fixture(self, writing_mode: &str) -> NativeCliFixture {
        temp_native_cli_fixture(
            &format!("agent-observe-native-{writing_mode}-jlreq-{}", self.label),
            &format!(
                r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{}][p]
}}
"#,
                self.text
            ),
        )
    }

    fn unit_start(self) -> usize {
        self.number
            .map_or("天地春夏秋冬".len(), |number| number.range.end)
    }

    fn second_range(self) -> arcweft_text_model::RichTextRange {
        let second = self.unit_start() + self.symbols[0].len();
        arcweft_text_model::RichTextRange::new(second, second + self.symbols[1].len())
    }

    fn assert_geometry(self, writing_mode: &str) {
        let json = observe_native_rich_text_layer_report_with_viewport(
            &self.fixture(writing_mode),
            1280,
            900,
        );
        assert_native_rich_text_layer_image_has_content(&json);
        let layout = first_text_run_presentation_layout(&json);
        assert_eq!(layout["jlreq_strictness"], "strict");
        assert_eq!(layout["writing_mode"], writing_mode);
        self.assert_objects(&json);
    }

    fn assert_capture(self, writing_mode: &str, kind: NativeCaptureCase) {
        let fixture = self.fixture(writing_mode);
        let dir = temp_dir(&format!("native-{writing_mode}-{}-{kind}", self.label));
        let path = dir.path().join("unit.rgba");
        let target = NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Glyph {
                index: self.second_glyph,
                range: self.second_range(),
            },
        );
        let json = fixture
            .text_capture(target)
            .viewport(1280, 900)
            .attachment(&path, kind);
        let second = self.assert_objects(&json);
        kind.assert_crop_with_transparency(&json, second, &path);
    }

    fn assert_objects(self, json: &serde_json::Value) -> &serde_json::Value {
        let [first, last] = self.symbols;
        let range = self.second_range();
        let start = self.unit_start() as u64;
        let middle = range.start as u64;
        let end = range.end as u64;
        let unit = assert_atomic_sideways_word(
            json,
            &self.symbols.concat(),
            start,
            end,
            &[(first, start, middle), (last, middle, end)],
        );
        if let Some(number) = self.number {
            assert_vertical_cluster_after(
                number.find_in(json),
                unit,
                "the unit follows its number",
            );
        }
        let second = find_rich_text_glyph_object(json, last, middle, end);
        assert_rich_text_object_has_mask_capture(second, self.label);

        let mut cursor = range.end;
        let [person, full_stop, opening, river] = ["人", "。", "「", "川"].map(|text| {
            let cluster = ClusterSample::at(cursor, text);
            cursor = cluster.range.end;
            cluster.find_in(json)
        });
        assert_vertical_cluster_after(person, full_stop, "closing punctuation follows text");
        assert_vertical_cluster_after(
            full_stop,
            opening,
            "adjacent closing and opening punctuation",
        );
        assert_vertical_cluster_after(opening, river, "opening punctuation stays with its base");
        second
    }
}

fn assert_native_published_jlreq_numeric_separator_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_published_jlreq_numeric_separator_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_numeric_separator_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_numeric_separator_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!("agent-observe-native-{writing_mode}-published-jlreq-numeric-separator-class-mix"),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬1,234.56人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_numeric_separator_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-numeric-separator-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬1,234.56人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-numeric-separator-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 9,
                range: arcweft_text_model::RichTextRange::new(23, 24),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let decimal_point =
        assert_native_published_jlreq_numeric_separator_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, decimal_point, &raw_path);
}

fn assert_native_published_jlreq_numeric_separator_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let first_digit = find_rich_text_cluster_object(json, "1", 18, 19);
    let comma = find_rich_text_cluster_object(json, ",", 19, 20);
    let middle_digits = find_rich_text_cluster_object(json, "234", 20, 23);
    let decimal_point = find_rich_text_cluster_object(json, ".", 23, 24);
    let final_digits = find_rich_text_cluster_object(json, "56", 24, 26);
    assert_vertical_cluster_after(
        first_digit,
        comma,
        "published JLREQ numeric separator class mix keeps comma with preceding digit",
    );
    assert_vertical_cluster_after(
        comma,
        middle_digits,
        "published JLREQ numeric separator class mix keeps digits after comma attached",
    );
    assert_vertical_cluster_after(
        middle_digits,
        decimal_point,
        "published JLREQ numeric separator class mix keeps decimal point with preceding digits",
    );
    assert_vertical_cluster_after(
        decimal_point,
        final_digits,
        "published JLREQ numeric separator class mix keeps digits after decimal point attached",
    );

    let person = find_rich_text_cluster_object(json, "人", 26, 29);
    let full_stop = find_rich_text_cluster_object(json, "。", 29, 32);
    let opening = find_rich_text_cluster_object(json, "「", 32, 35);
    let river = find_rich_text_cluster_object(json, "川", 35, 38);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a numeric separator sequence",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a numeric separator sequence",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a numeric separator sequence",
    );
    assert_rich_text_object_has_mask_capture(
        comma,
        &format!("{writing_mode} published JLREQ numeric separator class-mix comma"),
    );
    assert_rich_text_object_has_mask_capture(
        decimal_point,
        &format!("{writing_mode} published JLREQ numeric separator class-mix decimal point"),
    );
    assert_eq!(decimal_point["rich_text_ref"]["orientation"], "sideways_cw");
    decimal_point
}

fn assert_native_published_jlreq_prefixed_abbreviation_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_published_jlreq_prefixed_abbreviation_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_prefixed_abbreviation_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_prefixed_abbreviation_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-prefixed-abbreviation-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬$123人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_prefixed_abbreviation_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-prefixed-abbreviation-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬$123人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-prefixed-abbreviation-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 6,
                range: arcweft_text_model::RichTextRange::new(18, 19),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let prefix =
        assert_native_published_jlreq_prefixed_abbreviation_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, prefix, &raw_path);
}

fn assert_native_published_jlreq_prefixed_abbreviation_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let prefix = find_rich_text_cluster_object(json, "$", 18, 19);
    let digits = find_rich_text_cluster_object(json, "123", 19, 22);
    assert_vertical_cluster_after(
        prefix,
        digits,
        "published JLREQ prefixed abbreviation class mix keeps digits with prefix",
    );

    let person = find_rich_text_cluster_object(json, "人", 22, 25);
    let full_stop = find_rich_text_cluster_object(json, "。", 25, 28);
    let opening = find_rich_text_cluster_object(json, "「", 28, 31);
    let river = find_rich_text_cluster_object(json, "川", 31, 34);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a prefixed abbreviation",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a prefixed abbreviation",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a prefixed abbreviation",
    );
    assert_rich_text_object_has_mask_capture(
        prefix,
        &format!("{writing_mode} published JLREQ prefixed abbreviation class-mix prefix"),
    );
    assert_eq!(prefix["rich_text_ref"]["orientation"], "sideways_cw");
    prefix
}

fn assert_native_published_jlreq_cent_prefixed_abbreviation_class_mix_geometry(writing_mode: &str) {
    let json =
        observe_native_published_jlreq_cent_prefixed_abbreviation_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_cent_prefixed_abbreviation_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_cent_prefixed_abbreviation_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-cent-prefixed-abbreviation-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬¢123人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_cent_prefixed_abbreviation_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-cent-prefixed-abbreviation-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬¢123人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-cent-prefixed-abbreviation-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 6,
                range: arcweft_text_model::RichTextRange::new(18, 20),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let prefix = assert_native_published_jlreq_cent_prefixed_abbreviation_class_mix_objects(
        &json,
        writing_mode,
    );
    capture_kind.assert_crop_with_transparency(&json, prefix, &raw_path);
}

fn assert_native_published_jlreq_cent_prefixed_abbreviation_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let prefix = find_rich_text_cluster_object(json, "¢", 18, 20);
    let digits = find_rich_text_cluster_object(json, "123", 20, 23);
    assert_vertical_cluster_after(
        prefix,
        digits,
        "published JLREQ cent-prefixed abbreviation class mix keeps digits with prefix",
    );

    let person = find_rich_text_cluster_object(json, "人", 23, 26);
    let full_stop = find_rich_text_cluster_object(json, "。", 26, 29);
    let opening = find_rich_text_cluster_object(json, "「", 29, 32);
    let river = find_rich_text_cluster_object(json, "川", 32, 35);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a cent-prefixed abbreviation",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a cent-prefixed abbreviation",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a cent-prefixed abbreviation",
    );
    assert_rich_text_object_has_mask_capture(
        prefix,
        &format!("{writing_mode} published JLREQ cent-prefixed abbreviation class-mix prefix"),
    );
    assert_eq!(prefix["rich_text_ref"]["orientation"], "sideways_cw");
    prefix
}

fn assert_native_published_jlreq_yen_prefixed_abbreviation_class_mix_geometry(writing_mode: &str) {
    for label in ["yen-prefix", "fullwidth-yen-prefix"] {
        let json = observe_native_published_jlreq_yen_prefixed_abbreviation_class_mix_fixture(
            writing_mode,
            label,
        );
        assert_native_rich_text_layer_image_has_content(&json);
        assert_eq!(
            first_text_run_presentation_layout(&json)["jlreq_strictness"],
            "strict"
        );
        assert_eq!(
            first_text_run_presentation_layout(&json)["writing_mode"],
            writing_mode
        );
        assert_native_published_jlreq_yen_prefixed_abbreviation_class_mix_objects(
            &json,
            writing_mode,
            label,
        );
    }
}

fn observe_native_published_jlreq_yen_prefixed_abbreviation_class_mix_fixture(
    writing_mode: &str,
    label: &str,
) -> serde_json::Value {
    let text = native_published_jlreq_yen_prefixed_abbreviation_class_mix_text(label);
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-{label}-abbreviation-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_yen_prefixed_abbreviation_class_mix_raw_crop(
    writing_mode: &str,
    label: &str,
    capture_kind: NativeCaptureCase,
) {
    let text = native_published_jlreq_yen_prefixed_abbreviation_class_mix_text(label);
    let capture_target =
        native_published_jlreq_yen_prefixed_abbreviation_class_mix_capture_target(label);
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-{label}-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-{label}-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(capture_target)
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let prefix = assert_native_published_jlreq_yen_prefixed_abbreviation_class_mix_objects(
        &json,
        writing_mode,
        label,
    );
    capture_kind.assert_crop_with_transparency(&json, prefix, &raw_path);
}

fn native_published_jlreq_yen_prefixed_abbreviation_class_mix_text(label: &str) -> &'static str {
    match label {
        "yen-prefix" => "天地春夏秋冬¥123人。「川」あっいおーえ―中・外………終",
        "fullwidth-yen-prefix" => "天地春夏秋冬￥123人。「川」あっいおーえ―中・外………終",
        _ => panic!("unknown native published JLREQ yen-prefixed abbreviation label {label}"),
    }
}

fn native_published_jlreq_yen_prefixed_abbreviation_class_mix_capture_target(
    label: &str,
) -> NativeTextCaptureTarget {
    match label {
        "yen-prefix" => NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 6,
                range: arcweft_text_model::RichTextRange::new(18, 20),
            },
        ),
        "fullwidth-yen-prefix" => NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 6,
                range: arcweft_text_model::RichTextRange::new(18, 21),
            },
        ),
        _ => panic!("unknown native published JLREQ yen-prefixed abbreviation label {label}"),
    }
}

fn assert_native_published_jlreq_yen_prefixed_abbreviation_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
    label: &str,
) -> &'report serde_json::Value {
    let (prefix_text, prefix_end, digits_end, person_end, full_stop_end, opening_end, river_end) =
        if label == "yen-prefix" {
            ("¥", 20, 23, 26, 29, 32, 35)
        } else {
            ("￥", 21, 24, 27, 30, 33, 36)
        };
    let prefix = find_rich_text_cluster_object(json, prefix_text, 18, prefix_end);
    let digits = find_rich_text_cluster_object(json, "123", prefix_end, digits_end);
    assert_vertical_cluster_after(
        prefix,
        digits,
        "published JLREQ yen-prefixed abbreviation class mix keeps digits with prefix",
    );

    let person = find_rich_text_cluster_object(json, "人", digits_end, person_end);
    let full_stop = find_rich_text_cluster_object(json, "。", person_end, full_stop_end);
    let opening = find_rich_text_cluster_object(json, "「", full_stop_end, opening_end);
    let river = find_rich_text_cluster_object(json, "川", opening_end, river_end);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a yen-prefixed abbreviation",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a yen-prefixed abbreviation",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a yen-prefixed abbreviation",
    );
    assert_rich_text_object_has_mask_capture(
        prefix,
        &format!("{writing_mode} published JLREQ {label} class-mix prefix"),
    );
    prefix
}

fn assert_native_published_jlreq_postfixed_abbreviation_class_mix_geometry(writing_mode: &str) {
    let json =
        observe_native_published_jlreq_postfixed_abbreviation_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_postfixed_abbreviation_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_postfixed_abbreviation_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-postfixed-abbreviation-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬50%人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_postfixed_abbreviation_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-postfixed-abbreviation-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬50%人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-postfixed-abbreviation-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 7,
                range: arcweft_text_model::RichTextRange::new(20, 21),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let suffix =
        assert_native_published_jlreq_postfixed_abbreviation_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, suffix, &raw_path);
}

fn assert_native_published_jlreq_postfixed_abbreviation_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let digits = find_rich_text_cluster_object(json, "50", 18, 20);
    let suffix = find_rich_text_cluster_object(json, "%", 20, 21);
    assert_vertical_cluster_after(
        digits,
        suffix,
        "published JLREQ postfixed abbreviation class mix keeps suffix with preceding digits",
    );

    let person = find_rich_text_cluster_object(json, "人", 21, 24);
    let full_stop = find_rich_text_cluster_object(json, "。", 24, 27);
    let opening = find_rich_text_cluster_object(json, "「", 27, 30);
    let river = find_rich_text_cluster_object(json, "川", 30, 33);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after a postfixed abbreviation",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a postfixed abbreviation",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a postfixed abbreviation",
    );
    assert_rich_text_object_has_mask_capture(
        suffix,
        &format!("{writing_mode} published JLREQ postfixed abbreviation class-mix suffix"),
    );
    assert_eq!(suffix["rich_text_ref"]["orientation"], "sideways_cw");
    suffix
}

fn assert_native_published_jlreq_ideographic_abbreviation_class_mix_geometry(writing_mode: &str) {
    for label in ["prefix-ideographic", "suffix-ideographic"] {
        let json = observe_native_published_jlreq_ideographic_abbreviation_class_mix_fixture(
            writing_mode,
            label,
        );
        assert_native_rich_text_layer_image_has_content(&json);
        assert_eq!(
            first_text_run_presentation_layout(&json)["jlreq_strictness"],
            "strict"
        );
        assert_eq!(
            first_text_run_presentation_layout(&json)["writing_mode"],
            writing_mode
        );
        assert_native_published_jlreq_ideographic_abbreviation_class_mix_objects(
            &json,
            writing_mode,
            label,
        );
    }
}

fn observe_native_published_jlreq_ideographic_abbreviation_class_mix_fixture(
    writing_mode: &str,
    label: &str,
) -> serde_json::Value {
    let text = native_published_jlreq_ideographic_abbreviation_class_mix_text(label);
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-{label}-abbreviation-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_ideographic_abbreviation_class_mix_raw_crop(
    writing_mode: &str,
    label: &str,
    capture_kind: NativeCaptureCase,
) {
    let text = native_published_jlreq_ideographic_abbreviation_class_mix_text(label);
    let capture_target =
        native_published_jlreq_ideographic_abbreviation_class_mix_capture_target(label);
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-{label}-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[{text}][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-{label}-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(capture_target)
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let target = assert_native_published_jlreq_ideographic_abbreviation_class_mix_objects(
        &json,
        writing_mode,
        label,
    );
    capture_kind.assert_crop_with_transparency(&json, target, &raw_path);
}

fn native_published_jlreq_ideographic_abbreviation_class_mix_text(label: &str) -> &'static str {
    match label {
        "prefix-ideographic" => "天地春夏秋冬$五人。「川」あっいおーえ―中・外………終",
        "suffix-ideographic" => "天地春夏秋冬五%人。「川」あっいおーえ―中・外………終",
        _ => panic!("unknown native published JLREQ ideographic abbreviation label {label}"),
    }
}

fn native_published_jlreq_ideographic_abbreviation_class_mix_capture_target(
    label: &str,
) -> NativeTextCaptureTarget {
    match label {
        "prefix-ideographic" => NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 6,
                range: arcweft_text_model::RichTextRange::new(18, 19),
            },
        ),
        "suffix-ideographic" => NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 7,
                range: arcweft_text_model::RichTextRange::new(21, 22),
            },
        ),
        _ => panic!("unknown native published JLREQ ideographic abbreviation label {label}"),
    }
}

fn assert_native_published_jlreq_ideographic_abbreviation_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
    label: &str,
) -> &'report serde_json::Value {
    let (leading, trailing, target) = if label == "prefix-ideographic" {
        let prefix = find_rich_text_cluster_object(json, "$", 18, 19);
        let ideographic_numeral = find_rich_text_cluster_object(json, "五", 19, 22);
        (prefix, ideographic_numeral, prefix)
    } else {
        let ideographic_numeral = find_rich_text_cluster_object(json, "五", 18, 21);
        let suffix = find_rich_text_cluster_object(json, "%", 21, 22);
        (ideographic_numeral, suffix, suffix)
    };
    assert_vertical_cluster_after(
        leading,
        trailing,
        "published JLREQ ideographic abbreviation class mix keeps mark and ideographic numeral attached",
    );

    let person = find_rich_text_cluster_object(json, "人", 22, 25);
    let full_stop = find_rich_text_cluster_object(json, "。", 25, 28);
    let opening = find_rich_text_cluster_object(json, "「", 28, 31);
    let river = find_rich_text_cluster_object(json, "川", 31, 34);
    assert_vertical_cluster_after(
        person,
        full_stop,
        "strict paragraph class mix still keeps closing punctuation after an ideographic abbreviation",
    );
    assert_vertical_cluster_after(
        full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after an ideographic abbreviation",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after an ideographic abbreviation",
    );
    assert_rich_text_object_has_mask_capture(
        target,
        &format!("{writing_mode} published JLREQ {label} class-mix target"),
    );
    target
}

fn assert_native_published_jlreq_reference_mark_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_published_jlreq_reference_mark_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_reference_mark_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_reference_mark_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!("agent-observe-native-{writing_mode}-published-jlreq-reference-mark-class-mix"),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬本¹²。人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_reference_mark_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-reference-mark-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬本¹²。人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-reference-mark-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 9,
                range: arcweft_text_model::RichTextRange::new(25, 28),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let reference_full_stop =
        assert_native_published_jlreq_reference_mark_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, reference_full_stop, &raw_path);
}

fn assert_native_published_jlreq_reference_mark_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let body = find_rich_text_cluster_object(json, "本", 18, 21);
    let first_mark = find_rich_text_cluster_object(json, "¹", 21, 23);
    let second_mark = find_rich_text_cluster_object(json, "²", 23, 25);
    let reference_full_stop = find_rich_text_cluster_object(json, "。", 25, 28);
    assert_vertical_cluster_after(
        body,
        first_mark,
        "published JLREQ reference mark class mix keeps mark with preceding main text",
    );
    assert_vertical_cluster_after(
        first_mark,
        second_mark,
        "published JLREQ reference mark class mix keeps reference digits together",
    );
    assert_eq!(
        agent_json_bbox_x(&second_mark["bbox"]),
        agent_json_bbox_x(&reference_full_stop["bbox"]),
        "published JLREQ reference mark class mix keeps following full stop in the reference column"
    );
    assert!(
        agent_json_bbox_bottom(&reference_full_stop["bbox"])
            > agent_json_bbox_y(&second_mark["bbox"]),
        "published JLREQ reference mark class mix keeps following full stop attached"
    );

    let person = find_rich_text_cluster_object(json, "人", 28, 31);
    let strict_full_stop = find_rich_text_cluster_object(json, "。", 31, 34);
    let opening = find_rich_text_cluster_object(json, "「", 34, 37);
    let river = find_rich_text_cluster_object(json, "川", 37, 40);
    assert_vertical_cluster_after(
        person,
        strict_full_stop,
        "strict paragraph class mix still keeps closing punctuation after a reference mark sequence",
    );
    assert_vertical_cluster_after(
        strict_full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a reference mark sequence",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a reference mark sequence",
    );
    assert_rich_text_object_has_mask_capture(
        second_mark,
        &format!("{writing_mode} published JLREQ reference mark class-mix second mark"),
    );
    assert_rich_text_object_has_mask_capture(
        reference_full_stop,
        &format!("{writing_mode} published JLREQ reference mark class-mix full stop"),
    );
    reference_full_stop
}

fn assert_native_published_jlreq_parenthesized_reference_mark_class_mix_geometry(
    writing_mode: &str,
) {
    let json =
        observe_native_published_jlreq_parenthesized_reference_mark_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_parenthesized_reference_mark_class_mix_objects(
        &json,
        writing_mode,
    );
}

fn observe_native_published_jlreq_parenthesized_reference_mark_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-parenthesized-reference-mark-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬本⁽¹⁾。人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_parenthesized_reference_mark_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-parenthesized-reference-mark-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬本⁽¹⁾。人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-parenthesized-reference-mark-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 10,
                range: arcweft_text_model::RichTextRange::new(29, 32),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let reference_full_stop =
        assert_native_published_jlreq_parenthesized_reference_mark_class_mix_objects(
            &json,
            writing_mode,
        );
    capture_kind.assert_crop_with_transparency(&json, reference_full_stop, &raw_path);
}

fn assert_native_published_jlreq_parenthesized_reference_mark_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let body = find_rich_text_cluster_object(json, "本", 18, 21);
    let open = find_rich_text_cluster_object(json, "⁽", 21, 24);
    let mark = find_rich_text_cluster_object(json, "¹", 24, 26);
    let close = find_rich_text_cluster_object(json, "⁾", 26, 29);
    let reference_full_stop = find_rich_text_cluster_object(json, "。", 29, 32);
    assert_vertical_cluster_after(
        body,
        open,
        "published JLREQ parenthesized reference mark class mix keeps opening with main text",
    );
    assert_vertical_cluster_after(
        open,
        mark,
        "published JLREQ parenthesized reference mark class mix keeps digit with opening",
    );
    assert_vertical_cluster_after(
        mark,
        close,
        "published JLREQ parenthesized reference mark class mix keeps closing with digit",
    );
    assert_eq!(
        agent_json_bbox_x(&close["bbox"]),
        agent_json_bbox_x(&reference_full_stop["bbox"]),
        "published JLREQ parenthesized reference mark class mix keeps following full stop in the reference column"
    );
    assert!(
        agent_json_bboxes_intersect(&close["bbox"], &reference_full_stop["bbox"]),
        "published JLREQ parenthesized reference mark class mix keeps following full stop attached"
    );

    let person = find_rich_text_cluster_object(json, "人", 32, 35);
    let strict_full_stop = find_rich_text_cluster_object(json, "。", 35, 38);
    let opening = find_rich_text_cluster_object(json, "「", 38, 41);
    let river = find_rich_text_cluster_object(json, "川", 41, 44);
    assert_vertical_cluster_after(
        person,
        strict_full_stop,
        "strict paragraph class mix still keeps closing punctuation after a parenthesized reference mark sequence",
    );
    assert_vertical_cluster_after(
        strict_full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a parenthesized reference mark sequence",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a parenthesized reference mark sequence",
    );
    assert_rich_text_object_has_mask_capture(
        close,
        &format!("{writing_mode} published JLREQ parenthesized reference mark class-mix closing"),
    );
    assert_rich_text_object_has_mask_capture(
        reference_full_stop,
        &format!("{writing_mode} published JLREQ parenthesized reference mark class-mix full stop"),
    );
    reference_full_stop
}

fn assert_native_published_jlreq_temperature_suffix_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_published_jlreq_temperature_suffix_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_temperature_suffix_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_temperature_suffix_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-temperature-suffix-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬25℃人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_temperature_suffix_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-temperature-suffix-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬25℃人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-temperature-suffix-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 7,
                range: arcweft_text_model::RichTextRange::new(20, 23),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let suffix =
        assert_native_published_jlreq_temperature_suffix_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, suffix, &raw_path);
}

fn assert_native_published_jlreq_temperature_suffix_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let digits = find_rich_text_cluster_object(json, "25", 18, 20);
    let suffix = find_rich_text_cluster_object(json, "℃", 20, 23);
    assert_vertical_cluster_after(
        digits,
        suffix,
        "published JLREQ temperature suffix class mix keeps suffix with preceding digits",
    );

    let person = find_rich_text_cluster_object(json, "人", 23, 26);
    let strict_full_stop = find_rich_text_cluster_object(json, "。", 26, 29);
    let opening = find_rich_text_cluster_object(json, "「", 29, 32);
    let river = find_rich_text_cluster_object(json, "川", 32, 35);
    assert_vertical_cluster_after(
        person,
        strict_full_stop,
        "strict paragraph class mix still keeps closing punctuation after a temperature suffix",
    );
    assert_vertical_cluster_after(
        strict_full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a temperature suffix",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a temperature suffix",
    );
    assert_rich_text_object_has_mask_capture(
        suffix,
        &format!("{writing_mode} published JLREQ temperature suffix class-mix suffix"),
    );
    suffix
}

fn assert_native_published_jlreq_decomposed_temperature_class_mix_geometry(writing_mode: &str) {
    let json =
        observe_native_published_jlreq_decomposed_temperature_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_decomposed_temperature_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_decomposed_temperature_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-decomposed-temperature-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬25°C人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_decomposed_temperature_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-decomposed-temperature-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬25°C人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-decomposed-temperature-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 8,
                range: arcweft_text_model::RichTextRange::new(22, 23),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let unit =
        assert_native_published_jlreq_decomposed_temperature_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, unit, &raw_path);
}

fn assert_native_published_jlreq_decomposed_temperature_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let digits = find_rich_text_cluster_object(json, "25", 18, 20);
    let degree = find_rich_text_cluster_object(json, "°", 20, 22);
    let unit = find_rich_text_cluster_object(json, "C", 22, 23);
    assert_vertical_cluster_after(
        digits,
        degree,
        "published JLREQ decomposed temperature class mix keeps degree with preceding digits",
    );
    assert_vertical_cluster_after(
        degree,
        unit,
        "published JLREQ decomposed temperature class mix keeps unit tail with degree",
    );

    let person = find_rich_text_cluster_object(json, "人", 23, 26);
    let strict_full_stop = find_rich_text_cluster_object(json, "。", 26, 29);
    let opening = find_rich_text_cluster_object(json, "「", 29, 32);
    let river = find_rich_text_cluster_object(json, "川", 32, 35);
    assert_vertical_cluster_after(
        person,
        strict_full_stop,
        "strict paragraph class mix still keeps closing punctuation after a decomposed temperature unit",
    );
    assert_vertical_cluster_after(
        strict_full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a decomposed temperature unit",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a decomposed temperature unit",
    );
    assert_rich_text_object_has_mask_capture(
        degree,
        &format!("{writing_mode} published JLREQ decomposed temperature class-mix degree"),
    );
    assert_rich_text_object_has_mask_capture(
        unit,
        &format!("{writing_mode} published JLREQ decomposed temperature class-mix unit tail"),
    );
    unit
}

fn assert_native_published_jlreq_subscript_object_class_mix_geometry(writing_mode: &str) {
    let json = observe_native_published_jlreq_subscript_object_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_subscript_object_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_subscript_object_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!("agent-observe-native-{writing_mode}-published-jlreq-subscript-object-class-mix"),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬H₂O人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_subscript_object_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-subscript-object-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬H₂O人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-subscript-object-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 8,
                range: arcweft_text_model::RichTextRange::new(22, 23),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let following_base =
        assert_native_published_jlreq_subscript_object_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, following_base, &raw_path);
}

fn assert_native_published_jlreq_subscript_object_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let base = find_rich_text_cluster_object(json, "H", 18, 19);
    let mark = find_rich_text_cluster_object(json, "₂", 19, 22);
    let following_base = find_rich_text_cluster_object(json, "O", 22, 23);
    assert_vertical_cluster_after(
        base,
        mark,
        "published JLREQ subscript object class mix keeps mark with preceding base",
    );
    assert_vertical_cluster_after(
        mark,
        following_base,
        "published JLREQ subscript object class mix keeps following base attached",
    );

    let person = find_rich_text_cluster_object(json, "人", 23, 26);
    let strict_full_stop = find_rich_text_cluster_object(json, "。", 26, 29);
    let opening = find_rich_text_cluster_object(json, "「", 29, 32);
    let river = find_rich_text_cluster_object(json, "川", 32, 35);
    assert_vertical_cluster_after(
        person,
        strict_full_stop,
        "strict paragraph class mix still keeps closing punctuation after a subscript object",
    );
    assert_vertical_cluster_after(
        strict_full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a subscript object",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a subscript object",
    );
    assert_rich_text_object_has_mask_capture(
        following_base,
        &format!("{writing_mode} published JLREQ subscript object class-mix following base"),
    );
    following_base
}

fn assert_native_published_jlreq_greek_subscript_object_class_mix_geometry(writing_mode: &str) {
    let json =
        observe_native_published_jlreq_greek_subscript_object_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_greek_subscript_object_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_greek_subscript_object_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-greek-subscript-object-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬α₂β人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_greek_subscript_object_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-greek-subscript-object-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬α₂β人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-greek-subscript-object-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 8,
                range: arcweft_text_model::RichTextRange::new(23, 25),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let following_base =
        assert_native_published_jlreq_greek_subscript_object_class_mix_objects(&json, writing_mode);
    capture_kind.assert_crop_with_transparency(&json, following_base, &raw_path);
}

fn assert_native_published_jlreq_greek_subscript_object_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let base = find_rich_text_cluster_object(json, "α", 18, 20);
    let mark = find_rich_text_cluster_object(json, "₂", 20, 23);
    let following_base = find_rich_text_cluster_object(json, "β", 23, 25);
    assert_vertical_cluster_after(
        base,
        mark,
        "published JLREQ Greek subscript object class mix keeps mark with preceding base",
    );
    assert_vertical_cluster_after(
        mark,
        following_base,
        "published JLREQ Greek subscript object class mix keeps following base attached",
    );

    let person = find_rich_text_cluster_object(json, "人", 25, 28);
    let strict_full_stop = find_rich_text_cluster_object(json, "。", 28, 31);
    let opening = find_rich_text_cluster_object(json, "「", 31, 34);
    let river = find_rich_text_cluster_object(json, "川", 34, 37);
    assert_vertical_cluster_after(
        person,
        strict_full_stop,
        "strict paragraph class mix still keeps closing punctuation after a Greek subscript object",
    );
    assert_vertical_cluster_after(
        strict_full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a Greek subscript object",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a Greek subscript object",
    );
    assert_rich_text_object_has_mask_capture(
        following_base,
        &format!("{writing_mode} published JLREQ Greek subscript object class-mix following base"),
    );
    following_base
}

fn assert_native_published_jlreq_greek_superscript_object_class_mix_geometry(writing_mode: &str) {
    let json =
        observe_native_published_jlreq_greek_superscript_object_class_mix_fixture(writing_mode);
    assert_native_rich_text_layer_image_has_content(&json);
    assert_eq!(
        first_text_run_presentation_layout(&json)["jlreq_strictness"],
        "strict"
    );
    assert_eq!(
        first_text_run_presentation_layout(&json)["writing_mode"],
        writing_mode
    );
    assert_native_published_jlreq_greek_superscript_object_class_mix_objects(&json, writing_mode);
}

fn observe_native_published_jlreq_greek_superscript_object_class_mix_fixture(
    writing_mode: &str,
) -> serde_json::Value {
    let path = temp_native_cli_fixture(
        &format!(
            "agent-observe-native-{writing_mode}-published-jlreq-greek-superscript-object-class-mix"
        ),
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬α²β人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    observe_native_rich_text_layer_report_with_viewport(&path, 1280, 900)
}

fn assert_native_published_jlreq_greek_superscript_object_class_mix_raw_crop(
    writing_mode: &str,
    capture_kind: NativeCaptureCase,
) {
    let fixture_name = format!(
        "agent-observe-native-{writing_mode}-published-jlreq-greek-superscript-object-class-mix-{capture_kind}"
    );
    let path = temp_native_cli_fixture(
        &fixture_name,
        &format!(
            r#"
pub character alice {{ display = "Alice" }}

flow @flow.main main {{
    alice: #layout(.{writing_mode}, jlreq=.strict)[天地春夏秋冬α²β人。「川」あっいおーえ―中・外………終][p]
}}
"#
        ),
    );
    let dir = temp_dir(&fixture_name);
    let raw_path = dir.path().join(format!(
        "native-{writing_mode}-published-jlreq-greek-superscript-object-class-mix-{capture_kind}.rgba"
    ));

    let json = path
        .text_capture(NativeTextCaptureTarget::element(
            0,
            0,
            NativeTextElementTarget::Cluster {
                index: 8,
                range: arcweft_text_model::RichTextRange::new(22, 24),
            },
        ))
        .viewport(1280, 900)
        .attachment(&raw_path, capture_kind);

    let following_base = assert_native_published_jlreq_greek_superscript_object_class_mix_objects(
        &json,
        writing_mode,
    );
    capture_kind.assert_crop_with_transparency(&json, following_base, &raw_path);
}

fn assert_native_published_jlreq_greek_superscript_object_class_mix_objects<'report>(
    json: &'report serde_json::Value,
    writing_mode: &str,
) -> &'report serde_json::Value {
    let base = find_rich_text_cluster_object(json, "α", 18, 20);
    let mark = find_rich_text_cluster_object(json, "²", 20, 22);
    let following_base = find_rich_text_cluster_object(json, "β", 22, 24);
    assert_vertical_cluster_after(
        base,
        mark,
        "published JLREQ Greek superscript object class mix keeps mark with preceding base",
    );
    assert_vertical_cluster_after(
        mark,
        following_base,
        "published JLREQ Greek superscript object class mix keeps following base attached",
    );

    let person = find_rich_text_cluster_object(json, "人", 24, 27);
    let strict_full_stop = find_rich_text_cluster_object(json, "。", 27, 30);
    let opening = find_rich_text_cluster_object(json, "「", 30, 33);
    let river = find_rich_text_cluster_object(json, "川", 33, 36);
    assert_vertical_cluster_after(
        person,
        strict_full_stop,
        "strict paragraph class mix still keeps closing punctuation after a Greek superscript object",
    );
    assert_vertical_cluster_after(
        strict_full_stop,
        opening,
        "strict paragraph class mix still keeps adjacent closing/opening punctuation after a Greek superscript object",
    );
    assert_vertical_cluster_after(
        opening,
        river,
        "strict paragraph class mix still keeps opening punctuation with its base after a Greek superscript object",
    );
    assert_rich_text_object_has_mask_capture(
        following_base,
        &format!(
            "{writing_mode} published JLREQ Greek superscript object class-mix following base"
        ),
    );
    following_base
}
