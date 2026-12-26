//! Ordered effects for a group in its parent's logical coordinate space.

use super::{
    ShaderPassInputs, ViewCompositor, ViewCompositorError, ViewCompositorRenderState,
    ViewCompositorTarget, ViewOffscreenTarget, clear_target, extent3d,
};
use crate::view_blend::{GroupBackdrop, ViewBlendPassPlan};
use crate::view_box_shadow::ViewBoxShadowPassPlan;
use crate::view_clip_path::ViewClipGeometryPlan;
use crate::view_compositor_uniform::ViewCompositorUniform;
use crate::view_effects::ViewFilterPassPlan;
use crate::view_mask::{ViewMaskChainPlan, ViewMaskChannel};
use crate::view_scene::{ViewBoxShadowKind, ViewCompositingGroup};

impl ViewCompositor {
    pub(super) fn render_group(
        &mut self,
        state: &mut ViewCompositorRenderState<'_>,
        group: &ViewCompositingGroup,
        parent_target: ViewCompositorTarget<'_>,
    ) -> Result<(), ViewCompositorError> {
        if !group.requires_offscreen_surface() {
            for child in &group.children {
                self.render_node(state, child, parent_target)?;
            }
            return Ok(());
        }

        // A group keeps the parent target's coordinate space. This makes
        // transforms, text glyph positions, clips, and fullscreen shader
        // passes agree without stretching a bounds-sized texture over the
        // parent during composition. Pooling keeps this root-sized allocation
        // bounded and reusable.
        let group_extent = parent_target.extent;
        let mut group_target = self.pool.acquire(
            state.device,
            self.format,
            group_extent,
            "arcweft-view-compositing-group",
        );
        state.stats.offscreen_targets = state.stats.offscreen_targets.saturating_add(1);
        clear_target(state.encoder, &group_target.view);

        let box_shadow_plan =
            ViewBoxShadowPassPlan::from_shadows(&group.effects.box_shadows, group.bounds)?;
        self.render_box_shadows(
            state,
            &group_target,
            &box_shadow_plan,
            ViewBoxShadowKind::Outer,
            parent_target.origin_logical,
            parent_target.logical_extent,
        );

        for child in &group.children {
            self.render_node(
                state,
                child,
                group_target.as_target(parent_target.origin_logical, parent_target.logical_extent),
            )?;
        }

        self.render_box_shadows(
            state,
            &group_target,
            &box_shadow_plan,
            ViewBoxShadowKind::Inset,
            parent_target.origin_logical,
            parent_target.logical_extent,
        );

        group_target = self.apply_filter_plan(
            state,
            group_target,
            &ViewFilterPassPlan::from_filter_list_fixed_extent(
                &group.effects.filters,
                group_extent,
                state.device_pixel_ratio,
            )
            .within(
                group.bounds,
                parent_target.origin_logical,
                parent_target.logical_extent,
            ),
        )?;
        group_target = self.apply_backdrop(state, group_target, group, parent_target)?;
        group_target = self.apply_clip_plan(
            state,
            group_target,
            group,
            parent_target.origin_logical,
            parent_target.logical_extent,
        )?;
        group_target = self.apply_mask_plan(state, group_target, group, parent_target)?;
        self.run_shader_pass(
            state.device,
            state.encoder,
            &ShaderPassInputs {
                source: &group_target.view,
                backdrop: None,
                mask: None,
                output: parent_target.view,
                uniform: ViewCompositorUniform::composite(group.effects.opacity),
                load: wgpu::LoadOp::Load,
                blend_over_existing: true,
            },
        );
        state.stats.shader_passes = state.stats.shader_passes.saturating_add(1);

        self.pool.release(group_target);
        Ok(())
    }

    fn apply_backdrop(
        &mut self,
        state: &mut ViewCompositorRenderState<'_>,
        source: ViewOffscreenTarget,
        group: &ViewCompositingGroup,
        parent_target: ViewCompositorTarget<'_>,
    ) -> Result<ViewOffscreenTarget, ViewCompositorError> {
        let blend = ViewBlendPassPlan::from_mode(group.effects.blend_mode).ok_or(
            ViewCompositorError::UnsupportedBlendMode(group.effects.blend_mode),
        )?;
        let filters = ViewFilterPassPlan::from_filter_list_fixed_extent(
            &group.effects.backdrop_filters,
            parent_target.extent,
            state.device_pixel_ratio,
        )
        .within(
            group.bounds,
            parent_target.origin_logical,
            parent_target.logical_extent,
        );
        let backdrop = blend.backdrop(&filters);
        let filtered = match backdrop {
            GroupBackdrop::None => return Ok(source),
            GroupBackdrop::Parent => None,
            GroupBackdrop::Filtered => {
                let backdrop = self.pool.acquire(
                    state.device,
                    self.format,
                    parent_target.extent,
                    "arcweft-view-backdrop-copy",
                );
                state.stats.offscreen_targets = state.stats.offscreen_targets.saturating_add(1);
                state.encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: parent_target.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &backdrop.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    extent3d(parent_target.extent),
                );
                state.stats.backdrop_copies = state.stats.backdrop_copies.saturating_add(1);
                Some(self.apply_filter_plan(state, backdrop, &filters)?)
            }
        };
        // Reading the parent directly is safe here. The color attachment belongs
        // to this group, and the parent remains unchanged until the final pass.
        let output = self.pool.acquire(
            state.device,
            self.format,
            source.extent,
            "arcweft-view-blend",
        );
        self.run_shader_pass(
            state.device,
            state.encoder,
            &ShaderPassInputs {
                source: &source.view,
                backdrop: Some(
                    filtered
                        .as_ref()
                        .map_or(parent_target.view, |target| &target.view),
                ),
                mask: None,
                output: &output.view,
                uniform: ViewCompositorUniform::group_blend(
                    blend.shader_mode,
                    filtered.as_ref().map(|_| filters.region_uv()),
                ),
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                blend_over_existing: false,
            },
        );
        state.stats.shader_passes = state.stats.shader_passes.saturating_add(1);
        state.stats.offscreen_targets = state.stats.offscreen_targets.saturating_add(1);
        self.pool.release(source);
        if let Some(target) = filtered {
            self.pool.release(target);
        }
        Ok(output)
    }

    fn render_box_shadows(
        &mut self,
        state: &mut ViewCompositorRenderState<'_>,
        target: &ViewOffscreenTarget,
        plan: &ViewBoxShadowPassPlan,
        kind: ViewBoxShadowKind,
        origin_logical: [f32; 2],
        logical_extent: [f32; 2],
    ) {
        let target = target.as_target(origin_logical, logical_extent);
        for pass in plan.passes_for_kind(kind) {
            self.run_shader_pass(
                state.device,
                state.encoder,
                &ShaderPassInputs {
                    source: &self.defaults.transparent.view,
                    backdrop: None,
                    mask: None,
                    output: target.view,
                    uniform: ViewCompositorUniform::box_shadow(
                        pass,
                        target.origin_logical,
                        target.logical_extent,
                    ),
                    load: wgpu::LoadOp::Load,
                    blend_over_existing: true,
                },
            );
            state.stats.shader_passes = state.stats.shader_passes.saturating_add(1);
            state.stats.box_shadow_passes = state.stats.box_shadow_passes.saturating_add(1);
        }
    }

    fn apply_filter_plan(
        &mut self,
        state: &mut ViewCompositorRenderState<'_>,
        source: ViewOffscreenTarget,
        plan: &ViewFilterPassPlan,
    ) -> Result<ViewOffscreenTarget, ViewCompositorError> {
        self.apply_filter_plan_to_target(
            state.device,
            state.encoder,
            &mut state.stats,
            source,
            plan,
            None,
        )
    }

    fn apply_clip_plan(
        &mut self,
        state: &mut ViewCompositorRenderState<'_>,
        source: ViewOffscreenTarget,
        group: &ViewCompositingGroup,
        origin_logical: [f32; 2],
        logical_extent: [f32; 2],
    ) -> Result<ViewOffscreenTarget, ViewCompositorError> {
        let plan =
            ViewClipGeometryPlan::from_clip_path(group.effects.clip_path.as_deref(), group.bounds)?;
        if !plan.requires_geometry_pass() {
            return Ok(source);
        }
        let output = self.pool.acquire(
            state.device,
            self.format,
            source.extent,
            "arcweft-view-clip-pass",
        );
        self.run_shader_pass(
            state.device,
            state.encoder,
            &ShaderPassInputs {
                source: &source.view,
                backdrop: None,
                mask: None,
                output: &output.view,
                uniform: ViewCompositorUniform::clip(&plan, logical_extent, origin_logical),
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                blend_over_existing: false,
            },
        );
        state.stats.shader_passes = state.stats.shader_passes.saturating_add(1);
        state.stats.clip_passes = state.stats.clip_passes.saturating_add(1);
        state.stats.offscreen_targets = state.stats.offscreen_targets.saturating_add(1);
        self.pool.release(source);
        Ok(output)
    }

    fn apply_mask_plan(
        &mut self,
        state: &mut ViewCompositorRenderState<'_>,
        mut source: ViewOffscreenTarget,
        group: &ViewCompositingGroup,
        target: ViewCompositorTarget<'_>,
    ) -> Result<ViewOffscreenTarget, ViewCompositorError> {
        let mask_plan = ViewMaskChainPlan::from_masks(&group.effects.masks, ViewMaskChannel::Alpha);
        for pass in mask_plan.passes() {
            let output = self.pool.acquire(
                state.device,
                self.format,
                source.extent,
                "arcweft-view-mask-pass",
            );
            let (mask_view, channel, intrinsic) = if pass.requires_external_texture() {
                let image = &group.effects.masks[pass.mask_index].image;
                let mask = state
                    .mask_textures
                    .texture_for(image)
                    .ok_or_else(|| ViewCompositorError::MissingMaskTexture(image.clone()))?;
                (Some(mask.view), mask.channel, Some(mask.extent))
            } else {
                (None, pass.channel, None)
            };
            let sampling = pass.sampling_plan(group.bounds, intrinsic)?;
            let gradient = pass.gradient_plan(sampling.tile_size_px)?;
            let uniform = ViewCompositorUniform::mask(
                channel,
                sampling,
                gradient.as_ref(),
                target.logical_extent,
                target.origin_logical,
            );
            self.run_shader_pass(
                state.device,
                state.encoder,
                &ShaderPassInputs {
                    source: &source.view,
                    backdrop: None,
                    mask: mask_view,
                    output: &output.view,
                    uniform,
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    blend_over_existing: false,
                },
            );
            state.stats.shader_passes = state.stats.shader_passes.saturating_add(1);
            state.stats.offscreen_targets = state.stats.offscreen_targets.saturating_add(1);
            self.pool.release(source);
            source = output;
        }
        Ok(source)
    }
}
