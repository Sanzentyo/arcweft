use std::collections::BTreeMap;

use arcweft_character::{id::CharacterPartId, manifest::CharacterRect};
use arcweft_image::{DecodedImageFrame, ImageDimensions};
use arcweft_interaction_model::presentation::{
    ImageObjectAlignment, ImageObjectFit, ImageObjectTransform,
};
use arcweft_presentation::hit::HitRect;
use arcweft_render_wgpu::geometry::{RenderImage, RenderImageFrame, RenderViewport};
use arcweft_runtime_driver::line_stage::BundleLineStageActor;
use num_traits::ToPrimitive;

use super::{BundleCharacterCatalog, BundleCharacterCatalogError, PreparedCharacterStageFrame};

#[derive(Clone, Copy)]
struct StageLayer<'a> {
    rect: CharacterRect,
    image: &'a DecodedImageFrame,
    opacity_milli: u16,
}

impl BundleCharacterCatalog {
    pub(crate) fn append_stage_images(
        &self,
        actor: &BundleLineStageActor,
        elapsed_millis: u64,
        viewport: RenderViewport,
        images: &mut Vec<RenderImage>,
    ) -> Result<(), BundleCharacterCatalogError> {
        let current = self.prepare(actor.character(), Some(actor.look()))?;
        let incoming = actor
            .transition()
            .map(|transition| {
                self.prepare(actor.character(), Some(transition.target()))
                    .map(|look| (look, transition.progress_milli()))
            })
            .transpose()?;
        let mut layers = BTreeMap::<(i32, &CharacterPartId), [Option<StageLayer<'_>>; 2]>::new();
        collect_layers(&current, elapsed_millis, 0, &mut layers)?;
        if let Some((incoming, _)) = &incoming {
            collect_layers(incoming, elapsed_millis, 1, &mut layers)?;
        }
        let progress = incoming.as_ref().map_or(0, |(_, progress)| *progress);
        let anchor = current.render_spec().anchor();
        let token = actor.token();
        let activation = token.activation();
        let root = format!(
            "character.stage.{}.{}.{}.{}.{}.{}",
            actor.generation().get(),
            activation.owner_fiber().get(),
            activation.content().get().get(),
            activation.occurrence(),
            token.site().get(),
            token.issuance()
        );
        for ((_, part), [old, new]) in layers {
            for (index, (rect, frame, opacity_milli)) in
                part_frames(old, new, progress)?.into_iter().enumerate()
            {
                let x = (i64::from(rect.x()) - i64::from(anchor.x()))
                    .to_f32()
                    .ok_or(BundleCharacterCatalogError::TransitionExtent)?;
                let y = (i64::from(rect.y()) - i64::from(anchor.y()))
                    .to_f32()
                    .ok_or(BundleCharacterCatalogError::TransitionExtent)?;
                let width = rect
                    .width()
                    .to_f32()
                    .ok_or(BundleCharacterCatalogError::TransitionExtent)?;
                let height = rect
                    .height()
                    .to_f32()
                    .ok_or(BundleCharacterCatalogError::TransitionExtent)?;
                images.push(RenderImage {
                    id: format!("{root}.{}.{index}", part.as_str()),
                    authored_id: format!("{}.{}", actor.character(), part.as_str()),
                    frame,
                    bounds: HitRect::new(
                        viewport.logical_width * 0.5 + x,
                        viewport.logical_height + y,
                        width,
                        height,
                    ),
                    containing_scroll_region: None,
                    viewport_clip: None,
                    placement: None,
                    fit: ImageObjectFit::Stretch,
                    alignment: ImageObjectAlignment::top_left(),
                    transform: ImageObjectTransform::identity(),
                    opacity_milli,
                });
            }
        }
        Ok(())
    }
}

fn collect_layers<'a>(
    stage: &'a PreparedCharacterStageFrame,
    elapsed_millis: u64,
    bank: usize,
    layers: &mut BTreeMap<(i32, &'a CharacterPartId), [Option<StageLayer<'a>>; 2]>,
) -> Result<(), BundleCharacterCatalogError> {
    for (index, layer) in stage.view().layers().iter().enumerate() {
        let resolved = stage.view().resolve_layer_frame(index, elapsed_millis)?;
        layers.entry((layer.z(), layer.part())).or_default()[bank] = Some(StageLayer {
            rect: layer.rect(),
            image: resolved.frame(),
            opacity_milli: resolved.opacity_milli(),
        });
    }
    Ok(())
}

type StagePartFrame = (CharacterRect, RenderImageFrame, u16);

fn part_frames(
    old: Option<StageLayer<'_>>,
    new: Option<StageLayer<'_>>,
    progress: u16,
) -> Result<Vec<StagePartFrame>, BundleCharacterCatalogError> {
    let selected = match progress {
        0 => old,
        1000 => new,
        _ => {
            let mut horizontal = Vec::with_capacity(4);
            let mut vertical = Vec::with_capacity(4);
            for layer in old.iter().chain(new.iter()) {
                let x = i64::from(layer.rect.x());
                let y = i64::from(layer.rect.y());
                horizontal.extend([x, x + i64::from(layer.rect.width())]);
                vertical.extend([y, y + i64::from(layer.rect.height())]);
            }
            horizontal.sort_unstable();
            horizontal.dedup();
            vertical.sort_unstable();
            vertical.dedup();
            let mut frames = Vec::new();
            // Each allocated cell lies inside at least one original decoded
            // crop. A large transparent gap never allocates an image.
            for row in vertical.windows(2) {
                for column in horizontal.windows(2) {
                    let covering_old = old.filter(|layer| layer.contains(column[0], row[0]));
                    let covering_new = new.filter(|layer| layer.contains(column[0], row[0]));
                    if covering_old.is_some() || covering_new.is_some() {
                        frames.push(blend_cell(
                            column,
                            row,
                            covering_old,
                            covering_new,
                            progress,
                        )?);
                    }
                }
            }
            return Ok(frames);
        }
    };
    Ok(selected
        .map(|layer| {
            let image = layer.image;
            (
                layer.rect,
                RenderImageFrame {
                    index: None,
                    width: image.dimensions().width(),
                    height: image.dimensions().height(),
                    rgba: image.shared_rgba(),
                },
                layer.opacity_milli,
            )
        })
        .into_iter()
        .collect())
}

fn blend_cell(
    horizontal: &[i64],
    vertical: &[i64],
    old: Option<StageLayer<'_>>,
    new: Option<StageLayer<'_>>,
    progress: u16,
) -> Result<StagePartFrame, BundleCharacterCatalogError> {
    let left = horizontal[0];
    let top = vertical[0];
    let right = horizontal[1];
    let bottom = vertical[1];
    let rect_x = i32::try_from(left).map_err(|_| BundleCharacterCatalogError::TransitionExtent)?;
    let rect_y = i32::try_from(top).map_err(|_| BundleCharacterCatalogError::TransitionExtent)?;
    let width =
        u32::try_from(right - left).map_err(|_| BundleCharacterCatalogError::TransitionExtent)?;
    let height =
        u32::try_from(bottom - top).map_err(|_| BundleCharacterCatalogError::TransitionExtent)?;
    let byte_count = ImageDimensions::new(width, height)
        .ok()
        .and_then(ImageDimensions::rgba_len)
        .ok_or(BundleCharacterCatalogError::TransitionExtent)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(byte_count)
        .map_err(|_| BundleCharacterCatalogError::TransitionExtent)?;
    for y in top..bottom {
        for x in left..right {
            let [first, second] = [
                old.map_or([0; 4], |layer| layer.pixel(x, y)),
                new.map_or([0; 4], |layer| layer.pixel(x, y)),
            ];
            let first_alpha = first[3] * u64::from(1000 - progress);
            let second_alpha = second[3] * u64::from(progress);
            let alpha = first_alpha + second_alpha;
            if alpha == 0 {
                rgba.extend_from_slice(&[0; 4]);
                continue;
            }
            for channel in 0..3 {
                let premultiplied = first[channel] * first_alpha + second[channel] * second_alpha;
                rgba.push(
                    u8::try_from((premultiplied + alpha / 2) / alpha)
                        .expect("weighted channels fit in u8"),
                );
            }
            rgba.push(
                u8::try_from((alpha + 500_000) / 1_000_000).expect("weighted alpha fits in u8"),
            );
        }
    }
    Ok((
        CharacterRect::new(rect_x, rect_y, width, height),
        RenderImageFrame {
            index: None,
            width,
            height,
            rgba: rgba.into(),
        },
        1000,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_preserves_opaque_overlap_and_allocates_only_covered_pixels() {
        let dimensions = ImageDimensions::new(1, 1).unwrap();
        let red = DecodedImageFrame::new(0, dimensions, 100, vec![200, 0, 0, 255]).unwrap();
        let blue = DecodedImageFrame::new(0, dimensions, 100, vec![0, 0, 100, 255]).unwrap();
        let first = StageLayer {
            rect: CharacterRect::new(0, 0, 1, 1),
            image: &red,
            opacity_milli: 1000,
        };
        let second = StageLayer {
            image: &blue,
            ..first
        };
        let result = part_frames(Some(first), Some(second), 500).unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].1.rgba.as_slice(), [100, 0, 50, 255]);
        let remote = StageLayer {
            rect: CharacterRect::new(100_000, 100_000, 1, 1),
            ..second
        };
        let result = part_frames(Some(first), Some(remote), 500).unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].0, first.rect);
        assert_eq!(result[0].1.rgba.as_slice(), [200, 0, 0, 128]);
        assert_eq!(result[1].0, remote.rect);
        assert_eq!(result[1].1.rgba.as_slice(), [0, 0, 100, 128]);
    }
}

impl StageLayer<'_> {
    fn contains(self, x: i64, y: i64) -> bool {
        let x = x - i64::from(self.rect.x());
        let y = y - i64::from(self.rect.y());
        (0..i64::from(self.rect.width())).contains(&x)
            && (0..i64::from(self.rect.height())).contains(&y)
    }

    fn pixel(self, x: i64, y: i64) -> [u64; 4] {
        let x = x - i64::from(self.rect.x());
        let y = y - i64::from(self.rect.y());
        let index = usize::try_from((y * i64::from(self.rect.width()) + x) * 4)
            .expect("admitted decoded layer bounds fit usize");
        let [red, green, blue, alpha]: [u8; 4] = self.image.rgba()[index..index + 4]
            .try_into()
            .expect("admitted RGBA layer matches its dimensions");
        [
            u64::from(red),
            u64::from(green),
            u64::from(blue),
            u64::from(alpha) * u64::from(self.opacity_milli),
        ]
    }
}
