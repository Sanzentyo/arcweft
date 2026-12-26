//! Convert checked content modifiers and their authored origins into presentation data.
use super::{
    CheckedCompileTimeScalar, CheckedCompileTimeValue, CheckedContentModifier,
    CheckedContentParameter, ClosedEnumDomainId, ExprId, FxTarget, HirAnalysisProjectView, Jlreq,
    LayoutDirection, Milli, PresentationContentCallableDefinitionId,
    PresentationContentCallableParameterId, RichTextAngle, RichTextColor, RichTextInlineDirection,
    RichTextJlreqStrictness, RichTextLayoutProperty, RichTextLayoutSelector, RichTextLayoutUpdate,
    RichTextPresentationStyle, RichTextRubyPosition, RichTextStyle, RichTextStyleProperty,
    RichTextStyleSelector, RichTextTransform, RichTextTransformOrigin, RichTextTransformProperty,
    RichTextTransformSelector, RichTextVec2, RichTextVerticalLatinMode, RichTextWritingMode,
    RuntimeSemanticProjectionError, TransformOrigin, TransformTarget, VerticalLatin,
};

pub(super) fn lower_content_style_origin(
    project: HirAnalysisProjectView<'_>,
    application: ExprId,
) -> Result<arcweft_text_model::RichTextStyleOrigin, RuntimeSemanticProjectionError> {
    use arcweft_lang_hir::source_index::{HirExprSourceRole, HirSourceQuery};

    let error = |reason: String| RuntimeSemanticProjectionError::Dialogue {
        owner: Some(application),
        reason,
    };
    let module = project
        .modules()
        .find_map(|(_, module)| (module.module_id() == application.module()).then_some(module))
        .ok_or_else(|| error("content style application module is absent".to_owned()))?;
    let span = module
        .source_anchor(HirSourceQuery::Expr {
            owner: application,
            role: HirExprSourceRole::Whole,
        })
        .map_err(|cause| error(cause.to_string()))?
        .ok_or_else(|| error("content style application has no original source span".to_owned()))?;
    Ok(arcweft_text_model::RichTextStyleOrigin::Authored {
        source: Box::new(
            arcweft_text_model::RichTextStyleSource::try_from(&span)
                .map_err(|cause| error(cause.to_string()))?,
        ),
    })
}

pub(super) fn lower_content_modifier(
    owner: ExprId,
    modifier: &CheckedContentModifier,
) -> Result<RichTextStyle, RuntimeSemanticProjectionError> {
    let value = |id| required_modifier_value(owner, modifier, id);
    match modifier.definition() {
        PresentationContentCallableDefinitionId::Strong => Ok(RichTextStyle::Strong),
        PresentationContentCallableDefinitionId::Em => Ok(RichTextStyle::Em),
        PresentationContentCallableDefinitionId::Color => Ok(RichTextStyle::Color {
            value: lower_checked_color(value(PresentationContentCallableParameterId::Value)?)?,
        }),
        PresentationContentCallableDefinitionId::Font => Ok(RichTextStyle::Font {
            family: match value(PresentationContentCallableParameterId::Value)? {
                CheckedCompileTimeValue::Scalar(CheckedCompileTimeScalar::FontFamily(family)) => {
                    family.clone()
                }
                _ => {
                    return Err(content_modifier_error(
                        owner,
                        "font modifier has a different checked value kind",
                    ));
                }
            },
        }),
        PresentationContentCallableDefinitionId::Size => {
            let length =
                lower_checked_length(value(PresentationContentCallableParameterId::Value)?)?;
            Ok(RichTextStyle::Size {
                length: arcweft_primitives::CheckedLength {
                    milli: length.0,
                    unit: length.1,
                },
            })
        }
        PresentationContentCallableDefinitionId::Style(selector) => {
            lower_style_modifier(owner, selector, modifier)
        }
        PresentationContentCallableDefinitionId::Layout(selector) => {
            lower_layout_modifier(owner, selector, modifier)
        }
        PresentationContentCallableDefinitionId::Transform(selector) => {
            lower_transform_modifier(owner, selector, modifier)
        }
        PresentationContentCallableDefinitionId::Fx => Err(content_modifier_error(
            owner,
            "Fx adapter reached scalar Content modifier lowering",
        )),
        PresentationContentCallableDefinitionId::Ruby
        | PresentationContentCallableDefinitionId::Raw => Err(content_modifier_error(
            owner,
            "non-modifier Content emission reached modifier lowering",
        )),
    }
}

pub(super) fn lower_content_fx_application(
    owner: ExprId,
    application: &arcweft_lang_sema::final_analysis::CheckedContentFxApplication,
    catalog: &crate::fx_catalog::CompiledFxCatalog,
    checked_catalog: &arcweft_lang_sema::final_analysis::CheckedFxDefinitionCatalog,
) -> Result<RichTextStyle, RuntimeSemanticProjectionError> {
    use arcweft_lang_sema::final_analysis::{CheckedContentFxBinding, CheckedFxBindingDecision};
    use arcweft_presentation::fx::{FxApplication, FxApplicationDraft};

    let definition_id = application.definition().definition();
    let definition = catalog.get(definition_id).ok_or_else(|| {
        content_modifier_error(
            owner,
            "checked Fx definition is absent from the compiled catalog",
        )
    })?;
    if application.definition().layout() != definition.parameter_layout().digest() {
        return Err(content_modifier_error(
            owner,
            "checked Fx application layout does not match the compiled definition",
        ));
    }

    let mut arguments = vec![None; definition.parameters().len()];
    for argument in application.arguments() {
        let parameter = checked_catalog
            .abi_parameter(application.definition(), argument.parameter())
            .map_err(|error| content_modifier_error_owned(owner, error.to_string()))?;
        match argument.decision() {
            CheckedFxBindingDecision::Explicit(CheckedContentFxBinding::Abi(value)) => {
                let parameter = parameter.ok_or_else(|| {
                    content_modifier_error(owner, "checked Fx ABI value has no ABI parameter")
                })?;
                let definition_parameter = definition
                    .parameters()
                    .get(usize::from(parameter.get()))
                    .filter(|row| row.index() == parameter)
                    .ok_or_else(|| {
                        content_modifier_error(
                            owner,
                            "checked Fx parameter index exceeds its compiled definition",
                        )
                    })?;
                if definition_parameter.parameter_type() != value.parameter_type() {
                    return Err(content_modifier_error(
                        owner,
                        "checked Fx argument type differs from its compiled definition",
                    ));
                }
                let slot = arguments
                    .get_mut(usize::from(parameter.get()))
                    .ok_or_else(|| {
                        content_modifier_error(
                            owner,
                            "checked Fx parameter index exceeds its compiled definition",
                        )
                    })?;
                if slot.replace(value.clone()).is_some() {
                    return Err(content_modifier_error(
                        owner,
                        "checked Fx application repeats an ABI parameter",
                    ));
                }
            }
            CheckedFxBindingDecision::Explicit(
                CheckedContentFxBinding::Phase(_)
                | CheckedContentFxBinding::Target(_)
                | CheckedContentFxBinding::MotionFunction(_),
            ) => {
                if parameter.is_some() {
                    return Err(content_modifier_error(
                        owner,
                        "checked structural Fx selector aliases an ABI parameter",
                    ));
                }
            }
            CheckedFxBindingDecision::Defaulted | CheckedFxBindingDecision::Omitted => {}
        }
    }
    let draft = FxApplicationDraft::try_new(
        definition_id.clone(),
        arguments,
        application.ordinal().get(),
        None,
    )
    .map_err(|error| content_modifier_error_owned(owner, error.to_string()))?;
    let bound = FxApplication::bind(definition, draft)
        .map_err(|error| content_modifier_error_owned(owner, error.to_string()))?;
    bound
        .validate_for_definition(definition)
        .map_err(|error| content_modifier_error_owned(owner, error.to_string()))?;
    Ok(RichTextStyle::Fx { application: bound })
}

fn lower_style_modifier(
    owner: ExprId,
    selector: RichTextStyleSelector,
    modifier: &CheckedContentModifier,
) -> Result<RichTextStyle, RuntimeSemanticProjectionError> {
    let value = |id| required_modifier_value(owner, modifier, id);
    match selector {
        RichTextStyleSelector::Italic => Ok(RichTextStyle::Italic),
        RichTextStyleSelector::Oblique => Ok(RichTextStyle::Oblique {
            angle: RichTextAngle {
                degrees: Milli(lower_checked_angle(value(
                    PresentationContentCallableParameterId::Style(RichTextStyleProperty::Angle),
                )?)?),
            },
        }),
        RichTextStyleSelector::Opacity => Ok(RichTextStyle::Presentation {
            presentation: RichTextPresentationStyle {
                opacity: Some(Milli(i32::from(lower_checked_ratio(value(
                    PresentationContentCallableParameterId::Style(RichTextStyleProperty::Opacity),
                )?)?))),
                ..RichTextPresentationStyle::default()
            },
        }),
        RichTextStyleSelector::Layer => Ok(RichTextStyle::Presentation {
            presentation: RichTextPresentationStyle {
                layer: Some(lower_checked_public_id(value(
                    PresentationContentCallableParameterId::Style(RichTextStyleProperty::Layer),
                )?)?),
                ..RichTextPresentationStyle::default()
            },
        }),
        RichTextStyleSelector::ZIndex => {
            let value = lower_checked_int(value(PresentationContentCallableParameterId::Style(
                RichTextStyleProperty::ZIndex,
            ))?)?;
            let z_index = i16::try_from(value).map_err(|_| {
                content_modifier_error(owner, "RichText z-index is outside the runtime range")
            })?;
            Ok(RichTextStyle::Presentation {
                presentation: RichTextPresentationStyle {
                    z_index: Some(z_index),
                    ..RichTextPresentationStyle::default()
                },
            })
        }
    }
}

fn lower_layout_modifier(
    owner: ExprId,
    selector: RichTextLayoutSelector,
    modifier: &CheckedContentModifier,
) -> Result<RichTextStyle, RuntimeSemanticProjectionError> {
    let value = |id| required_modifier_value(owner, modifier, id);
    let mut layout = RichTextLayoutUpdate::default();
    match selector {
        RichTextLayoutSelector::HorizontalTb => {
            layout.writing_mode = Some(RichTextWritingMode::HorizontalTb);
        }
        RichTextLayoutSelector::VerticalRl => {
            layout.writing_mode = Some(RichTextWritingMode::VerticalRl);
        }
        RichTextLayoutSelector::VerticalLr => {
            layout.writing_mode = Some(RichTextWritingMode::VerticalLr);
        }
        RichTextLayoutSelector::Direction => {
            layout.direction = Some(lower_layout_direction(value(
                PresentationContentCallableParameterId::Layout(RichTextLayoutProperty::Direction),
            )?)?);
        }
        RichTextLayoutSelector::RubyOver => {
            layout.ruby_position = Some(RichTextRubyPosition::Over);
        }
        RichTextLayoutSelector::RubyUnder => {
            layout.ruby_position = Some(RichTextRubyPosition::Under);
        }
        RichTextLayoutSelector::RubyInterCharacter => {
            layout.ruby_position = Some(RichTextRubyPosition::InterCharacter);
        }
    }
    let authored = |property| {
        modifier
            .authored_parameter(PresentationContentCallableParameterId::Layout(property))
            .map(CheckedContentParameter::value)
    };
    layout.vertical_latin = authored(RichTextLayoutProperty::Latin)
        .map(lower_vertical_latin)
        .transpose()?;
    layout.jlreq_strictness = authored(RichTextLayoutProperty::Jlreq)
        .map(lower_jlreq)
        .transpose()?;
    layout.column_gap = lower_optional_length(modifier, RichTextLayoutProperty::ColumnGap)?;
    layout.ruby_font_size = lower_optional_length(modifier, RichTextLayoutProperty::RubySize)?;
    layout.ruby_gap = lower_optional_length(modifier, RichTextLayoutProperty::RubyGap)?;
    layout.ruby_overhang = lower_optional_length(modifier, RichTextLayoutProperty::RubyOverhang)?;
    layout.ruby_collision_gap =
        lower_optional_length(modifier, RichTextLayoutProperty::RubyCollisionGap)?;
    Ok(RichTextStyle::Layout { layout })
}

fn lower_transform_modifier(
    owner: ExprId,
    selector: RichTextTransformSelector,
    modifier: &CheckedContentModifier,
) -> Result<RichTextStyle, RuntimeSemanticProjectionError> {
    let value = |id| required_modifier_value(owner, modifier, id);
    let mut transform = RichTextTransform::default();
    match selector {
        RichTextTransformSelector::Offset => {
            transform.translate = RichTextVec2::new(
                Milli(
                    lower_checked_length(value(
                        PresentationContentCallableParameterId::Transform(
                            RichTextTransformProperty::X,
                        ),
                    )?)?
                    .0,
                ),
                Milli(
                    lower_checked_length(value(
                        PresentationContentCallableParameterId::Transform(
                            RichTextTransformProperty::Y,
                        ),
                    )?)?
                    .0,
                ),
            );
        }
        RichTextTransformSelector::Rotate => {
            transform.rotate = RichTextAngle {
                degrees: Milli(lower_checked_angle(value(
                    PresentationContentCallableParameterId::Transform(
                        RichTextTransformProperty::Angle,
                    ),
                )?)?),
            };
        }
        RichTextTransformSelector::Scale => {
            transform.scale = RichTextVec2::new(
                Milli(lower_checked_milli(value(
                    PresentationContentCallableParameterId::Transform(RichTextTransformProperty::X),
                )?)?),
                Milli(lower_checked_milli(value(
                    PresentationContentCallableParameterId::Transform(RichTextTransformProperty::Y),
                )?)?),
            );
        }
        RichTextTransformSelector::Skew => {
            transform.skew = RichTextVec2::new(
                Milli(lower_checked_angle(value(
                    PresentationContentCallableParameterId::Transform(RichTextTransformProperty::X),
                )?)?),
                Milli(lower_checked_angle(value(
                    PresentationContentCallableParameterId::Transform(RichTextTransformProperty::Y),
                )?)?),
            );
        }
    }
    transform.target = lower_transform_target(value(
        PresentationContentCallableParameterId::Transform(RichTextTransformProperty::Target),
    )?)?;
    transform.origin = lower_transform_origin(value(
        PresentationContentCallableParameterId::Transform(RichTextTransformProperty::Origin),
    )?)?;
    Ok(RichTextStyle::Transform { transform })
}

fn lower_optional_length(
    modifier: &CheckedContentModifier,
    property: RichTextLayoutProperty,
) -> Result<Option<arcweft_primitives::CheckedLength>, RuntimeSemanticProjectionError> {
    modifier
        .authored_parameter(PresentationContentCallableParameterId::Layout(property))
        .map(|parameter| {
            lower_checked_length(parameter.value())
                .map(|(milli, unit)| arcweft_primitives::CheckedLength { milli, unit })
        })
        .transpose()
}

fn required_modifier_value(
    owner: ExprId,
    modifier: &CheckedContentModifier,
    id: PresentationContentCallableParameterId,
) -> Result<&CheckedCompileTimeValue, RuntimeSemanticProjectionError> {
    modifier
        .parameters()
        .iter()
        .find(|parameter| parameter.id() == id)
        .map(CheckedContentParameter::value)
        .ok_or_else(|| {
            content_modifier_error(owner, "checked Content modifier omits a schema parameter")
        })
}

fn lower_checked_color(
    value: &CheckedCompileTimeValue,
) -> Result<RichTextColor, RuntimeSemanticProjectionError> {
    match value {
        CheckedCompileTimeValue::Scalar(CheckedCompileTimeScalar::Color(value)) => {
            Ok(match value {
                arcweft_lang_sema::checked_rich_text::CheckedColor::Rgba8(value) => {
                    RichTextColor::Rgba8 { value: *value }
                }
                arcweft_lang_sema::checked_rich_text::CheckedColor::Resource(id) => {
                    RichTextColor::Resource {
                        id: id.as_str().to_owned(),
                    }
                }
            })
        }
        _ => Err(RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked Content modifier color parameter has the wrong type".to_owned(),
        }),
    }
}

fn lower_checked_public_id(
    value: &CheckedCompileTimeValue,
) -> Result<String, RuntimeSemanticProjectionError> {
    match value {
        CheckedCompileTimeValue::Scalar(CheckedCompileTimeScalar::PublicId(value)) => {
            Ok(value.as_str().to_owned())
        }
        _ => Err(RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked Content modifier public-id parameter has the wrong type".to_owned(),
        }),
    }
}

fn lower_checked_int(
    value: &CheckedCompileTimeValue,
) -> Result<i64, RuntimeSemanticProjectionError> {
    match value {
        CheckedCompileTimeValue::Scalar(CheckedCompileTimeScalar::Int(value)) => Ok(*value),
        _ => Err(RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked Content modifier integer parameter has the wrong type".to_owned(),
        }),
    }
}

fn lower_checked_milli(
    value: &CheckedCompileTimeValue,
) -> Result<i32, RuntimeSemanticProjectionError> {
    match value {
        CheckedCompileTimeValue::Scalar(CheckedCompileTimeScalar::Milli(value)) => Ok(value.0),
        _ => Err(RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked Content modifier fixed parameter has the wrong type".to_owned(),
        }),
    }
}

fn lower_checked_ratio(
    value: &CheckedCompileTimeValue,
) -> Result<u16, RuntimeSemanticProjectionError> {
    match value {
        CheckedCompileTimeValue::Scalar(CheckedCompileTimeScalar::Ratio(value)) => Ok(value.get()),
        _ => Err(RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked Content modifier ratio parameter has the wrong type".to_owned(),
        }),
    }
}

fn lower_checked_length(
    value: &CheckedCompileTimeValue,
) -> Result<(i32, arcweft_primitives::LengthUnit), RuntimeSemanticProjectionError> {
    match value {
        CheckedCompileTimeValue::Scalar(CheckedCompileTimeScalar::Length(value)) => {
            Ok((value.milli, value.unit))
        }
        _ => Err(RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked Content modifier length parameter has the wrong type".to_owned(),
        }),
    }
}

fn lower_checked_angle(
    value: &CheckedCompileTimeValue,
) -> Result<i32, RuntimeSemanticProjectionError> {
    match value {
        CheckedCompileTimeValue::Scalar(CheckedCompileTimeScalar::Angle(value)) => {
            Ok(value.milli_degrees)
        }
        _ => Err(RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked Content modifier angle parameter has the wrong type".to_owned(),
        }),
    }
}

fn lower_enum_variant(
    value: &CheckedCompileTimeValue,
    domain: ClosedEnumDomainId,
) -> Result<arcweft_id::closed_enum::ClosedEnumValueId, RuntimeSemanticProjectionError> {
    match value {
        CheckedCompileTimeValue::Enum(value) if value.domain() == domain => Ok(*value),
        _ => Err(RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked Content modifier enum parameter has the wrong domain".to_owned(),
        }),
    }
}

fn lower_layout_direction(
    value: &CheckedCompileTimeValue,
) -> Result<RichTextInlineDirection, RuntimeSemanticProjectionError> {
    let value = lower_enum_variant(
        value,
        arcweft_rich_text_schema::RichTextEnumDomain::LayoutDirection.domain_id(),
    )?;
    let value = LayoutDirection::ALL
        .get(usize::from(value.variant()))
        .copied()
        .ok_or_else(|| RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked layout direction enum ordinal is outside its owner domain".to_owned(),
        })?;
    match value {
        LayoutDirection::Auto => Ok(RichTextInlineDirection::Auto),
        LayoutDirection::Ltr => Ok(RichTextInlineDirection::Ltr),
        LayoutDirection::Rtl => Ok(RichTextInlineDirection::Rtl),
    }
}

fn lower_vertical_latin(
    value: &CheckedCompileTimeValue,
) -> Result<RichTextVerticalLatinMode, RuntimeSemanticProjectionError> {
    let value = lower_enum_variant(
        value,
        arcweft_rich_text_schema::RichTextEnumDomain::VerticalLatin.domain_id(),
    )?;
    let value = VerticalLatin::ALL
        .get(usize::from(value.variant()))
        .copied()
        .ok_or_else(|| RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked vertical-latin enum ordinal is outside its owner domain".to_owned(),
        })?;
    match value {
        VerticalLatin::Mixed => Ok(RichTextVerticalLatinMode::Mixed),
        VerticalLatin::Upright => Ok(RichTextVerticalLatinMode::Upright),
        VerticalLatin::Sideways => Ok(RichTextVerticalLatinMode::Sideways),
    }
}

fn lower_jlreq(
    value: &CheckedCompileTimeValue,
) -> Result<RichTextJlreqStrictness, RuntimeSemanticProjectionError> {
    let value = lower_enum_variant(
        value,
        arcweft_rich_text_schema::RichTextEnumDomain::Jlreq.domain_id(),
    )?;
    let value = Jlreq::ALL
        .get(usize::from(value.variant()))
        .copied()
        .ok_or_else(|| RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked JLREQ enum ordinal is outside its owner domain".to_owned(),
        })?;
    match value {
        Jlreq::Auto => Ok(RichTextJlreqStrictness::Auto),
        Jlreq::Loose => Ok(RichTextJlreqStrictness::Loose),
        Jlreq::Normal => Ok(RichTextJlreqStrictness::Normal),
        Jlreq::Strict => Ok(RichTextJlreqStrictness::Strict),
    }
}

fn lower_transform_target(
    value: &CheckedCompileTimeValue,
) -> Result<arcweft_presentation::fx::FxTarget, RuntimeSemanticProjectionError> {
    let value = lower_enum_variant(
        value,
        arcweft_rich_text_schema::RichTextEnumDomain::TransformTarget.domain_id(),
    )?;
    let value = TransformTarget::ALL
        .get(usize::from(value.variant()))
        .copied()
        .ok_or_else(|| RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked transform-target enum ordinal is outside its owner domain".to_owned(),
        })?;
    Ok(match value {
        TransformTarget::Node => FxTarget::Node,
        TransformTarget::Content => FxTarget::Content,
        TransformTarget::Background => FxTarget::Background,
        TransformTarget::Line => FxTarget::Line,
        TransformTarget::Glyph => FxTarget::Glyph,
        TransformTarget::Viewport => FxTarget::Viewport,
    })
}

fn lower_transform_origin(
    value: &CheckedCompileTimeValue,
) -> Result<RichTextTransformOrigin, RuntimeSemanticProjectionError> {
    let value = lower_enum_variant(
        value,
        arcweft_rich_text_schema::RichTextEnumDomain::TransformOrigin.domain_id(),
    )?;
    let value = TransformOrigin::ALL
        .get(usize::from(value.variant()))
        .copied()
        .ok_or_else(|| RuntimeSemanticProjectionError::Dialogue {
            owner: None,
            reason: "checked transform-origin enum ordinal is outside its owner domain".to_owned(),
        })?;
    Ok(match value {
        TransformOrigin::BaselineStart => RichTextTransformOrigin::BaselineStart,
        TransformOrigin::BaselineCenter => RichTextTransformOrigin::BaselineCenter,
        TransformOrigin::Center => RichTextTransformOrigin::Center,
        TransformOrigin::GlyphCenter => RichTextTransformOrigin::GlyphCenter,
    })
}

fn content_modifier_error(owner: ExprId, reason: &'static str) -> RuntimeSemanticProjectionError {
    RuntimeSemanticProjectionError::Dialogue {
        owner: Some(owner),
        reason: reason.to_owned(),
    }
}

fn content_modifier_error_owned(owner: ExprId, reason: String) -> RuntimeSemanticProjectionError {
    RuntimeSemanticProjectionError::Dialogue {
        owner: Some(owner),
        reason,
    }
}
