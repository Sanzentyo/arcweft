use super::*;
use arcweft_bundle::fx_definitions::FxDefinitions;
use arcweft_presentation::fx::{
    FiniteF32, FxApplication, FxColor, FxDefinition, FxPhase, FxPropertyId, FxRuntimeValue,
    FxStaticDefinitionArgumentValue, FxStaticValue, FxTarget, Length, MotionFunction,
    builtin::{
        BUILTIN_FX_CALLABLE_CATALOG, BuiltinFxActiveAbiParameterSet, BuiltinFxCallableRowId,
        BuiltinFxParameterBinding, BuiltinFxParameterId, BuiltinFxParameterPresence,
        BuiltinFxSpecialization,
    },
};
use serde_json::json;

#[test]
#[ignore = "milestone-only rich-text effects animation sample; runs many native object captures"]
fn authored_animation_effects_follow_the_active_dialogue_and_capture_time() {
    use FxPhase::{GlyphColor, GlyphMask, GlyphTransform, OffscreenPass, PostProcess};

    let shader = sample_frame("say.effects.shader", 4.0);
    let (warm, _) = shader.effect("warm glow shader", "shader", OffscreenPass);
    assert!(matches!(
        warm.template().static_arguments(),
        [FxStaticDefinitionArgumentValue::Resource(resource)] if resource.as_str() == "warm_glow"
    ));
    assert_channels(&shader, "warm glow shader", |pixel| {
        pixel[0] > pixel[1].saturating_add(25) && pixel[1] > pixel[2].saturating_add(20)
    });
    shader.effect("色sparkle", "sparkle", GlyphColor);
    assert_channels(&shader, "色sparkle", |pixel| {
        pixel[0] > pixel[1].saturating_add(35) && pixel[0] > pixel[2].saturating_add(20)
    });

    let post = sample_frame("say.effects.post", 4.0);
    post.effect("post wave effect", "wave", PostProcess);
    assert_channels(&post, "post wave effect", |_| true);
    post.effect("post sparkle", "sparkle", PostProcess);
    assert_channels(&post, "post sparkle", |pixel| {
        pixel[0] > pixel[1].saturating_add(20) && pixel[2] > pixel[1].saturating_add(10)
    });
    let authored = sample_frame("say.effects.source.post", 4.0);
    let (post_tint, definition) =
        authored.effect("source post effect", "source_magenta", PostProcess);
    assert!(definition.graph().nodes().iter().filter_map(|node| node.properties()).flatten().any(|property| {
        property.id() == FxPropertyId::Resource
            && matches!(property.value(), FxStaticValue::Resource(id) if id.as_str() == "screen_tint")
    }));
    assert_eq!(
        runtime_argument(post_tint, definition, "tint"),
        &FxRuntimeValue::Color(FxColor::from_rgba8([0xe4, 0x58, 0xc5, 0xff]))
    );
    assert_channels(&authored, "source post effect", |pixel| {
        pixel[0] > pixel[1].saturating_add(15) && pixel[2] > pixel[1].saturating_add(10)
    });

    let motion = sample_frame("say.effects.motion", 4.0);
    let later_motion = sample_frame("say.effects.motion", 4.5);
    let (builtin, _) = motion.effect("関数motion", "motion", GlyphTransform);
    let row = BUILTIN_FX_CALLABLE_CATALOG
        .get(BuiltinFxCallableRowId::MotionGlyphTransform)
        .unwrap();
    let active = BuiltinFxActiveAbiParameterSet::from_parameters(
        row.parameters().iter().copied().filter_map(|parameter| {
            (parameter.binding() == BuiltinFxParameterBinding::Abi
                && (matches!(
                    parameter.id(),
                    BuiltinFxParameterId::Amplitude | BuiltinFxParameterId::Speed
                ) || matches!(
                    parameter.presence(),
                    BuiltinFxParameterPresence::Required | BuiltinFxParameterPresence::Defaulted(_)
                )))
            .then_some(parameter.id())
        }),
    );
    let orbit = BuiltinFxSpecialization::try_new(
        row.id(),
        FxTarget::Glyph,
        Some(MotionFunction::BreathOrbit),
        active,
    )
    .unwrap()
    .definition_id()
    .unwrap();
    assert_eq!(builtin.definition(), &orbit);
    assert_animated(&motion, &later_motion, "関数motion");
    motion.effect("関数orbit", "breath_orbit", GlyphTransform);
    assert_animated(&motion, &later_motion, "関数orbit");
    let (drift, definition) = motion.effect("関数transform", "source_drift", GlyphTransform);
    assert_eq!(
        runtime_argument(drift, definition, "amplitude"),
        &FxRuntimeValue::Length(Length::try_pixels(5.0).unwrap())
    );
    assert_eq!(
        runtime_argument(drift, definition, "speed"),
        &FxRuntimeValue::F32(FiniteF32::try_new(0.8).unwrap())
    );
    assert_animated(&motion, &later_motion, "関数transform");

    let hidden = sample_frame("say.effects.reveal", 0.0);
    let reveal = sample_frame("say.effects.reveal", 4.0);
    let later_reveal = sample_frame("say.effects.reveal", 4.5);
    let text = "重ね掛けtypewriter";
    for (id, phase) in [
        ("typewriter", GlyphMask),
        ("wave", GlyphTransform),
        ("shake", GlyphTransform),
        ("sparkle", GlyphTransform),
    ] {
        reveal.effect(text, id, phase);
    }
    let (hidden_mask, hidden_bytes) = hidden.capture(text, "mask");
    assert_eq!(hidden_mask.content_pixels, Some(0));
    assert!(
        hidden_bytes
            .as_chunks::<4>()
            .0
            .iter()
            .all(|pixel| pixel[3] == 0)
    );
    let (revealed_mask, revealed_bytes) = reveal.capture(text, "mask");
    assert!(revealed_mask.content_pixels.unwrap() > 0);
    assert!(
        revealed_bytes
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] > 0)
    );
    assert_animated(&reveal, &later_reveal, text);

    for text in ["回転して膨らむ文字", "縦回転"] {
        for id in ["spin", "pulse"] {
            reveal.effect(text, id, GlyphTransform);
        }
        assert_animated(&reveal, &later_reveal, text);
    }
    let vertical = serde_json::to_value(run_object(&reveal.observed, "縦回転")).unwrap();
    assert_eq!(
        vertical["rich_text_ref"]["presentation"]["layout"]["writing_mode"],
        "vertical_rl",
    );
}

struct EffectsSampleFrame {
    observed: NativePlayerObservedFrame,
    definitions: FxDefinitions,
}

impl EffectsSampleFrame {
    fn effect(&self, text: &str, name: &str, phase: FxPhase) -> (&FxApplication, &FxDefinition) {
        let object = run_object(&self.observed, text);
        let presentation = object
            .rich_text_ref
            .as_ref()
            .unwrap()
            .presentation
            .as_ref()
            .unwrap();
        let application = presentation
            .fx
            .iter()
            .find(|application| {
                let id = application.definition();
                if id.package() == "arcweft.builtin" {
                    id.function()
                        .split_once(".h")
                        .is_some_and(|(family, _)| family == name)
                } else {
                    id.package() == "org.arcweft.samples.rich-text-effects-animation"
                        && id.function().rsplit('.').next() == Some(name)
                }
            })
            .unwrap_or_else(|| panic!("missing Fx {name} on {text}: {:?}", presentation.fx));
        let definition = self.definitions.get(application.definition()).unwrap();
        application.validate_for_definition(definition).unwrap();
        assert!(
            definition
                .graph()
                .nodes()
                .iter()
                .filter_map(|node| node.properties())
                .flatten()
                .any(|property| {
                    property.id() == FxPropertyId::Phase
                        && property.value() == &FxStaticValue::Phase(phase)
                }),
            "{text}: expected {phase:?} in {:?}",
            definition.graph()
        );
        let tree = self
            .observed
            .report
            .presentation_tree
            .nodes
            .iter()
            .find(|node| node.id == object.id)
            .unwrap();
        assert!(
            tree.fx.iter().any(|projected| {
                projected.id == application.definition().to_string()
                    && projected.authored_ordinal == application.authored_ordinal()
            }),
            "{text}: the tree projects the exact issued Fx"
        );
        (application, definition)
    }

    fn capture(
        &self,
        text: &str,
        kind: &str,
    ) -> (arcweft_agent_protocol::image::AgentImageMetadata, Vec<u8>) {
        raw_attachment(&self.observed, run_object(&self.observed, text), kind)
    }
}

fn runtime_argument<'a>(
    application: &'a FxApplication,
    definition: &FxDefinition,
    name: &str,
) -> &'a FxRuntimeValue {
    let parameter = definition
        .parameters()
        .iter()
        .find(|parameter| parameter.name() == name)
        .unwrap();
    let index = definition
        .parameter_layout()
        .runtime_rows()
        .iter()
        .position(|row| row.parameter() == parameter.parameter_ref())
        .unwrap();
    &application.template().initial_runtime()[index]
}

fn sample_frame(line: &str, time: f32) -> EffectsSampleFrame {
    let frame = observe_sample_line(
        json!({
            "manifest": Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../samples/rich-text-effects-animation/arcw.toml"),
            "profile": "main",
            "steps": 4,
            "max_ops": 128,
        }),
        line,
        Some(time),
        |runtime, observed| EffectsSampleFrame {
            observed,
            definitions: runtime.session.fx_definitions().clone(),
        },
    );
    let report = &frame.observed.report;
    assert_eq!(
        report.capture_time_millis,
        Some(super::super::super::agent_capture_time_millis(time))
    );
    let line = arcweft_core::plan::RuntimeLineId::from_runtime_line_value(line).unwrap();
    let dialogue = report
        .objects
        .iter()
        .find(|object| object.role == "dialogue_view")
        .unwrap();
    let context = report
        .text_contexts
        .resolve(dialogue.text_context.as_ref().unwrap())
        .unwrap();
    let AgentTextContextContent::DisplayStage { context, .. } = &context.content else {
        panic!("the active dialogue owns the retained display stage");
    };
    assert_eq!(context.frame().line, line);
    frame
}

fn assert_channels(frame: &EffectsSampleFrame, text: &str, tint: impl Fn(&[u8]) -> bool) {
    let (metadata, bytes) = frame.capture(text, "color");
    assert!(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] > 0 && tint(pixel)),
        "{text}: {metadata:?}"
    );
}

fn assert_animated(first: &EffectsSampleFrame, second: &EffectsSampleFrame, text: &str) {
    let (early, early_bytes) = first.capture(text, "color");
    let (late, late_bytes) = second.capture(text, "color");
    assert_ne!(early_bytes, late_bytes, "{text}: {early:?} vs {late:?}");
}
