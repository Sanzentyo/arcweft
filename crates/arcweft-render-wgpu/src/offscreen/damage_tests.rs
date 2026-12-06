use super::*;
use crate::geometry::{
    ChoiceScroll, InteractionVisualState, PaintRectCornerRadius, PaintRectRadii,
    RenderControlFilter, RenderControlFilterList, RenderControlShadow, RenderControlVisualStyle,
    RenderImage, RenderImageFrame, RenderPreferences, RenderScene, RenderScrollIndicatorsPolicy,
    RenderScrollRegion, RenderTextInputControl, RenderViewport, SharedFramePlanContext,
};
use arcweft_id::PublicId;
use arcweft_interaction_model::presentation::{
    ImageObjectAlignment, ImageObjectFit, ImageObjectTransform,
};
use arcweft_presentation::{
    hit::HitRect,
    input::{InteractionTarget, ViewportPoint},
    semantic::SemanticRole,
    text_input::{TextByteOffset, TextInputOptions, TextInputSessionId, TextRange},
};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const FONT: &[u8] = include_bytes!("../../../../web/assets/noto-sans-jp-vf.ttf");

#[test]
#[ignore = "requires a native wgpu adapter"]
fn glass_uses_asymmetric_body_radii_and_preserves_scroll_clip_edges() {
    let mut capture =
        pollster::block_on(SharedOffscreenCapture::new(FORMAT)).expect("native GPU adapter");
    let mut planner = SharedFramePlanContext::new();
    capture.register_font_bytes(FONT.to_vec()).unwrap();
    planner.register_font_bytes(FONT.to_vec()).unwrap();
    let mut scene = scene();
    scene.text_inputs.clear();
    let bare = render_retained(&mut capture, &planner.prepare(&scene).unwrap());
    let region = "glass.scroll";
    scene.scroll_regions.push(RenderScrollRegion {
        id: region.to_owned(),
        bounds: HitRect::new(40.0, 26.0, 90.0, 51.0),
        content_width: 104.0,
        content_height: 80.0,
        min_offset_x: 0.0,
        max_offset_x: 0.0,
        min_offset_y: 0.0,
        max_offset_y: 29.0,
        offset_x: 0.0,
        offset_y: 0.0,
        overscroll_x: 0.0,
        overscroll_y: 0.0,
        axis: Default::default(),
        overflow: Default::default(),
        indicators: RenderScrollIndicatorsPolicy::Hidden,
        overscroll: Default::default(),
        auto_scroll_focus: Default::default(),
        indicator_activity_millis: None,
    });
    let mut control = glass("", 0).with_containing_scroll_region(region);
    control.style = RenderControlVisualStyle {
        fill: Some([0.0; 4]),
        radii_px: Some(PaintRectRadii {
            top_left: PaintRectCornerRadius {
                x_px: 28.0,
                y_px: 20.0,
            },
            ..PaintRectRadii::ZERO
        }),
        backdrop_filters: Some(RenderControlFilterList {
            filters: vec![
                RenderControlFilter::Brightness { factor: 1.8 },
                RenderControlFilter::Refraction { amount: 0.8 },
            ],
        }),
        ..RenderControlVisualStyle::default()
    };
    scene.text_inputs.push(control);
    let frame = planner.prepare(&scene).unwrap();
    assert_eq!(frame.control_backdrops[0].bounds.x, 40.0);
    assert_eq!(frame.control_backdrops[0].body.bounds.x, 36.0);
    let rounded = render_retained(&mut capture, &frame);
    assert_eq!(rounded, render_full(&mut capture, &frame));
    let pixel = |image: &[u8], x: usize, y: usize| {
        let index = (320 * y + x) * 4;
        <[u8; 4]>::try_from(&image[index..index + 4]).unwrap()
    };
    assert_eq!(
        pixel(&rounded, 41, 27),
        pixel(&bare, 41, 27),
        "rounded corner"
    );
    assert_ne!(
        pixel(&rounded, 126, 27),
        pixel(&bare, 126, 27),
        "square corner"
    );
    assert_eq!(
        pixel(&rounded, 39, 54),
        pixel(&bare, 39, 54),
        "outside the scroll clip"
    );
    assert_ne!(
        pixel(&rounded, 41, 54),
        pixel(&bare, 41, 54),
        "inside the straight scroll clip"
    );
}

#[test]
#[ignore = "requires a native wgpu adapter"]
fn retained_surface_matches_full_paint_for_glass_shadow_text_and_image_swap() {
    let mut retained =
        pollster::block_on(SharedOffscreenCapture::new(FORMAT)).expect("native GPU adapter");
    let mut planner = SharedFramePlanContext::new();
    retained
        .register_font_bytes(FONT.to_vec())
        .expect("text renderer font");
    planner
        .register_font_bytes(FONT.to_vec())
        .expect("planner font");
    let mut scene = scene();
    let first = planner.prepare(&scene).expect("prepare first frame");

    let initial = render_retained(&mut retained, &first);
    assert_eq!(retained.renderer.surface_render_stats().full_frames, 1);
    let initial_uploads = retained.renderer.image_upload_stats();
    assert_eq!(initial_uploads.count, 2);
    scene.visual_time_millis = 400;
    let idle = planner.prepare(&scene).expect("prepare unchanged frame");
    assert!(!retained.renderer.needs_surface_frame(&idle));
    assert_eq!(retained.renderer.image_upload_stats(), initial_uploads);
    assert_eq!(retained.renderer.surface_render_stats().full_frames, 1);

    scene.images[1].bounds.x += 14.0;
    scene.text_inputs[0] = glass("次の台詞", 2);
    let mut moved = planner.prepare(&scene).expect("prepare glass update");
    moved.set_reflection_pointer(Some(ViewportPoint::new(38.0, 27.0)));
    let incremental = render_retained(&mut retained, &moved);
    assert_ne!(
        incremental, initial,
        "the fixture really changes visible pixels"
    );
    assert_eq!(retained.renderer.image_upload_stats(), initial_uploads);
    assert_eq!(retained.renderer.surface_render_stats().partial_frames, 1);
    assert_eq!(incremental, render_full(&mut retained, &moved));

    scene.text_inputs[0] = glass("次の台詞", -13);
    let mut shadow = planner.prepare(&scene).expect("prepare shadow-only change");
    shadow.set_reflection_pointer(Some(ViewportPoint::new(38.0, 27.0)));
    let changed_shadow = render_retained(&mut retained, &shadow);
    assert_ne!(changed_shadow, incremental, "the shadow moved");
    assert_eq!(changed_shadow, render_full(&mut retained, &shadow));
    assert_eq!(retained.renderer.image_upload_stats(), initial_uploads);

    scene.images.pop();
    let removed = planner
        .prepare(&scene)
        .expect("prepare image disappearance");
    let incremental = render_retained(&mut retained, &removed);
    assert_eq!(retained.renderer.surface_render_stats().partial_frames, 3);
    assert_eq!(incremental, render_full(&mut retained, &removed));

    scene.viewport.physical_width = 400;
    scene.viewport.physical_height = 225;
    scene.viewport.scale_factor = 1.25;
    let resized = planner
        .prepare(&scene)
        .expect("prepare new physical extent");
    let incremental = render_retained(&mut retained, &resized);
    assert_eq!(retained.renderer.surface_render_stats().full_frames, 2);
    assert_eq!(incremental, render_full(&mut retained, &resized));

    scene.images.push(image(
        "image.patch-replaced",
        HitRect::new(42.5, 15.5, 36.0, 27.0),
        [64, 200, 190, 255].repeat(64),
    ));
    let replaced = planner
        .prepare(&scene)
        .expect("prepare new image at fractional DPI");
    let incremental = render_retained(&mut retained, &replaced);
    assert_eq!(retained.renderer.surface_render_stats().partial_frames, 4);
    assert_eq!(
        retained.renderer.image_upload_stats().count,
        initial_uploads.count + 1
    );
    assert_eq!(incremental, render_full(&mut retained, &replaced));
}

fn render_retained(capture: &mut SharedOffscreenCapture, frame: &PreparedFrame) -> Vec<u8> {
    assert!(capture.renderer.needs_surface_frame(frame));
    capture
        .update_surface(frame, true)
        .expect("update retained surface")
        .expect("read back retained paint")
}

fn render_full(capture: &mut SharedOffscreenCapture, frame: &PreparedFrame) -> Vec<u8> {
    capture
        .capture(frame, &CaptureRequest::whole_frame_color())
        .expect("draw complete reference")
        .attachment_rgba(CaptureAttachment::Color)
        .expect("reference color")
        .to_vec()
}

fn scene() -> RenderScene {
    let tile: Vec<u8> = (0..64)
        .flat_map(|pixel| {
            if (pixel / 8 + pixel % 8) % 2 == 0 {
                [12, 39, 86, 255]
            } else {
                [230, 128, 41, 255]
            }
        })
        .collect();
    RenderScene {
        content_avoidance_regions: Vec::new(),
        choices: Vec::new(),
        text_inputs: vec![glass("最初の台詞", 0)],
        action_buttons: Vec::new(),
        focus_groups: Vec::new(),
        focus_navigation: Vec::new(),
        images: vec![
            image(
                "image.background",
                HitRect::new(0.0, 0.0, 320.0, 180.0),
                tile,
            ),
            image(
                "image.patch",
                HitRect::new(23.0, 14.0, 35.0, 29.0),
                [216, 80, 163, 255].repeat(64),
            ),
        ],
        viewport: RenderViewport {
            logical_width: 320.0,
            logical_height: 180.0,
            physical_width: 320,
            physical_height: 180,
            scale_factor: 1.0,
        },
        visual_time_millis: 0,
        preferences: RenderPreferences::default(),
        interaction: InteractionVisualState::default(),
        choice_scroll: ChoiceScroll::default(),
        scroll_regions: Vec::new(),
    }
}

fn image(id: &str, bounds: HitRect, pixels: Vec<u8>) -> RenderImage {
    RenderImage {
        id: id.to_owned(),
        authored_id: id.to_owned(),
        bounds,
        frame: RenderImageFrame {
            index: None,
            width: 8,
            height: 8,
            rgba: pixels.into(),
        },
        containing_scroll_region: None,
        viewport_clip: None,
        placement: None,
        alignment: ImageObjectAlignment::top_left(),
        fit: ImageObjectFit::Stretch,
        transform: ImageObjectTransform::identity(),
        opacity_milli: 1000,
    }
}

fn glass(value: &str, shadow_offset: i16) -> RenderTextInputControl {
    RenderTextInputControl::new(
        InteractionTarget::new(PublicId::try_new("input.glass").unwrap()),
        TextInputSessionId(9),
        value,
        TextRange::new(TextByteOffset(0), TextByteOffset(0)),
        TextInputOptions::default(),
        SemanticRole::TextField,
        HitRect::new(36.0, 26.0, 104.0, 51.0),
    )
    .with_style(RenderControlVisualStyle {
        fill: Some([0.02, 0.04, 0.07, 0.4]),
        radius_px: Some(8.0),
        backdrop_filters: Some(RenderControlFilterList {
            filters: vec![
                RenderControlFilter::Blur { radius_px: 5.0 },
                RenderControlFilter::Refraction { amount: 0.8 },
            ],
        }),
        shadows: vec![RenderControlShadow {
            offset_x_px: f32::from(shadow_offset),
            offset_y_px: 3.0,
            blur_radius_px: 5.0,
            spread_radius_px: 2.0,
            border_radius_px: 8.0,
            color: [0, 0, 0, 150],
            kind: Default::default(),
        }],
        ..RenderControlVisualStyle::default()
    })
}
