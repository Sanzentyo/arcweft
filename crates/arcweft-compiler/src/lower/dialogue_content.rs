//! Project one checked dialogue application and its content templates.
//! A modifier, ruby annotation, or embedded object writes directly into the
//! enclosing template's ordered slots. Only a nested Content value starts a
//! new template with its own slot, mark, and effect identities.

use super::content_style::{
    lower_content_fx_application, lower_content_modifier, lower_content_style_origin,
};
use super::{
    BTreeMap, CharacterPresentationCatalogGeneration, CharacterPresentationTargetEvidence,
    CheckedAttachedContentAdmission, CheckedCharacterDialogueTarget,
    CheckedCharacterPresentationPlan, CheckedContentApplication, CheckedContentEmission,
    CheckedDialogueControl, CheckedDialogueEffectOperation, CheckedDialogueEffectSite,
    CheckedDialogueEffectTrigger, CheckedDialogueHostEvent, CheckedDialogueToken,
    CheckedExpressionResolution, CheckedRichTextAction, CheckedRichTextReport,
    CheckedStatementPayload, CheckedVoiceSource, DialogueContentFragmentTemplate,
    DialogueContentSpec, DialogueContentTemplateEffect, DialogueContentTemplateMark,
    DialogueContentTemplateSlot, DialogueHostEvent, DialoguePresentationSnapshot,
    DialogueVoiceSource, ExprId, FinalSemanticAnalysis, HirAnalysisProjectView,
    InlineFailureSelection, LogicalDuration, Milli, ProductSourceRef, ProjectSymbolTable,
    RegisteredSemanticWorld, RichTextAngle, RichTextControl, RichTextDocument, RichTextNode,
    RichTextStyle, RuntimeContentFragmentFact, RuntimeDialogueApplication,
    RuntimeDialogueApplicationProjection, RuntimeDialogueContentTemplateId,
    RuntimeDialogueEffectOperationFact, RuntimeDialogueEffectProgramFact,
    RuntimeDialogueEffectTrigger, RuntimeDialogueMarkFact, RuntimeDialogueMarkId,
    RuntimeDialogueMarkKey, RuntimeDialogueProjectionScope, RuntimeDialogueTemplateIdCatalog,
    RuntimeDialogueValueExpression, RuntimeDialogueValueRole, RuntimeDialogueValueSlotId,
    RuntimeExecutableCaptureFact, RuntimeFormatExecutableScope, RuntimeFormatTemplateKey,
    RuntimeLineId, RuntimeNormalizedType, RuntimeSemanticProjectionError,
    StableCheckedDialogueMarkCoordinate, StableCheckedValueCoordinate, TypeKind,
    character_dialogue, display_text, runtime_evaluated_effect_under, runtime_type,
    runtime_type_under, text_proxy,
};

pub(super) struct DialogueProjector<'a> {
    pub(super) project: HirAnalysisProjectView<'a>,
    pub(super) symbols: &'a ProjectSymbolTable,
    pub(super) world: &'a RegisteredSemanticWorld,
    pub(super) analysis: &'a FinalSemanticAnalysis,
    pub(super) application: &'a RuntimeDialogueApplicationProjection<'a>,
    pub(super) template_ids: &'a RuntimeDialogueTemplateIdCatalog,
    pub(super) fx_catalog: &'a crate::fx_catalog::CompiledFxCatalog,
    pub(super) cue_handle_type: RuntimeNormalizedType,
}

#[derive(Default)]
struct ContentAssembly {
    values: Vec<RuntimeDialogueValueExpression>,
    effects: Vec<RuntimeDialogueEffectProgramFact>,
    marks: BTreeMap<StableCheckedDialogueMarkCoordinate, RuntimeDialogueMarkId>,
    nested: Vec<RuntimeContentFragmentFact>,
}

/// Source coordinates are local to the body, including when it is inlined.
struct BodyCursor<'a> {
    owner: ExprId,
    effects: std::slice::Iter<'a, CheckedDialogueEffectSite>,
    next_mark: u32,
}

impl DialogueProjector<'_> {
    pub(super) fn project(
        &self,
        generation: CharacterPresentationCatalogGeneration,
        producer_generation: &arcweft_dialogue::CharacterDialogueGenerationDeclaration<
            RuntimeNormalizedType,
        >,
        presentation: DialoguePresentationSnapshot,
    ) -> Result<
        (RuntimeDialogueApplication, Vec<RuntimeContentFragmentFact>),
        RuntimeSemanticProjectionError,
    > {
        let owner = self.application.owner;
        let target = self.application.target;
        let line_result = self.application.line_result;
        let instance = self.application.solution;
        let (analysis, symbols, world) = (self.analysis, self.symbols, self.world);
        let evidence = match target {
            CheckedCharacterDialogueTarget::Character { character, .. }
                if character.exact().is_some() =>
            {
                CharacterPresentationTargetEvidence::Exact(
                    character.exact().expect("exact Character guard").clone(),
                )
            }
            CheckedCharacterDialogueTarget::Character { .. }
            | CheckedCharacterDialogueTarget::Dialogue { .. } => {
                CharacterPresentationTargetEvidence::RuntimeCharacterDialogue {
                    generation: producer_generation.digest(),
                }
            }
        };
        let plan =
            CheckedCharacterPresentationPlan::try_new(evidence, generation).map_err(|error| {
                RuntimeSemanticProjectionError::Dialogue {
                    owner: Some(owner),
                    reason: error.to_string(),
                }
            })?;
        let line = analysis
            .dialogue_lines()
            .for_semantic_expr(owner)
            .ok_or_else(|| RuntimeSemanticProjectionError::Dialogue {
                owner: Some(owner),
                reason: "dialogue application has no accepted line identity".to_owned(),
            })?;
        let runtime_line =
            RuntimeLineId::from_source_entity_body(line.id().as_str()).map_err(|error| {
                RuntimeSemanticProjectionError::Dialogue {
                    owner: Some(owner),
                    reason: error.to_string(),
                }
            })?;
        let (fragment, nested_fragments) = self.fragment(owner, self.application.report)?;
        let source = ProductSourceRef::try_for_identity(line.source().application_span().source())
            .map_err(|error| RuntimeSemanticProjectionError::Dialogue {
                owner: Some(owner),
                reason: error.to_string(),
            })?;
        let voice_location =
            line.voice_location()
                .map_err(|error| RuntimeSemanticProjectionError::Dialogue {
                    owner: Some(owner),
                    reason: error.to_string(),
                })?;
        let mut fragments = Vec::with_capacity(nested_fragments.len() + 1);
        let spec = DialogueContentSpec::try_new(
            runtime_line,
            line.id_origin(),
            line.text_key().as_text_key().clone(),
            fragment.template(),
            plan,
            presentation,
            source,
        )
        .map_err(|error| RuntimeSemanticProjectionError::Dialogue {
            owner: Some(owner),
            reason: error.to_string(),
        })?
        .with_voice_location(voice_location);
        fragments.push(fragment);
        fragments.extend(nested_fragments);
        let checked =
            analysis
                .expression(owner)
                .ok_or_else(|| RuntimeSemanticProjectionError::Dialogue {
                    owner: Some(owner),
                    reason: "checked dialogue application has no effect row".to_owned(),
                })?;
        let effects = arcweft_core::plan::RuntimeEffectSet::try_from_effects(
            checked.effects().iter().cloned(),
        )
        .map_err(|error| RuntimeSemanticProjectionError::Dialogue {
            owner: Some(owner),
            reason: error.to_string(),
        })?;
        Ok((
            RuntimeDialogueApplication::new(
                character_dialogue::runtime_dialogue_target(
                    target, symbols, world, analysis, instance,
                )?,
                spec,
                runtime_type_under(line_result, instance, symbols, world, analysis)?,
                effects,
                analysis
                    .statements()
                    .filter_map(|(statement, checked)| match checked.payload() {
                        CheckedStatementPayload::ControlTransfer(target) => {
                            target.output().and_then(|output| {
                                (output.application() == owner)
                                    .then_some((statement, output.application()))
                            })
                        }
                        _ => None,
                    })
                    .collect(),
            ),
            fragments,
        ))
    }

    fn fragment(
        &self,
        owner: ExprId,
        report: &CheckedRichTextReport,
    ) -> Result<
        (RuntimeContentFragmentFact, Vec<RuntimeContentFragmentFact>),
        RuntimeSemanticProjectionError,
    > {
        let id = self.template_ids.id(&self.application.scope, report)?;
        let mut assembly = ContentAssembly::default();
        let nodes = self.nodes(owner, report, &mut assembly)?;
        let ContentAssembly {
            values,
            effects,
            marks,
            nested,
        } = assembly;
        let slots = values
            .iter()
            .map(|value| {
                DialogueContentTemplateSlot::new(value.slot(), value.role(), value.ty().identity())
            })
            .collect();
        let template = make_dialogue_content_template(
            owner,
            id,
            RichTextDocument::new(nodes),
            &effects,
            &marks,
            slots,
        )?;
        let fragment = RuntimeContentFragmentFact::try_new(
            owner,
            report.fragment_coordinate().clone(),
            template,
            values,
            effects,
            runtime_dialogue_mark_facts(id, &marks),
        )
        .map_err(|error| RuntimeSemanticProjectionError::Dialogue {
            owner: Some(owner),
            reason: error.to_string(),
        })?;
        Ok((fragment, nested))
    }

    fn attached_nodes(
        &self,
        owner: ExprId,
        body: Option<&CheckedRichTextReport>,
        output: &mut ContentAssembly,
    ) -> Result<Vec<RichTextNode>, RuntimeSemanticProjectionError> {
        let body = body.ok_or_else(|| RuntimeSemanticProjectionError::Dialogue {
            owner: Some(owner),
            reason: "content emission has no checked attached body".to_owned(),
        })?;
        self.nodes(body.content().id().owner(), body, output)
    }

    fn nodes(
        &self,
        owner: ExprId,
        report: &CheckedRichTextReport,
        output: &mut ContentAssembly,
    ) -> Result<Vec<RichTextNode>, RuntimeSemanticProjectionError> {
        let (project, symbols, world, analysis) =
            (self.project, self.symbols, self.world, self.analysis);
        let (scope, instance) = (&self.application.scope, self.application.solution);
        let mut cursor = BodyCursor {
            owner,
            effects: report.effect_plan().effect_sites().iter(),
            next_mark: 0,
        };
        let mut nodes = Vec::new();
        for token in report.content().tokens() {
            match token {
                CheckedDialogueToken::Text(text) => nodes.push(RichTextNode::Text {
                    text: text.to_string(),
                }),
                CheckedDialogueToken::RawLiteral(text) => nodes.push(RichTextNode::Raw {
                    text: text.to_string(),
                }),
                CheckedDialogueToken::Escape(value) => nodes.push(RichTextNode::Text {
                    text: value.to_string(),
                }),
                CheckedDialogueToken::Interpolation {
                    expression,
                    source,
                    witness,
                } => {
                    if source.raw() != *expression {
                        return Err(RuntimeSemanticProjectionError::Dialogue {
                            owner: Some(owner),
                            reason: "checked interpolation source disagrees with its expression"
                                .to_owned(),
                        });
                    }
                    let witness = witness.as_ref().ok_or_else(|| {
                        RuntimeSemanticProjectionError::Dialogue {
                            owner: Some(owner),
                            reason: "accepted interpolation lacks selected DisplayText evidence"
                                .to_owned(),
                        }
                    })?;
                    let source_type = analysis
                        .expression(*expression)
                        .and_then(|checked| checked.value_type())
                        .ok_or_else(|| RuntimeSemanticProjectionError::Dialogue {
                            owner: Some(owner),
                            reason: "interpolation has no checked source value type".to_owned(),
                        })?;
                    let instantiated = instance
                        .map(|instance| instance.instantiate_type(source_type))
                        .transpose()?;
                    let closed_source = instantiated.as_ref().unwrap_or(source_type);
                    let closed_witness = analysis
                        .display_witness_for_interpolation_type(closed_source)
                        .map_err(|error| RuntimeSemanticProjectionError::Dialogue {
                            owner: Some(owner),
                            reason: error.to_string(),
                        })?
                        .ok_or(
                            RuntimeSemanticProjectionError::MissingInterpolationWitness {
                                owner: *expression,
                            },
                        )?;
                    let slot = next_dialogue_slot(owner, output.values.len())?;
                    let projected = runtime_type(closed_source, symbols, world, analysis)?;
                    let is_content = projected.identity()
                        == arcweft_core::value::RuntimeDialogueOpaqueRole::Content
                            .semantic_identity();
                    if witness.is_content() && !is_content {
                        return Err(RuntimeSemanticProjectionError::Dialogue {
                            owner: Some(owner),
                            reason: "checked Content interpolation has a different runtime type"
                                .to_owned(),
                        });
                    }
                    if let Some(conformance) = closed_witness.project_conformance() {
                        let (method, _) = display_text::runtime_display_method_key(
                            conformance,
                            symbols,
                            world,
                            analysis,
                        )?;
                        let content_type = display_text::runtime_display_method_content_type(
                            conformance,
                            project,
                            symbols,
                            world,
                            analysis,
                        )?;
                        let template = RuntimeFormatTemplateKey::new(
                            match scope {
                                RuntimeDialogueProjectionScope::Program(program) => {
                                    RuntimeFormatExecutableScope::Program(*program)
                                }
                                RuntimeDialogueProjectionScope::Global => {
                                    RuntimeFormatExecutableScope::Global
                                }
                                RuntimeDialogueProjectionScope::ProjectInstance(key) => {
                                    RuntimeFormatExecutableScope::ProjectFunction(key.clone())
                                }
                                RuntimeDialogueProjectionScope::TraitMethod(key) => {
                                    RuntimeFormatExecutableScope::TraitMethod(key.clone())
                                }
                            },
                            StableCheckedValueCoordinate::Expression(source.path().clone()),
                        );
                        output
                            .values
                            .push(RuntimeDialogueValueExpression::new_project_display(
                                slot,
                                *expression,
                                projected,
                                content_type,
                                method,
                                template,
                            ));
                        nodes.push(RichTextNode::ContentInsert {
                            slot,
                            on_error: InlineFailureSelection::InheritCharacterDialogue,
                        });
                        continue;
                    }
                    let is_content =
                        closed_witness.is_content() || witness.is_deferred_generic() && is_content;
                    let role = if is_content {
                        RuntimeDialogueValueRole::Content
                    } else {
                        RuntimeDialogueValueRole::Interpolation
                    };
                    let value =
                        RuntimeDialogueValueExpression::new(slot, role, *expression, projected);
                    output.values.push(value);
                    nodes.push(if is_content {
                        RichTextNode::ContentInsert {
                            slot,
                            on_error: InlineFailureSelection::InheritCharacterDialogue,
                        }
                    } else {
                        RichTextNode::Interpolation {
                            slot,
                            label: format!("{expression:?}"),
                            on_error: InlineFailureSelection::InheritCharacterDialogue,
                        }
                    });
                }
                CheckedDialogueToken::LineBreak(kind) => match kind {
                    arcweft_lang_hir::dialogue_application::HirLineBreakKind::Line => {
                        nodes.push(RichTextNode::Control {
                            control: RichTextControl::HardBreak,
                        });
                    }
                    arcweft_lang_hir::dialogue_application::HirLineBreakKind::Paragraph => {
                        nodes.push(RichTextNode::Text {
                            text: "\n\n".to_owned(),
                        });
                    }
                    arcweft_lang_hir::dialogue_application::HirLineBreakKind::Page => {
                        nodes.push(RichTextNode::Control {
                            control: RichTextControl::Page,
                        });
                    }
                },
                CheckedDialogueToken::PointAction(action) => {
                    self.point_action(&mut cursor, output, &mut nodes, action)?;
                }
                CheckedDialogueToken::ContentInsert(insertion) => {
                    let body = insertion.argument().checked_content();
                    match insertion.emission() {
                        CheckedContentEmission::ContentResult => {
                            let expression = match analysis.expression(insertion.site().raw()) {
                                Some(checked) => match checked.resolution() {
                                    CheckedExpressionResolution::ContentApplication(
                                        application,
                                    ) => match application.as_ref() {
                                        CheckedContentApplication::Value { source, .. } => {
                                            source.raw()
                                        }
                                        CheckedContentApplication::ContentResultCall { .. } => {
                                            insertion.site().raw()
                                        }
                                        CheckedContentApplication::EmissionCall { .. } => {
                                            return Err(RuntimeSemanticProjectionError::Dialogue {
                                                owner: Some(owner),
                                                reason: "content-result insertion has an emission execution authority".to_owned(),
                                            });
                                        }
                                    },
                                    _ => {
                                        return Err(RuntimeSemanticProjectionError::Dialogue {
                                        owner: Some(owner),
                                        reason: "content insertion site has no content execution authority".to_owned(),
                                    });
                                    }
                                },
                                None => {
                                    return Err(RuntimeSemanticProjectionError::Dialogue {
                                        owner: Some(owner),
                                        reason: format!(
                                            "content insertion site {:?} has no checked expression fact",
                                            insertion.site().raw()
                                        ),
                                    });
                                }
                            };
                            let checked = analysis.expression(expression).ok_or_else(|| {
                            RuntimeSemanticProjectionError::Dialogue {
                                owner: Some(owner),
                                reason: format!(
                                    "content insertion producer {expression:?} has no checked expression fact"
                                ),
                            }
                        })?;
                            let ty = checked.value_type().ok_or_else(|| {
                            RuntimeSemanticProjectionError::Dialogue {
                                owner: Some(owner),
                                reason: format!(
                                    "content insertion producer {expression:?} has no runtime value type"
                                ),
                            }
                        })?;
                            let runtime_ty =
                                runtime_type_under(ty, instance, symbols, world, analysis)?;
                            let semantic_type = runtime_ty.identity();
                            if semantic_type
                                != arcweft_core::value::RuntimeDialogueOpaqueRole::Content
                                    .semantic_identity()
                            {
                                return Err(RuntimeSemanticProjectionError::Dialogue {
                                    owner: Some(owner),
                                    reason: format!(
                                        "content insertion producer {expression:?} is not the exact Content opaque type"
                                    ),
                                });
                            }
                            let slot = next_dialogue_slot(owner, output.values.len())?;
                            output.values.push(RuntimeDialogueValueExpression::new(
                                slot,
                                RuntimeDialogueValueRole::Content,
                                expression,
                                runtime_ty,
                            ));
                            nodes.push(RichTextNode::ContentInsert {
                                slot,
                                on_error: insertion.failure_selection().clone(),
                            });

                            if let Some(child) = body {
                                let (fragment, nested) =
                                    self.fragment(child.content().id().owner(), child)?;
                                output.nested.push(fragment);
                                output.nested.extend(nested);
                            }
                        }
                        CheckedContentEmission::Modifier(modifier) => {
                            let body = self.attached_nodes(owner, body, output)?;
                            nodes.push(RichTextNode::Scope {
                                style: Box::new(lower_content_modifier(owner, modifier)?),
                                origin: lower_content_style_origin(
                                    project,
                                    insertion.site().raw(),
                                )?,
                                body,
                            });
                        }
                        CheckedContentEmission::Fx(application) => {
                            let body = self.attached_nodes(owner, body, output)?;
                            nodes.push(RichTextNode::Scope {
                                origin: lower_content_style_origin(
                                    project,
                                    insertion.site().raw(),
                                )?,
                                style: Box::new(lower_content_fx_application(
                                    owner,
                                    application,
                                    self.fx_catalog,
                                    analysis.checked_fx_definitions(),
                                )?),
                                body,
                            });
                        }
                        CheckedContentEmission::Ruby(ruby) => {
                            let body = self.attached_nodes(owner, body, output)?;
                            nodes.push(RichTextNode::Ruby {
                                body,
                                ruby: ruby.reading().to_owned(),
                            });
                        }
                        CheckedContentEmission::Raw => {
                            let Some(checked) = body else {
                                return Err(RuntimeSemanticProjectionError::Dialogue {
                                    owner: Some(owner),
                                    reason: "raw Content emission has no checked literal body"
                                        .to_owned(),
                                });
                            };
                            if checked.admission() != CheckedAttachedContentAdmission::Literal {
                                return Err(RuntimeSemanticProjectionError::Dialogue {
                                    owner: Some(owner),
                                    reason: "raw Content emission has a non-literal checked body"
                                        .to_owned(),
                                });
                            }
                            let [CheckedDialogueToken::RawLiteral(text)] =
                                checked.content().tokens()
                            else {
                                return Err(RuntimeSemanticProjectionError::Dialogue {
                                owner: Some(owner),
                                reason:
                                    "raw Content emission requires exactly one checked raw literal"
                                        .to_owned(),
                            });
                            };
                            nodes.push(RichTextNode::Raw {
                                text: text.to_string(),
                            });
                        }
                        CheckedContentEmission::ObjectSpan(_) => {
                            let body = self.attached_nodes(owner, body, output)?;
                            let proxy = text_proxy::lower_checked_object_emission(
                                owner,
                                insertion.emission(),
                                analysis,
                            )?;
                            nodes.push(RichTextNode::Scope {
                                style: Box::new(RichTextStyle::Object { proxy }),
                                origin: lower_content_style_origin(
                                    project,
                                    insertion.site().raw(),
                                )?,
                                body,
                            });
                        }
                    }
                }
            }
        }
        if cursor.effects.len() != 0 {
            return Err(RuntimeSemanticProjectionError::Dialogue {
                owner: Some(owner),
                reason: "checked RichText effect-site inventory was not consumed exactly"
                    .to_owned(),
            });
        }
        Ok(nodes)
    }

    fn point_action(
        &self,
        cursor: &mut BodyCursor<'_>,
        output: &mut ContentAssembly,
        nodes: &mut Vec<RichTextNode>,
        action: &CheckedRichTextAction,
    ) -> Result<(), RuntimeSemanticProjectionError> {
        let owner = cursor.owner;
        match action {
            CheckedRichTextAction::Control { action, .. } => {
                let control = match action {
                    CheckedDialogueControl::Page => RichTextControl::Page,
                    CheckedDialogueControl::LineWait => RichTextControl::LineWait,
                    CheckedDialogueControl::HardBreak => RichTextControl::HardBreak,
                    CheckedDialogueControl::TimedWait { duration } => RichTextControl::TimedWait {
                        duration_millis: duration.millis,
                    },
                    CheckedDialogueControl::Clear => RichTextControl::Clear,
                    CheckedDialogueControl::Reset => RichTextControl::Reset,
                    CheckedDialogueControl::RevealRate { milli_cps } => {
                        RichTextControl::RevealRate {
                            milli_cps: Milli(milli_cps.0),
                        }
                    }
                };
                nodes.push(RichTextNode::Control { control });
            }
            CheckedRichTextAction::Host { action, .. } => {
                self.host_action(cursor, output, nodes, action)?;
            }
            CheckedRichTextAction::Marker(marker) => {
                if marker.coordinate().ordinal().get() != cursor.next_mark {
                    return Err(RuntimeSemanticProjectionError::Dialogue {
                        owner: Some(owner),
                        reason: "checked RichText marker coordinate is not in content order"
                            .to_owned(),
                    });
                }
                let mark = RuntimeDialogueMarkId::from_zero_based(output.marks.len()).ok_or_else(
                    || RuntimeSemanticProjectionError::Dialogue {
                        owner: Some(owner),
                        reason: "checked RichText mark ordinal exceeds the runtime domain"
                            .to_owned(),
                    },
                )?;
                if output
                    .marks
                    .insert(marker.coordinate().clone(), mark)
                    .is_some()
                {
                    return Err(RuntimeSemanticProjectionError::Dialogue {
                        owner: Some(owner),
                        reason: "checked RichText marker coordinate occurs more than once"
                            .to_owned(),
                    });
                }
                cursor.next_mark = cursor.next_mark.checked_add(1).ok_or_else(|| {
                    RuntimeSemanticProjectionError::Dialogue {
                        owner: Some(owner),
                        reason: "checked RichText mark cursor overflow".to_owned(),
                    }
                })?;
                nodes.push(RichTextNode::Control {
                    control: RichTextControl::Mark {
                        mark,
                        diagnostic_name: marker.diagnostic_name().as_str().to_owned(),
                    },
                });
            }
        }
        Ok(())
    }

    fn host_action(
        &self,
        cursor: &mut BodyCursor<'_>,
        output: &mut ContentAssembly,
        nodes: &mut Vec<RichTextNode>,
        event: &CheckedDialogueHostEvent,
    ) -> Result<(), RuntimeSemanticProjectionError> {
        let owner = cursor.owner;
        let static_event = match event {
            CheckedDialogueHostEvent::Voice { source } => DialogueHostEvent::Voice {
                source: match source {
                    CheckedVoiceSource::Auto => DialogueVoiceSource::Auto,
                    CheckedVoiceSource::Identity(id) => DialogueVoiceSource::Identity {
                        id: id.as_str().to_owned(),
                    },
                },
            },
            CheckedDialogueHostEvent::Face { expression } => DialogueHostEvent::Face {
                expression: expression.as_str().to_owned(),
            },
            CheckedDialogueHostEvent::Pose { pose } => DialogueHostEvent::Pose {
                pose: pose.as_str().to_owned(),
            },
            CheckedDialogueHostEvent::Show { entity } => DialogueHostEvent::Show {
                entity: entity.as_str().to_owned(),
            },
            CheckedDialogueHostEvent::Hide { entity } => DialogueHostEvent::Hide {
                entity: entity.as_str().to_owned(),
            },
            CheckedDialogueHostEvent::Move { x, y } => DialogueHostEvent::Move {
                x: Milli(x.milli),
                y: Milli(y.milli),
            },
            CheckedDialogueHostEvent::Scale { x, y } => DialogueHostEvent::Scale {
                x: Milli(x.0),
                y: Milli(y.0),
            },
            CheckedDialogueHostEvent::Rotate { angle } => DialogueHostEvent::Rotate {
                angle: RichTextAngle {
                    degrees: Milli(angle.milli_degrees),
                },
            },
            CheckedDialogueHostEvent::Animation { animation } => DialogueHostEvent::Anim {
                animation: animation.as_str().to_owned(),
            },
            CheckedDialogueHostEvent::Shake { amplitude } => DialogueHostEvent::Shake {
                amplitude: Milli(amplitude.milli),
            },
            CheckedDialogueHostEvent::TimedCue { .. } | CheckedDialogueHostEvent::Call { .. } => {
                let site = cursor.effects.next().ok_or_else(|| {
                    RuntimeSemanticProjectionError::Dialogue {
                        owner: Some(owner),
                        reason: "RichText effect has no checked source-ordered site".to_owned(),
                    }
                })?;
                let runtime_site = runtime_dialogue_effect_site_id(owner, output.effects.len())?;
                match (event, site.trigger()) {
                    (
                        CheckedDialogueHostEvent::TimedCue { .. },
                        CheckedDialogueEffectTrigger::Delay(_),
                    ) => {}
                    (
                        CheckedDialogueHostEvent::Call { .. },
                        CheckedDialogueEffectTrigger::Content,
                    ) => {
                        nodes.push(RichTextNode::Control {
                            control: RichTextControl::Effect { site: runtime_site },
                        });
                    }
                    _ => {
                        return Err(RuntimeSemanticProjectionError::Dialogue {
                            owner: Some(owner),
                            reason: "RichText effect differs from its checked source-ordered site"
                                .to_owned(),
                        });
                    }
                }
                output.effects.push(self.effect(owner, site, runtime_site)?);
                return Ok(());
            }
            CheckedDialogueHostEvent::Signal { signal } => DialogueHostEvent::Signal {
                signal: signal.as_str().to_owned(),
            },
        };
        nodes.push(RichTextNode::HostEvent {
            event: static_event,
        });
        Ok(())
    }

    fn effect(
        &self,
        owner: ExprId,
        site: &CheckedDialogueEffectSite,
        runtime_site: arcweft_core::runtime_id::RuntimeDialogueEffectSiteId,
    ) -> Result<RuntimeDialogueEffectProgramFact, RuntimeSemanticProjectionError> {
        let (symbols, world, analysis) = (self.symbols, self.world, self.analysis);
        let local_uses = &self.application.local_uses;
        let instance = self.application.solution;
        let operation = match site.operation() {
            CheckedDialogueEffectOperation::EvaluatedEffect(effect) => {
                RuntimeDialogueEffectOperationFact::evaluated_effect(
                    runtime_evaluated_effect_under(effect, symbols, world, analysis, instance)?,
                )
            }
            CheckedDialogueEffectOperation::Call {
                application,
                application_digest,
                result,
            } => {
                let call_owner = application.raw().expression();
                let checked_application = analysis
                    .call(call_owner)
                    .and_then(|facts| facts.selected_application())
                    .ok_or_else(|| RuntimeSemanticProjectionError::Dialogue {
                        owner: Some(owner),
                        reason: format!(
                            "dialogue point-action call {call_owner:?} has no selected application"
                        ),
                    })?;
                if checked_application.digest() != *application_digest || *result != TypeKind::Unit
                {
                    return Err(RuntimeSemanticProjectionError::Dialogue {
                        owner: Some(owner),
                        reason: format!(
                            "dialogue point-action call {call_owner:?} disagrees with its checked application or Unit result"
                        ),
                    });
                }
                RuntimeDialogueEffectOperationFact::ordinary_call(
                    site.root(),
                    call_owner,
                    runtime_type_under(result, instance, symbols, world, analysis)?,
                )
            }
        };
        let trigger = match site.trigger() {
            CheckedDialogueEffectTrigger::Content => RuntimeDialogueEffectTrigger::Content,
            CheckedDialogueEffectTrigger::Delay(at) => {
                let nanos = at.millis.checked_mul(1_000_000).ok_or_else(|| {
                    RuntimeSemanticProjectionError::Dialogue {
                        owner: Some(owner),
                        reason: "checked RichText cue duration exceeds logical time".to_owned(),
                    }
                })?;
                RuntimeDialogueEffectTrigger::Delay {
                    duration: LogicalDuration::from_nanos(nanos),
                    duration_type: runtime_type_under(
                        &TypeKind::Duration,
                        instance,
                        symbols,
                        world,
                        analysis,
                    )?,
                    schedule_handle_type: self.cue_handle_type.clone(),
                }
            }
        };
        let captures = site
            .captures()
            .iter()
            .map(|capture| {
                let site = arcweft_lang_sema::final_analysis::CheckedLocalUseSite::Capture {
                    owner: site.root(),
                    local: capture.local(),
                };
                RuntimeExecutableCaptureFact::try_new(
                    capture.local(),
                    analysis
                        .local_binding_origin(capture.local())
                        .map_err(|error| RuntimeSemanticProjectionError::Type {
                            reason: error.to_string(),
                        })?,
                    local_uses.value_transfer_at(site).ok_or_else(|| {
                        RuntimeSemanticProjectionError::Dialogue {
                            owner: Some(owner),
                            reason: "dialogue effect capture has no selected value transfer"
                                .to_owned(),
                        }
                    })?,
                    runtime_type_under(capture.ty(), instance, symbols, world, analysis)?,
                )
                .map_err(|error| RuntimeSemanticProjectionError::Dialogue {
                    owner: Some(owner),
                    reason: error.to_string(),
                })
            })
            .collect::<Result<Vec<_>, RuntimeSemanticProjectionError>>()?;
        RuntimeDialogueEffectProgramFact::try_new(
            runtime_site,
            trigger,
            site.clone(),
            runtime_type_under(
                &TypeKind::function_with_effects(
                    [],
                    TypeKind::Unit,
                    arcweft_lang_sema::effect_row::EffectRow::closed(site.effects().clone()),
                ),
                instance,
                symbols,
                world,
                analysis,
            )?,
            operation,
            captures,
        )
        .map_err(|error| RuntimeSemanticProjectionError::Dialogue {
            owner: Some(owner),
            reason: error.to_string(),
        })
    }
}

fn next_dialogue_slot(
    owner: ExprId,
    index: usize,
) -> Result<RuntimeDialogueValueSlotId, RuntimeSemanticProjectionError> {
    RuntimeDialogueValueSlotId::from_zero_based(index).ok_or_else(|| {
        RuntimeSemanticProjectionError::Dialogue {
            owner: Some(owner),
            reason: "dialogue value slot count exceeds u32".to_owned(),
        }
    })
}

fn make_dialogue_content_template(
    owner: ExprId,
    id: RuntimeDialogueContentTemplateId,
    document: RichTextDocument,
    effects: &[RuntimeDialogueEffectProgramFact],
    marks: &BTreeMap<StableCheckedDialogueMarkCoordinate, RuntimeDialogueMarkId>,
    slots: Vec<DialogueContentTemplateSlot>,
) -> Result<DialogueContentFragmentTemplate, RuntimeSemanticProjectionError> {
    let mut mark_labels = Vec::new();
    collect_mark_labels(&document.nodes, &mut mark_labels);
    if mark_labels.len() != marks.len() {
        return Err(RuntimeSemanticProjectionError::Dialogue {
            owner: Some(owner),
            reason: "dialogue content mark inventory is not bijective".to_owned(),
        });
    }
    let template_marks = mark_labels
        .into_iter()
        .enumerate()
        .map(|(index, label)| {
            RuntimeDialogueMarkId::from_zero_based(index)
                .map(|mark| DialogueContentTemplateMark::new(mark, label))
                .ok_or_else(|| RuntimeSemanticProjectionError::Dialogue {
                    owner: Some(owner),
                    reason: "dialogue mark identity exceeds the runtime domain".to_owned(),
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let template_effects = effects
        .iter()
        .enumerate()
        .map(|(index, effect)| {
            let expected =
                arcweft_core::runtime_id::RuntimeDialogueEffectSiteId::from_zero_based(index)
                    .ok_or_else(|| RuntimeSemanticProjectionError::Dialogue {
                        owner: Some(owner),
                        reason: "dialogue effect identity exceeds the runtime domain".to_owned(),
                    })?;
            if effect.site() != expected {
                return Err(RuntimeSemanticProjectionError::Dialogue {
                    owner: Some(owner),
                    reason: "dialogue effect inventory is not canonical".to_owned(),
                });
            }
            Ok(DialogueContentTemplateEffect::new(expected))
        })
        .collect::<Result<Vec<_>, _>>()?;
    DialogueContentFragmentTemplate::try_new_canonical(
        id,
        slots,
        template_marks,
        template_effects,
        document,
    )
    .map_err(|error| RuntimeSemanticProjectionError::Dialogue {
        owner: Some(owner),
        reason: error.to_string(),
    })
}

fn runtime_dialogue_mark_facts(
    template: RuntimeDialogueContentTemplateId,
    marks: &BTreeMap<StableCheckedDialogueMarkCoordinate, RuntimeDialogueMarkId>,
) -> Box<[RuntimeDialogueMarkFact]> {
    let mut facts = marks
        .iter()
        .map(|(coordinate, mark)| {
            RuntimeDialogueMarkFact::new(
                coordinate.clone(),
                RuntimeDialogueMarkKey::new(template, *mark),
            )
        })
        .collect::<Vec<_>>();
    facts.sort_by_key(|fact| fact.key().mark());
    facts.into_boxed_slice()
}

fn collect_mark_labels(nodes: &[RichTextNode], labels: &mut Vec<String>) {
    for node in nodes {
        match node {
            RichTextNode::Control {
                control:
                    RichTextControl::Mark {
                        diagnostic_name, ..
                    },
            } => labels.push(diagnostic_name.clone()),
            RichTextNode::Scope { body, .. } | RichTextNode::Ruby { body, .. } => {
                collect_mark_labels(body, labels);
            }
            _ => {}
        }
    }
}

fn runtime_dialogue_effect_site_id(
    owner: ExprId,
    index: usize,
) -> Result<arcweft_core::runtime_id::RuntimeDialogueEffectSiteId, RuntimeSemanticProjectionError> {
    arcweft_core::runtime_id::RuntimeDialogueEffectSiteId::from_zero_based(index).ok_or_else(|| {
        RuntimeSemanticProjectionError::Dialogue {
            owner: Some(owner),
            reason: "checked RichText effect-site ordinal exceeds the runtime domain".to_owned(),
        }
    })
}
