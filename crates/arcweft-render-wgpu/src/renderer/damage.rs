//! Difference between committed paint and a candidate, expressed in physical pixels.

use crate::geometry::{PreparedFrame, PreparedViewScene, RenderImage, RenderViewport};
use crate::view_effects::inline_backdrop_sample_bounds;
use crate::view_scene::{ViewPaintNode, ViewPrimitive, ViewScene};
use arcweft_glyphon::{PreparedTextGeometry, PreparedTextId};
use arcweft_presentation::hit::HitRect;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub(super) fn covering(rect: HitRect, viewport: RenderViewport) -> Option<Self> {
        let sx = f64::from(viewport.physical_width) / f64::from(viewport.logical_width);
        let sy = f64::from(viewport.physical_height) / f64::from(viewport.logical_height);
        // One extra pixel covers raster rounding, linear filtering and edge AA.
        let left = edge(
            f64::from(rect.x) * sx - 1.0,
            viewport.physical_width,
            f64::floor,
        );
        let top = edge(
            f64::from(rect.y) * sy - 1.0,
            viewport.physical_height,
            f64::floor,
        );
        let right = edge(
            (f64::from(rect.x) + f64::from(rect.width)) * sx + 1.0,
            viewport.physical_width,
            f64::ceil,
        );
        let bottom = edge(
            (f64::from(rect.y) + f64::from(rect.height)) * sy + 1.0,
            viewport.physical_height,
            f64::ceil,
        );
        let width = right.saturating_sub(left);
        let height = bottom.saturating_sub(top);
        (width != 0 && height != 0).then_some(Self {
            x: left,
            y: top,
            width,
            height,
        })
    }

    pub(super) fn origin(self) -> wgpu::Origin3d {
        wgpu::Origin3d {
            x: self.x,
            y: self.y,
            z: 0,
        }
    }

    pub(super) fn extent(self) -> wgpu::Extent3d {
        wgpu::Extent3d {
            width: self.width,
            height: self.height,
            depth_or_array_layers: 1,
        }
    }

    pub(super) fn intersects(self, other: Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rounded edge is clamped to a u32 viewport extent"
)]
fn edge(value: f64, size: u32, round: fn(f64) -> f64) -> u32 {
    round(value).clamp(0.0, f64::from(size)) as u32
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SurfaceDamage {
    Full,
    Region {
        output: PixelRect,
        source: PixelRect,
    },
}

impl SurfaceDamage {
    pub(super) fn between(previous: &PreparedFrame, next: &PreparedFrame) -> Self {
        if previous.viewport != next.viewport || previous.preferences != next.preferences {
            return Self::Full;
        }

        let mut bounds = Bounds::default();
        changed(&previous.rectangles, &next.rectangles, |item| {
            bounds.add(item.bounds)
        });
        changed_by(
            &previous.images,
            &next.images,
            RenderImage::same_paint_as,
            |item| bounds.add_image(item),
        );
        changed(&previous.control_paints, &next.control_paints, |item| {
            bounds.add(item.bounds)
        });
        let order_changed = previous.control_paints != next.control_paints;
        changed_by(
            &previous.control_filters,
            &next.control_filters,
            |a, b| !order_changed && a == b,
            |item| {
                bounds.add(item.bounds.outset(item.filters.visual_outset_px()));
            },
        );
        changed_by(
            &previous.control_shadows,
            &next.control_shadows,
            |a, b| !order_changed && a == b,
            |item| {
                for pass in item.plan.passes() {
                    bounds.add(pass.body_rect.outset(item.plan.visual_outset_px()));
                    bounds.add(pass.shadow_rect.outset(item.plan.visual_outset_px()));
                }
            },
        );
        if (previous.text != next.text || previous.view_scenes() != next.view_scenes())
            && !bounds.add_view_and_text_changes(previous, next)
        {
            return Self::Full;
        }

        let backdrops = || {
            previous
                .control_backdrops
                .iter()
                .chain(&next.control_backdrops)
        };
        let pixels_per_unit = next.viewport.physical_pixels_per_logical_unit();
        let Some(footprints) = backdrops()
            .map(|backdrop| {
                inline_backdrop_sample_bounds(
                    backdrop.bounds,
                    backdrop.body.bounds,
                    &backdrop.filters,
                    pixels_per_unit,
                    next.viewport.physical_scale_factor_f32(),
                )
            })
            .collect::<Option<Vec<_>>>()
        else {
            return Self::Full;
        };
        let original = bounds.pixel_rect(next.viewport);
        let glass_changed = previous.control_backdrops != next.control_backdrops
            || previous.reflection_pointer != next.reflection_pointer
            || order_changed
            || footprints.iter().any(|rect| {
                original
                    .zip(PixelRect::covering(*rect, next.viewport))
                    .is_some_and(|(dirty, glass)| dirty.intersects(glass))
            });
        // If glass depends on the changed paint, stage the old and new
        // glass outputs and their inputs together. A later glass control may
        // sample an earlier control's already-filtered output.
        if glass_changed {
            for backdrop in backdrops() {
                bounds.add(backdrop.bounds);
            }
        }
        let Some(output) = bounds.pixel_rect(next.viewport) else {
            return Self::Full;
        };
        if glass_changed {
            for rect in footprints {
                bounds.add(rect);
            }
        }
        let Some(source) = bounds.pixel_rect(next.viewport) else {
            return Self::Full;
        };
        if output.width == next.viewport.physical_width
            && output.height == next.viewport.physical_height
        {
            return Self::Full;
        }
        Self::Region { output, source }
    }
}

fn changed<T: PartialEq>(previous: &[T], next: &[T], mut record: impl FnMut(&T)) {
    changed_by(previous, next, PartialEq::eq, &mut record);
}

fn changed_by<T>(
    previous: &[T],
    next: &[T],
    same: impl Fn(&T, &T) -> bool,
    mut record: impl FnMut(&T),
) {
    for index in 0..previous.len().max(next.len()) {
        let before = previous.get(index);
        let after = next.get(index);
        if !before.zip(after).is_some_and(|(a, b)| same(a, b)) {
            before.into_iter().chain(after).for_each(&mut record);
        }
    }
}

#[derive(Default)]
struct Bounds {
    rect: Option<HitRect>,
    invalid: bool,
}

pub(super) fn image_paint_bounds(image: &RenderImage) -> Option<HitRect> {
    let rect = image.visible_bounds()?;
    let corners = [
        image.transform_point(rect.x, rect.y),
        image.transform_point(rect.x + rect.width, rect.y),
        image.transform_point(rect.x, rect.y + rect.height),
        image.transform_point(rect.x + rect.width, rect.y + rect.height),
    ];
    let limits = |axis| {
        corners.iter().map(|point| point[axis]).fold(
            [f32::INFINITY, f32::NEG_INFINITY],
            |[low, high], value: f32| [low.min(value), high.max(value)],
        )
    };
    let [left, right] = limits(0);
    let [top, bottom] = limits(1);
    Some(HitRect::new(left, top, right - left, bottom - top))
}

impl Bounds {
    fn pixel_rect(&self, viewport: RenderViewport) -> Option<PixelRect> {
        if self.invalid {
            return None;
        }
        PixelRect::covering(self.rect?, viewport)
    }

    fn add(&mut self, rect: HitRect) {
        let right = rect.x + rect.width;
        let bottom = rect.y + rect.height;
        if ![rect.x, rect.y, right, bottom]
            .into_iter()
            .all(f32::is_finite)
        {
            self.invalid = true;
            return;
        }
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        self.rect = Some(self.rect.map_or(rect, |prior| {
            let x = prior.x.min(rect.x);
            let y = prior.y.min(rect.y);
            HitRect::new(
                x,
                y,
                (prior.x + prior.width).max(right) - x,
                (prior.y + prior.height).max(bottom) - y,
            )
        }));
    }

    fn add_image(&mut self, image: &RenderImage) {
        if let Some(rect) = image_paint_bounds(image) {
            self.add(rect);
        }
    }

    fn add_view_and_text_changes(
        &mut self,
        previous: &PreparedFrame,
        next: &PreparedFrame,
    ) -> bool {
        let Ok(before) = previous.prepared_text_geometries() else {
            return false;
        };
        let Ok(after) = next.prepared_text_geometries() else {
            return false;
        };
        for (frame, other, geometry) in [(previous, next, &before), (next, previous, &after)] {
            for (index, view) in frame.view_scenes().iter().enumerate() {
                let text_changed = view
                    .scene
                    .prepared_text_ids()
                    .any(|id| frame.text.get(id) != other.text.get(id));
                if other.view_scenes().get(index) != Some(view) || text_changed {
                    self.add_view(frame, view, geometry);
                }
            }
            for (id, item) in frame.text.iter() {
                if other.text.get(id) == Some(item) {
                    continue;
                }
                if !item.paint.offscreen_passes.is_empty() || !item.paint.post_processes.is_empty()
                {
                    return false;
                }
                self.add_text(frame, id, geometry);
            }
        }
        true
    }

    fn add_view(
        &mut self,
        frame: &PreparedFrame,
        view: &PreparedViewScene,
        geometry: &BTreeMap<PreparedTextId, PreparedTextGeometry>,
    ) {
        for node in view.scene.paint_nodes() {
            self.add_node(&view.scene, node);
        }
        for id in view.scene.prepared_text_ids() {
            self.add_text(frame, id, geometry);
        }
    }

    fn add_node(&mut self, scene: &ViewScene, node: &ViewPaintNode) {
        match node {
            ViewPaintNode::Group(group) => {
                self.add(group.visual_bounds());
                for child in &group.children {
                    self.add_node(scene, child);
                }
            }
            ViewPaintNode::Direct(context) => {
                let range = context.primitive_range;
                let Some(primitives) = scene
                    .primitives()
                    .get(range.start as usize..range.end as usize)
                else {
                    self.invalid = true;
                    return;
                };
                let a = context.transform;
                for primitive in primitives {
                    let rect = match primitive {
                        ViewPrimitive::SolidRect(shape) => shape.bounds,
                        ViewPrimitive::RoundedRect(shape) => shape.bounds,
                        ViewPrimitive::Border(shape) => shape.bounds.outset(shape.width),
                        ViewPrimitive::LinearGradient(shape) => shape.bounds,
                        ViewPrimitive::Image(shape) => shape.bounds,
                        ViewPrimitive::Text(_) => continue,
                    };
                    let [x, y] = [rect.x, rect.y];
                    let points = [
                        [x, y],
                        [x + rect.width, y],
                        [x, y + rect.height],
                        [x + rect.width, y + rect.height],
                    ];
                    for [x, y] in points {
                        self.add(HitRect::new(
                            a.m11 * x + a.m21 * y + a.tx - 1.0,
                            a.m12 * x + a.m22 * y + a.ty - 1.0,
                            2.0,
                            2.0,
                        ));
                    }
                }
            }
        }
    }

    fn add_text(
        &mut self,
        frame: &PreparedFrame,
        id: PreparedTextId,
        geometry: &BTreeMap<PreparedTextId, PreparedTextGeometry>,
    ) {
        let Some(item) = frame.text.get(id) else {
            self.invalid = true;
            return;
        };
        if !item.paint.offscreen_passes.is_empty() || !item.paint.post_processes.is_empty() {
            self.invalid = true;
            return;
        }
        let input = &item.interaction;
        for rect in geometry
            .get(&id)
            .and_then(PreparedTextGeometry::bounds)
            .into_iter()
            .chain(input.selection_rects.iter().copied())
            .chain(input.caret.map(|caret| caret.bounds))
            .chain(input.composition_underlines.iter().map(|line| line.bounds))
        {
            self.add(HitRect::new(rect.x, rect.y, rect.width, rect.height).outset(2.0));
        }
    }
}
