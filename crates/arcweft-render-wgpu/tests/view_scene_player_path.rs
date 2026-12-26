#[path = "support/gpu.rs"]
mod gpu;

use arcweft_presentation::hit::HitRect;
use arcweft_render_wgpu::geometry::{
    ChoiceScroll, InteractionVisualState, PreparedViewScene, RenderPreferences, RenderScene,
    RenderViewport, SharedFramePlanContext,
};
use arcweft_render_wgpu::offscreen::{CaptureRequest, SharedFrameCapture, SharedOffscreenCapture};
use arcweft_render_wgpu::view_compositor::ViewCompositorPlan;
use arcweft_render_wgpu::view_scene::{
    PreparedTextId, ViewAffine2D, ViewBlendMode, ViewClipPath, ViewColorRgba8,
    ViewCompositingEffects, ViewCompositingGroup, ViewFillRule, ViewFilter, ViewFilterList,
    ViewGradientStop, ViewIsolation, ViewLength, ViewMask, ViewMaskGradient, ViewMaskImage,
    ViewMaskRepeat, ViewPaintNode, ViewPrimitive, ViewPrimitiveRange, ViewScene, ViewSceneContext,
    ViewSolidRect, ViewTextPrimitive,
};

fn viewport() -> RenderViewport {
    RenderViewport {
        logical_width: 320.0,
        logical_height: 180.0,
        physical_width: 640,
        physical_height: 360,
        scale_factor: 2.0,
    }
}

fn empty_scene() -> RenderScene {
    RenderScene {
        content_avoidance_regions: Vec::new(),
        choices: Vec::new(),
        text_inputs: Vec::new(),
        action_buttons: Vec::new(),
        focus_groups: Vec::new(),
        focus_navigation: Vec::new(),
        images: Vec::new(),
        viewport: viewport(),
        visual_time_millis: 0,
        preferences: RenderPreferences::default(),
        interaction: InteractionVisualState::default(),
        choice_scroll: ChoiceScroll::default(),
        scroll_regions: Vec::new(),
    }
}

fn white() -> ViewColorRgba8 {
    ViewColorRgba8 {
        red: 255,
        green: 255,
        blue: 255,
        alpha: 255,
    }
}

fn direct(index: u32) -> ViewPaintNode {
    ViewPaintNode::Direct(ViewSceneContext {
        transform: ViewAffine2D::IDENTITY,
        opacity: 1.0,
        clip: None,
        primitive_range: ViewPrimitiveRange {
            start: index,
            end: index + 1,
        },
    })
}

fn direct_scene() -> ViewScene {
    let mut scene = ViewScene::new(320.0, 180.0);
    scene.push_primitive(ViewPrimitive::SolidRect(ViewSolidRect {
        bounds: HitRect::new(12.0, 16.0, 80.0, 40.0),
        color: white(),
    }));
    scene.push_paint_node(direct(0));
    scene
}

#[test]
fn view_scene_attaches_to_prepared_frame_without_replacing_base_fields() {
    let prepared = SharedFramePlanContext::new()
        .prepare(&empty_scene())
        .expect("base prepared frame")
        .with_view_scenes([PreparedViewScene::new(direct_scene())]);

    assert_eq!(prepared.view_scenes().len(), 1);
    assert_eq!(prepared.view_scenes()[0].scene.primitives().len(), 1);
    assert!(!prepared.rectangles.is_empty(), "base background remains");
}

#[test]
fn direct_only_view_scene_produces_compositor_direct_plan() {
    let scene = direct_scene();
    let plan = ViewCompositorPlan::from_scene(&scene, 2.0);

    assert_eq!(plan.nodes().len(), 1);
    assert_eq!(plan.backdrop_copy_count(), 0);
    assert!(plan.offscreen_target_count() >= 1);
}

#[test]
fn filter_and_backdrop_scene_plans_offscreen_and_one_backdrop_copy() {
    let effects = ViewCompositingEffects {
        filters: ViewFilterList::new([ViewFilter::DropShadow {
            offset_x_px: 4.0,
            offset_y_px: 8.0,
            blur_radius_px: 6.0,
            color: white(),
        }]),
        backdrop_filters: ViewFilterList::new([ViewFilter::Blur { radius_px: 4.0 }]),
        ..ViewCompositingEffects::default()
    };
    let group = ViewCompositingGroup::new(HitRect::new(0.0, 0.0, 160.0, 90.0), effects)
        .with_children(vec![direct(0)]);
    let mut scene = direct_scene();
    scene.replace_paint_nodes(vec![ViewPaintNode::Group(group)]);

    let plan = ViewCompositorPlan::from_scene(&scene, 1.0);

    assert!(plan.offscreen_target_count() >= 2);
    assert_eq!(plan.backdrop_copy_count(), 1);
}

#[test]
fn text_primitive_references_canonical_prepared_item_directly() {
    let mut scene = ViewScene::new(320.0, 180.0);
    scene.push_primitive(ViewPrimitive::Text(ViewTextPrimitive {
        text: PreparedTextId::from_index(0),
    }));
    scene.push_paint_node(direct(0));

    let prepared_view = PreparedViewScene::new(scene);

    assert_eq!(
        prepared_view.scene.primitives(),
        [ViewPrimitive::Text(ViewTextPrimitive {
            text: PreparedTextId::from_index(0),
        })]
    );
}

fn group(effects: ViewCompositingEffects, children: Vec<ViewPaintNode>) -> ViewCompositingGroup {
    ViewCompositingGroup::new(HitRect::new(20.0, 20.0, 160.0, 96.0), effects)
        .with_children(children)
}

fn composite(
    capture: &mut SharedOffscreenCapture,
    layer: ViewCompositingGroup,
) -> SharedFrameCapture {
    let mut scene = ViewScene::new(320.0, 180.0);
    scene.push_primitive(ViewPrimitive::SolidRect(ViewSolidRect {
        bounds: HitRect::new(0.0, 0.0, 320.0, 180.0),
        color: ViewColorRgba8 {
            red: 0,
            green: 0,
            blue: 255,
            alpha: 255,
        },
    }));
    scene.push_primitive(ViewPrimitive::SolidRect(ViewSolidRect {
        bounds: HitRect::new(20.0, 20.0, 160.0, 64.0),
        color: ViewColorRgba8 {
            red: 255,
            green: 0,
            blue: 0,
            alpha: 255,
        },
    }));
    scene.push_paint_node(direct(0));
    scene.push_paint_node(ViewPaintNode::Group(layer));
    let frame = SharedFramePlanContext::new()
        .prepare(&empty_scene())
        .expect("prepare the background")
        .with_view_scenes([PreparedViewScene::new(scene)]);
    capture
        .capture(&frame, &CaptureRequest::whole_frame_color())
        .expect("read back the composited scene")
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn curved_clip_and_gradient_mask_intersect_in_translated_group() {
    let mut capture = gpu::offscreen();
    let mask = ViewMask {
        image: ViewMaskImage::Gradient(ViewMaskGradient::Linear {
            angle_degrees: 90.0,
            stops: vec![
                ViewGradientStop {
                    offset: 0.0,
                    color: white(),
                },
                ViewGradientStop {
                    offset: 1.0,
                    color: ViewColorRgba8 {
                        alpha: 0,
                        ..white()
                    },
                },
            ],
        }),
        repeat: ViewMaskRepeat::NoRepeat,
        ..ViewMask::default()
    };
    let mut effects = ViewCompositingEffects {
        masks: vec![mask],
        ..ViewCompositingEffects::default()
    };
    let masked = composite(&mut capture, group(effects.clone(), vec![direct(1)]));
    effects.clip_path = Some(Box::new(ViewClipPath::Path {
        fill_rule: ViewFillRule::EvenOdd,
        data: "M0 0 C80 12 120 12 160 0 L160 96 L0 96 Z".into(),
    }));
    let clipped = composite(&mut capture, group(effects, vec![direct(1)]));
    // The viewport has two physical pixels per logical unit. At the center the
    // curved edge cuts into the rectangle, while both interior samples retain the mask.
    let outside = gpu::capture_pixel(&clipped, 10, 10);
    assert_eq!(outside, [0, 0, 255, 255]);
    assert_ne!(gpu::capture_pixel(&masked, 200, 46), outside);
    assert_eq!(gpu::capture_pixel(&clipped, 200, 46), outside);
    let left = gpu::capture_pixel(&clipped, 100, 128);
    let right = gpu::capture_pixel(&clipped, 300, 128);
    assert_eq!(left, gpu::capture_pixel(&masked, 100, 128));
    assert_eq!(right, gpu::capture_pixel(&masked, 300, 128));
    assert!(
        left[0] > right[0] && left[2] < right[2],
        "{left:?}, {right:?}"
    );
    assert!(left[0] > left[2] && right[0] < right[2]);
    assert!(right[0] > 0 && left[2] > 0);
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn screen_blend_preserves_the_blue_backdrop_as_red_opacity_changes() {
    let mut capture = gpu::offscreen();
    let mut previous = 0;
    for opacity in [0.25, 0.5, 1.0] {
        let frame = composite(
            &mut capture,
            group(
                ViewCompositingEffects {
                    opacity,
                    blend_mode: ViewBlendMode::Screen,
                    ..ViewCompositingEffects::default()
                },
                vec![direct(1)],
            ),
        );
        assert_eq!(gpu::capture_pixel(&frame, 10, 10), [0, 0, 255, 255]);
        let [red, green, blue, alpha] = gpu::capture_pixel(&frame, 200, 128);
        assert_eq!([green, blue, alpha], [0, 255, 255]);
        assert!(red > previous);
        previous = red;
    }
    assert_eq!(previous, 255);
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn filtered_backdrop_is_clipped_with_the_group_before_opacity() {
    let mut capture = gpu::offscreen();
    let mut effects = ViewCompositingEffects {
        backdrop_filters: ViewFilterList::new([ViewFilter::Invert(1.0)]),
        clip_path: Some(Box::new(ViewClipPath::Inset {
            inset: [
                ViewLength::Px(0.0),
                ViewLength::Px(0.0),
                ViewLength::Px(0.0),
                ViewLength::Px(32.0),
            ],
            radius: std::array::from_fn(|_| ViewLength::Px(0.0)),
        })),
        ..ViewCompositingEffects::default()
    };
    let opaque = composite(&mut capture, group(effects.clone(), vec![direct(1)]));
    // The red foreground is shorter than the group. The exposed strip must
    // show the inverted blue parent, except where the inset clips it away.
    assert_eq!(gpu::capture_pixel(&opaque, 200, 128), [255, 0, 0, 255]);
    assert_eq!(gpu::capture_pixel(&opaque, 200, 200), [255, 255, 0, 255]);
    assert_eq!(gpu::capture_pixel(&opaque, 80, 200), [0, 0, 255, 255]);
    assert_eq!(gpu::capture_pixel(&opaque, 400, 200), [0, 0, 255, 255]);
    effects.opacity = 0.5;
    let translucent = composite(&mut capture, group(effects, vec![direct(1)]));
    let [red, green, blue, alpha] = gpu::capture_pixel(&translucent, 200, 200);
    assert_eq!(alpha, 255);
    assert_eq!(red, green);
    assert!(red.abs_diff(blue) <= 1 && red > 0 && blue < 255);
}

#[test]
#[ignore = "requires a local wgpu adapter"]
fn only_isolation_starts_a_new_backdrop_for_a_nested_blend() {
    let mut capture = gpu::offscreen();
    let inner = group(
        ViewCompositingEffects {
            blend_mode: ViewBlendMode::Multiply,
            ..ViewCompositingEffects::default()
        },
        vec![direct(1)],
    );
    let outer = group(
        ViewCompositingEffects::default(),
        vec![ViewPaintNode::Group(inner)],
    );
    let connected = composite(&mut capture, outer.clone());
    let isolated = composite(&mut capture, outer.with_isolation(ViewIsolation::Isolate));
    assert_eq!(gpu::capture_pixel(&connected, 200, 128), [0, 0, 0, 255]);
    assert_eq!(gpu::capture_pixel(&isolated, 200, 128), [255, 0, 0, 255]);
}
