//! A monitor captured into a buffer of the client's own on the GPU, over
//! `wlr-screencopy`: what Sunshine's Wayland capture does, and the only kind
//! it takes (#246).
//!
//! ```text
//! WL_PROBE_GPU=<monitor> [WL_PROBE_GPU_FRAMES=120] [WL_PROBE_GPU_SHOW=<other monitor>]
//! ```
//!
//! Frames are asked for one after another, and the rate they come at, how
//! long each took and the clock they are stamped with are printed. With
//! `WL_PROBE_GPU_SHOW` the last is then put on another monitor, to be looked at.

use std::os::fd::AsFd as _;
use std::time::{Duration, Instant};

use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, delegate_noop,
    protocol::{wl_buffer, wl_compositor, wl_output, wl_registry, wl_surface},
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::{self, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};

#[derive(Debug, Default)]
struct Gpu {
    dmabuf: Option<ZwpLinuxDmabufV1>,
    manager: Option<ZwlrScreencopyManagerV1>,
    outputs: Vec<(wl_output::WlOutput, String)>,
    offered: Option<(u32, u32, u32)>,
    asked: bool,
    ready: Option<Duration>,
    failed: bool,
    compositor: Option<wl_compositor::WlCompositor>,
    shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    placed: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Gpu {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name, interface, ..
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_output" => {
                let output = registry.bind(name, 4, qh, ());
                state.outputs.push((output, String::new()));
            }
            "zwp_linux_dmabuf_v1" => state.dmabuf = Some(registry.bind(name, 3, qh, ())),
            "zwlr_screencopy_manager_v1" => state.manager = Some(registry.bind(name, 3, qh, ())),
            "wl_compositor" => state.compositor = Some(registry.bind(name, 4, qh, ())),
            "zwlr_layer_shell_v1" => state.shell = Some(registry.bind(name, 1, qh, ())),
            _ => {}
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for Gpu {
    fn event(
        state: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwlr_layer_surface_v1::Event::Configure { serial, .. } = event {
            layer.ack_configure(serial);
            state.placed = true;
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for Gpu {
    fn event(
        state: &mut Self,
        output: &wl_output::WlOutput,
        event: wl_output::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && let Some(known) = state.outputs.iter_mut().find(|(each, _)| each == output)
        {
            known.1 = name;
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for Gpu {
    fn event(
        state: &mut Self,
        _: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_screencopy_frame_v1::Event;
        match event {
            Event::LinuxDmabuf {
                format,
                width,
                height,
            } => state.offered = Some((format, width, height)),
            Event::BufferDone => state.asked = true,
            Event::Ready {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => {
                let seconds = (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo);
                state.ready = Some(Duration::new(seconds, tv_nsec));
            }
            Event::Failed => state.failed = true,
            _ => {}
        }
    }
}

impl Dispatch<ZwpLinuxBufferParamsV1, ()> for Gpu {
    fn event(
        _: &mut Self,
        _: &ZwpLinuxBufferParamsV1,
        _: zwp_linux_buffer_params_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Gpu: ignore ZwpLinuxDmabufV1);
delegate_noop!(Gpu: ignore wl_compositor::WlCompositor);
delegate_noop!(Gpu: ignore wl_surface::WlSurface);
delegate_noop!(Gpu: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);
delegate_noop!(Gpu: ignore ZwlrScreencopyManagerV1);
delegate_noop!(Gpu: ignore wl_buffer::WlBuffer);

/// Dispatch until `done`, or say what never came.
fn until(
    queue: &mut EventQueue<Gpu>,
    gpu: &mut Gpu,
    what: &str,
    done: impl Fn(&Gpu) -> bool,
) -> Result<(), String> {
    while !done(gpu) {
        if gpu.failed {
            return Err(format!("the capture failed while waiting for {what}"));
        }
        queue
            .blocking_dispatch(gpu)
            .map_err(|err| format!("waiting for {what}: {err}"))?;
    }
    Ok(())
}

/// The monotonic clock, as the kernel says it, to a hundredth of a second.
fn uptime() -> Option<Duration> {
    let text = std::fs::read_to_string("/proc/uptime").ok()?;
    let seconds: f64 = text.split_whitespace().next()?.parse().ok()?;
    Some(Duration::from_secs_f64(seconds))
}

pub(super) fn check(connection: &Connection, name: &str) -> Result<(), String> {
    let mut queue = connection.new_event_queue::<Gpu>();
    let qh = queue.handle();
    connection.display().get_registry(&qh, ());
    let mut gpu = Gpu::default();
    for _ in 0..2 {
        queue.roundtrip(&mut gpu).map_err(|err| err.to_string())?;
    }
    let output = gpu
        .outputs
        .iter()
        .find(|(_, each)| each == name)
        .map(|(output, _)| output.clone())
        .ok_or_else(|| format!("no monitor called {name}"))?;
    let manager = gpu.manager.clone().ok_or("no wlr-screencopy")?;
    let dmabuf = gpu.dmabuf.clone().ok_or("no linux-dmabuf")?;
    let frames = std::env::var("WL_PROBE_GPU_FRAMES")
        .ok()
        .and_then(|text| text.parse::<u32>().ok())
        .unwrap_or(120)
        .max(2);

    let node =
        std::env::var("WL_PROBE_GPU_NODE").unwrap_or_else(|_| "/dev/dri/renderD128".to_owned());
    let file = std::fs::File::options()
        .read(true)
        .write(true)
        .open(&node)
        .map_err(|err| format!("{node}: {err}"))?;
    let device = gbm::Device::new(file).map_err(|err| format!("{node}: {err}"))?;

    let mut held: Option<(gbm::BufferObject<()>, wl_buffer::WlBuffer)> = None;
    let mut first = Instant::now();
    let mut longest = Duration::ZERO;
    for index in 0..frames {
        gpu.offered = None;
        gpu.asked = false;
        gpu.ready = None;
        let asked = Instant::now();
        let frame = manager.capture_output(1, &output, &qh, ());
        until(&mut queue, &mut gpu, "the buffer it wants", |gpu| gpu.asked)?;
        let (format, width, height) = gpu.offered.ok_or("no GPU buffer was offered")?;
        if held.is_none() {
            let format = gbm::Format::try_from(format).map_err(|err| err.to_string())?;
            let object = device
                .create_buffer_object::<()>(
                    width,
                    height,
                    format,
                    gbm::BufferObjectFlags::RENDERING,
                )
                .map_err(|err| format!("allocating {width}x{height}: {err}"))?;
            let params = dmabuf.create_params(&qh, ());
            let modifier = u64::from(object.modifier());
            for plane in 0..object.plane_count() {
                let index = plane.cast_signed();
                let fd = object.fd_for_plane(index).map_err(|err| err.to_string())?;
                params.add(
                    fd.as_fd(),
                    plane,
                    object.offset(index),
                    object.stride_for_plane(index),
                    (modifier >> 32) as u32,
                    (modifier & 0xffff_ffff) as u32,
                );
            }
            println!(
                "{width}x{height}, modifier {modifier:#x}, {} planes",
                object.plane_count()
            );
            let buffer = params.create_immed(
                width.cast_signed(),
                height.cast_signed(),
                format as u32,
                zwp_linux_buffer_params_v1::Flags::empty(),
                &qh,
                (),
            );
            params.destroy();
            held = Some((object, buffer));
        }
        if let Some((_, buffer)) = &held {
            frame.copy(buffer);
        }
        until(&mut queue, &mut gpu, "the picture", |gpu| {
            gpu.ready.is_some()
        })?;
        longest = longest.max(asked.elapsed());
        frame.destroy();
        if index == 0 {
            first = Instant::now();
        }
    }
    let rate = f64::from(frames - 1) / first.elapsed().as_secs_f64();
    let clock = match (gpu.ready, uptime()) {
        (Some(ready), Some(now)) if ready.abs_diff(now) < Duration::from_secs(5) => "monotonic",
        _ => "not monotonic",
    };
    println!(
        "PASS {frames} frames into a GPU buffer, {rate:.1} a second, the longest {:.1} ms, \
         stamped on a {clock} clock",
        longest.as_secs_f64() * 1000.0
    );

    // Not read back: a GPU need not lay a buffer out as anything a CPU can read,
    // and NVIDIA's does not. Shown instead, for an ordinary screenshot.
    let (Some((_, buffer)), Ok(on)) = (&held, std::env::var("WL_PROBE_GPU_SHOW")) else {
        return Ok(());
    };
    let on = gpu
        .outputs
        .iter()
        .find(|(_, each)| *each == on)
        .map(|(output, _)| output.clone())
        .ok_or_else(|| format!("no monitor called {on}"))?;
    let compositor = gpu.compositor.clone().ok_or("no wl_compositor")?;
    let shell = gpu.shell.clone().ok_or("no wlr-layer-shell")?;
    let (_, width, height) = gpu.offered.ok_or("no GPU buffer was offered")?;
    let surface = compositor.create_surface(&qh, ());
    let layer = shell.get_layer_surface(
        &surface,
        Some(&on),
        zwlr_layer_shell_v1::Layer::Overlay,
        "gpu".to_owned(),
        &qh,
        (),
    );
    layer.set_size(width, height);
    surface.commit();
    until(&mut queue, &mut gpu, "a place to show it", |gpu| gpu.placed)?;
    surface.attach(Some(buffer), 0, 0);
    surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
    surface.commit();
    println!("shown");
    // Until whoever wanted to look is done, and kills this.
    loop {
        queue
            .blocking_dispatch(&mut gpu)
            .map_err(|err| format!("showing it: {err}"))?;
    }
}
