use arcweft_render_wgpu::offscreen::{
    CaptureAttachment, SharedFrameCapture, SharedOffscreenCapture,
};

#[track_caller]
pub(super) fn offscreen() -> SharedOffscreenCapture {
    pollster::block_on(SharedOffscreenCapture::new(wgpu::TextureFormat::Rgba8Unorm))
        .expect("selected GPU test requires an offscreen adapter")
}

#[track_caller]
pub(super) fn color_rgba(capture: &SharedFrameCapture) -> &[u8] {
    capture
        .attachment_rgba(CaptureAttachment::Color)
        .expect("whole-frame color attachment")
}

#[track_caller]
pub(super) fn capture_pixel(capture: &SharedFrameCapture, x: usize, y: usize) -> [u8; 4] {
    let width = usize::try_from(capture.width).expect("capture width fits");
    let height = usize::try_from(capture.height).expect("capture height fits");
    assert!(
        x < width && y < height,
        "pixel ({x}, {y}) outside {width} × {height}"
    );
    color_rgba(capture).as_chunks::<4>().0[y * width + x]
}
