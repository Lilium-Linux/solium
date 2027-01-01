//! What a capture is drawn into: the client's shared memory, or its own GPU
//! buffer (#246).
//!
//! Shared memory is read back, which holds the loop until the GPU has drawn
//! the picture and copied it out: milliseconds for a large monitor, taken from
//! every monitor's frame. A dma-buf the client allocated is drawn into where
//! it is, nothing is copied and nothing is waited for: the client is answered
//! when the GPU is done ([`crate::explicit_sync::Pending::Drawn`]), and the
//! frames go on meanwhile. So it is what a stream should ask for, and the only
//! thing Sunshine's own Wayland capture takes.
//!
//! Offered where the renderer can draw to [`FORMAT`] on the device clients
//! are told to allocate on, over both protocols, for a whole monitor or a
//! window. A region of a monitor is shared memory only.

use anyhow::Context as _;
use smithay::{
    backend::{
        allocator::{Buffer as _, Fourcc},
        renderer::{
            Bind, Color32F, ExportMem, Frame as _, Offscreen, Renderer, gles::GlesRenderer,
            sync::SyncPoint,
        },
    },
    reexports::wayland_server::protocol::wl_buffer::WlBuffer,
    utils::{Buffer as BufferCoords, Physical, Rectangle, Size, Transform},
};

/// The GPU format, [`crate::screencopy::FORMAT`]'s own.
pub(crate) const FORMAT: Fourcc = Fourcc::Xrgb8888;

/// What a client may allocate for a capture on the GPU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Offered {
    /// The device to allocate on, as `dev_t`.
    pub(crate) device: u64,
    /// The layouts of [`FORMAT`] the renderer can draw to.
    pub(crate) modifiers: Vec<u64>,
}

impl Offered {
    /// What `renderer` can draw to, with clients allocating on `device`; or
    /// `None` when it can draw to none of it.
    pub(crate) fn by(renderer: &GlesRenderer, device: u64) -> Option<Self> {
        let modifiers: Vec<u64> = renderer
            .egl_context()
            .dmabuf_render_formats()
            .iter()
            .filter(|format| format.code == FORMAT)
            .map(|format| format.modifier.into())
            .collect();
        (!modifiers.is_empty()).then_some(Self { device, modifiers })
    }
}

/// Whether `buffer` is a GPU buffer a capture of `size` can be drawn into.
pub(crate) fn fits(buffer: &WlBuffer, size: Size<i32, BufferCoords>) -> bool {
    smithay::wayland::dmabuf::get_dmabuf(buffer)
        .is_ok_and(|dmabuf| dmabuf.size() == size && dmabuf.format().code == FORMAT)
}

/// How a picture got to its buffer.
#[derive(Debug)]
pub(crate) enum Drawn {
    /// It is there.
    Copied,
    /// The GPU is drawing it there, until this is reached.
    Coming(SyncPoint),
}

/// A picture to draw: `elements` at `scale` over `background`, `size` in
/// pixels, turned by `transform`.
pub(crate) struct Picture<'a> {
    pub(crate) size: Size<i32, Physical>,
    pub(crate) transform: Transform,
    pub(crate) background: Color32F,
    pub(crate) elements: &'a [crate::render::Element],
    pub(crate) scale: f64,
}

/// Draw `picture` and put `readback` of it in the client's `buffer`.
pub(crate) fn deliver(
    renderer: &mut GlesRenderer,
    buffer: &WlBuffer,
    picture: &Picture<'_>,
    readback: Rectangle<i32, BufferCoords>,
) -> anyhow::Result<Drawn> {
    let whole: Size<i32, BufferCoords> = (picture.size.w, picture.size.h).into();
    let drawn = match smithay::wayland::dmabuf::get_dmabuf(buffer) {
        Ok(dmabuf) => {
            anyhow::ensure!(
                readback == Rectangle::from_size(whole) && fits(buffer, whole),
                "the client's GPU buffer does not match the announced capture"
            );
            let mut dmabuf = dmabuf.clone();
            let mut target = renderer
                .bind(&mut dmabuf)
                .context("binding the client's GPU buffer")?;
            draw(renderer, &mut target, picture).map(Drawn::Coming)
        }
        Err(_) => {
            let pixels = read_back(renderer, picture, whole, readback)?;
            crate::screencopy::write_rows(buffer, &pixels, readback.size).map(|()| Drawn::Copied)
        }
    };
    crate::warp::release_framebuffer(renderer);
    drawn
}

/// Draw `picture` into a texture and read `readback` of it back.
fn read_back(
    renderer: &mut GlesRenderer,
    picture: &Picture<'_>,
    whole: Size<i32, BufferCoords>,
    readback: Rectangle<i32, BufferCoords>,
) -> anyhow::Result<Vec<u8>> {
    // Its own texture, for the same reason the deform path uses one: this
    // binds a framebuffer, and doing that underneath the output's own bind
    // sends the whole frame into the texture instead of onto the screen.
    let mut texture: smithay::backend::renderer::gles::GlesTexture = renderer
        .create_buffer(Fourcc::Abgr8888, whole)
        .context("no buffer to capture into")?;
    let mut framebuffer = renderer
        .bind(&mut texture)
        .context("binding the capture buffer")?;
    draw(renderer, &mut framebuffer, picture)?
        .wait()
        .map_err(|_| anyhow::anyhow!("waiting for the capture failed"))?;
    let mapping = renderer
        .copy_framebuffer(&framebuffer, readback, FORMAT)
        .map_err(|err| anyhow::anyhow!("copying the capture back: {err}"))?;
    Ok(renderer
        .map_texture(&mapping)
        .map_err(|err| anyhow::anyhow!("mapping the capture: {err}"))?
        .to_vec())
}

/// Draw `picture` into `target`, whole.
fn draw(
    renderer: &mut GlesRenderer,
    target: &mut smithay::backend::renderer::gles::GlesTarget<'_>,
    picture: &Picture<'_>,
) -> anyhow::Result<SyncPoint> {
    let _frame = crate::qml::frame_in_flight();
    let mut frame = renderer
        .render(target, picture.size, picture.transform.invert())
        .context("rendering the capture")?;
    if let Err(err) = crate::pool::paint_over(
        &mut frame,
        picture.transform.transform_size(picture.size),
        picture.background,
        picture.elements,
        picture.scale,
    ) {
        tracing::warn!(?err, "an element did not render into a capture");
    }
    frame
        .finish()
        .map_err(|_| anyhow::anyhow!("the capture did not finish"))
}
