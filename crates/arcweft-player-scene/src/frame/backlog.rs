//! The shared player-owned dialogue history screen.

use super::{PlayerFrameError, PlayerFrameRequest, view_text::plain_document};
use crate::input::InputController;
use crate::input::backlog::{BacklogCommand, PAGE_LIMIT, SCROLL_REGION};
use arcweft_id::PublicId;
use arcweft_presentation::hit::HitRect;
use arcweft_render_text::{
    ResolvedTextDocument, ResolvedTextRuby, ResolvedTextRun, ResolvedTextRunSource,
    ResolvedTextStyle, TextColor, TextDocumentRevision, TextFontFamily, TextWeight,
};
use arcweft_render_wgpu::geometry::{
    ChoiceScroll, FramePlanError, PreparedFrame, PreparedTextDocumentRequest, PreparedTextOwner,
    PreparedViewScene, RenderActionButton, RenderActionButtonAction, RenderControlFocusRingStyle,
    RenderControlVisualStyle, RenderScene, RenderScrollIndicatorsPolicy, RenderScrollOverflow,
    RenderScrollRegion, RenderViewport, SharedFramePlanContext,
};
use arcweft_render_wgpu::view_scene::{
    ViewAffine2D, ViewColorRgba8, ViewCornerRadii, ViewPaintNode, ViewPrimitive,
    ViewPrimitiveRange, ViewRoundedRect, ViewScene, ViewSceneContext, ViewTextPrimitive,
};
use arcweft_runtime_driver::dialogue::DialogueBacklogRow;
use arcweft_text_layout::{LayoutPoint, LayoutRect, LayoutSize};
use arcweft_text_model::{PreparedTextContext, PreparedTextOwnerKind, RichTextPresentation};

pub(super) fn launcher(input: &InputController, scene: &RenderScene) -> RenderActionButton {
    let width = 139.0_f32.min(scene.viewport.logical_width);
    let bounds = HitRect::new(
        (scene.viewport.logical_width - width - 18.0).max(0.0),
        14.0,
        width,
        43.0_f32.min(scene.viewport.logical_height),
    );
    button(input, BacklogCommand::Open, "Backlog", bounds, true)
}

pub(super) fn prepare(
    shared: &mut SharedFramePlanContext,
    input: &InputController,
    request: PlayerFrameRequest<'_>,
) -> Result<(RenderScene, PreparedFrame), PlayerFrameError> {
    let viewport = request.viewport;
    let margin = (viewport.logical_width * 0.065).min(viewport.logical_height * 0.10);
    let width = (viewport.logical_width - margin * 2.0).min(900.0).max(1.0);
    let height = (viewport.logical_height - margin * 2.0).max(1.0);
    let panel = HitRect::new(
        (viewport.logical_width - width) * 0.5,
        margin,
        width,
        height,
    );
    let padding = (width * 0.045).clamp(6.0, 32.0);
    let band = (height * 0.15).min(75.0);
    let body = HitRect::new(
        panel.x + padding,
        panel.y + band + 12.0,
        (width - padding * 2.0 - 12.0).max(1.0),
        (height - band * 2.0 - 24.0).max(1.0),
    );
    let page = request
        .presentation
        .dialogue
        .backlog_page(input.backlog_before(), PAGE_LIMIT);
    let body_style = text_style(22_000, 32_000, false)?;
    let speaker_style =
        text_style(17_000, 25_000, true)?.with_color(TextColor::rgba(178, 189, 247, 255));
    let mut documents = Vec::new();
    let mut content_height = 0.0;
    if page.rows.is_empty() {
        let document = plain_document("No dialogue has been shown yet.", body_style.clone())?;
        documents.push(("empty".to_owned(), content_height, document));
    }
    for row in &page.rows {
        let id = row.occurrence.get();
        if !row.speaker.is_empty() {
            let speaker = plain_document(row.speaker, speaker_style.clone())?;
            let height = measure(shared, &speaker, body.width, viewport)?;
            documents.push((format!("occurrence_{id}_speaker"), content_height, speaker));
            content_height += height + 4.0;
        }
        let document = row_document(row, &body_style)?;
        let height = measure(shared, &document, body.width, viewport)?;
        documents.push((format!("occurrence_{id}_body"), content_height, document));
        content_height += height + 24.0;
    }
    let max_offset = (content_height - body.height).max(0.0);
    let offset = input.scroll_offset_y(SCROLL_REGION).clamp(0.0, max_offset);
    let button_width = (width / 3.5).min(140.0);
    let button_height = (band - 10.0).clamp(20.0, 48.0);
    let button_y = panel.y + height - button_height - 12.0;
    let scene = RenderScene {
        content_avoidance_regions: Vec::new(),
        choices: Vec::new(),
        text_inputs: Vec::new(),
        action_buttons: vec![
            button(
                input,
                BacklogCommand::Older,
                "Earlier",
                HitRect::new(body.x, button_y, button_width, button_height),
                page.has_older,
            ),
            button(
                input,
                BacklogCommand::Newer,
                "Later",
                HitRect::new(
                    body.x + button_width + 10.0,
                    button_y,
                    button_width,
                    button_height,
                ),
                input.backlog_has_newer(),
            ),
            button(
                input,
                BacklogCommand::Close,
                "Close",
                HitRect::new(
                    panel.x + width - padding - button_width,
                    button_y,
                    button_width,
                    button_height,
                ),
                true,
            ),
        ],
        focus_groups: Vec::new(),
        focus_navigation: Vec::new(),
        images: Vec::new(),
        viewport,
        visual_time_millis: request.time.visual_millis(),
        preferences: request.preferences,
        interaction: input.visual_state(),
        choice_scroll: ChoiceScroll::default(),
        scroll_regions: vec![RenderScrollRegion {
            id: SCROLL_REGION.to_owned(),
            bounds: HitRect::new(body.x, body.y, body.width + 12.0, body.height),
            content_width: body.width,
            content_height,
            min_offset_x: 0.0,
            max_offset_x: 0.0,
            min_offset_y: 0.0,
            max_offset_y: max_offset,
            offset_x: 0.0,
            offset_y: offset,
            overscroll_x: 0.0,
            overscroll_y: 0.0,
            axis: Default::default(),
            overflow: RenderScrollOverflow::Auto,
            indicators: RenderScrollIndicatorsPolicy::Visible,
            overscroll: Default::default(),
            auto_scroll_focus: Default::default(),
            indicator_activity_millis: None,
        }],
    };
    let mut frame = shared.prepare(&scene)?;
    let mut view = ViewScene::new(viewport.logical_width, viewport.logical_height);
    view.push_primitive(ViewPrimitive::RoundedRect(ViewRoundedRect {
        bounds: HitRect::new(0.0, 0.0, viewport.logical_width, viewport.logical_height),
        radii: ViewCornerRadii::uniform(0.0),
        color: ViewColorRgba8 {
            red: 4,
            green: 5,
            blue: 12,
            alpha: 255,
        },
    }));
    view.push_primitive(ViewPrimitive::RoundedRect(ViewRoundedRect {
        bounds: panel,
        radii: ViewCornerRadii::uniform(24.0),
        color: ViewColorRgba8 {
            red: 12,
            green: 16,
            blue: 32,
            alpha: 255,
        },
    }));
    let title_size = if width < 400.0 { 23_000 } else { 31_000 };
    let title = plain_document(
        "Dialogue backlog",
        text_style(title_size, title_size + 11_000, true)?,
    )?;
    push_text(
        shared,
        &mut frame,
        &mut view,
        &title,
        "title",
        HitRect::new(body.x, panel.y + 10.0, body.width, band.max(42.0)),
        panel.y + 10.0,
    )?;
    for (name, top, document) in documents {
        let y = (body.y + top) - offset;
        if y < body.y + body.height {
            push_text(shared, &mut frame, &mut view, &document, &name, body, y)?;
        }
    }
    let end =
        u32::try_from(view.primitives().len()).expect("one bounded page of backlog primitives");
    view.push_paint_node(ViewPaintNode::Direct(ViewSceneContext {
        transform: ViewAffine2D::IDENTITY,
        opacity: 1.0,
        clip: None,
        primitive_range: ViewPrimitiveRange { start: 0, end },
    }));
    frame.push_view_scene(PreparedViewScene::new(view));
    Ok((scene, frame))
}

fn row_document<'a>(
    row: &'a DialogueBacklogRow<'_>,
    style: &ResolvedTextStyle,
) -> Result<ResolvedTextDocument<'a>, FramePlanError> {
    let runs = row
        .runs()
        .map(|range| {
            ResolvedTextRun::new(
                range,
                range,
                style.clone(),
                RichTextPresentation::default(),
                ResolvedTextRunSource::Plain,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let ruby = row
        .ruby()
        .map(|annotation| {
            ResolvedTextRuby::new(
                annotation.owner_node,
                annotation.body_nodes,
                annotation.base_runs,
                annotation.base_range,
                annotation.base_range,
                annotation.text,
                style.clone(),
                RichTextPresentation::default(),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ResolvedTextDocument::new(
        row.text(),
        0,
        runs,
        ruby,
        TextDocumentRevision::new(row.occurrence.get()),
    )?)
}

fn text_size(document: &ResolvedTextDocument<'_>, width: f32) -> LayoutSize {
    LayoutSize::new(width, document.text().len().max(1) as f32 * 64.0)
}

fn measure(
    shared: &mut SharedFramePlanContext,
    document: &ResolvedTextDocument<'_>,
    width: f32,
    viewport: RenderViewport,
) -> Result<f32, FramePlanError> {
    let request =
        PreparedTextDocumentRequest::new(LayoutPoint::default(), text_size(document, width));
    Ok(shared
        .prepare_text_document(document, &request, viewport)?
        .layout
        .bounds
        .map_or(32.0, LayoutRect::bottom))
}

fn button(
    input: &InputController,
    command: BacklogCommand,
    label: &str,
    bounds: HitRect,
    enabled: bool,
) -> RenderActionButton {
    let target = command.target();
    let visual = input.visual_state();
    let focused = visual.focused.as_ref() == Some(&target);
    let hovered = visual.hovered.as_ref() == Some(&target);
    let fill = if enabled && (focused || hovered) {
        [0.08, 0.11, 0.26, 1.0]
    } else {
        [0.025, 0.037, 0.090, 1.0]
    };
    let font_size = (bounds.width / 6.5).clamp(12.0, 22.0);
    RenderActionButton {
        target,
        dialogue_mount: None,
        label: label.to_owned(),
        enabled,
        containing_scroll_region: None,
        bounds,
        viewport_clip: None,
        style: RenderControlVisualStyle {
            fill: Some(fill),
            text: Some(if enabled {
                [241, 244, 255, 255]
            } else {
                [153, 158, 183, 255]
            }),
            font_size_px: Some(font_size),
            line_height_px: Some(font_size + 4.0),
            radius_px: Some(10.0),
            focus_ring: focused.then_some(RenderControlFocusRingStyle {
                color: [0.67, 0.74, 1.0, 1.0],
                width_px: 2.0,
                offset_px: 2.0,
            }),
            ..Default::default()
        },
        action: RenderActionButtonAction::ActionInvoke {
            action: command.public_id(),
            payload: None,
        },
    }
}

fn text_style(
    size: u32,
    line_height: u32,
    heading: bool,
) -> Result<ResolvedTextStyle, FramePlanError> {
    Ok(
        ResolvedTextStyle::new(vec![TextFontFamily::SansSerif], size, line_height)?
            .with_weight(if heading {
                TextWeight::Bold
            } else {
                TextWeight::Normal
            })
            .with_color(TextColor::rgba(242, 244, 255, 255)),
    )
}

fn push_text(
    shared: &mut SharedFramePlanContext,
    frame: &mut PreparedFrame,
    view: &mut ViewScene,
    document: &ResolvedTextDocument<'_>,
    name: &str,
    bounds: HitRect,
    y: f32,
) -> Result<(), FramePlanError> {
    let mut request = PreparedTextDocumentRequest::new(
        LayoutPoint::new(bounds.x, y),
        text_size(document, bounds.width),
    );
    request.clip = Some(LayoutRect::new(
        bounds.x,
        bounds.y,
        bounds.width,
        bounds.height,
    ));
    let text = shared.push_prepared_text_document(frame, document, &request)?;
    let context = PreparedTextContext::document(document.source_origin(), document.text().len())?;
    frame.push_prepared_text_owner(PreparedTextOwner::new(
        text,
        PublicId::try_new_engine_owned(format!("std.player.dialogue_backlog.{name}"))
            .expect("standard backlog text identity"),
        PreparedTextOwnerKind::Control,
        context,
        bounds,
    ))?;
    view.push_primitive(ViewPrimitive::Text(ViewTextPrimitive { text }));
    Ok(())
}
