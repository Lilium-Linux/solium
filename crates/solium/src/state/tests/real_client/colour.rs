//! `wp_color_management_v1` (#250), as a client meets it.

use super::*;
use crate::{
    colour::description::{Description, Named, Transfer},
    hdr::Panel,
};
use wayland_client::{Proxy as _, WEnum};
use wayland_protocols::wp::color_management::v1::client::{
    wp_color_management_output_v1::{self, WpColorManagementOutputV1},
    wp_color_management_surface_feedback_v1::{self, WpColorManagementSurfaceFeedbackV1},
    wp_color_management_surface_v1::{self, WpColorManagementSurfaceV1},
    wp_color_manager_v1::{
        self, Feature, Primaries, RenderIntent, TransferFunction, WpColorManagerV1,
    },
    wp_image_description_creator_params_v1::{self, WpImageDescriptionCreatorParamsV1},
    wp_image_description_info_v1::{self, WpImageDescriptionInfoV1},
    wp_image_description_v1::{self, WpImageDescriptionV1},
};

/// What the colour objects said, in order.
#[derive(Debug, Default)]
pub(super) struct Heard {
    transfers: Vec<TransferFunction>,
    primaries: Vec<Primaries>,
    features: Vec<Feature>,
    ready: Vec<u64>,
    failed: usize,
    output_changed: usize,
    preferred: Vec<u64>,
    /// `tf_named`, `luminances` and `target_luminance`, of the last
    /// description read back.
    tf: Option<TransferFunction>,
    luminances: Option<(u32, u32, u32)>,
    target: Option<(u32, u32)>,
    done: usize,
}

impl Dispatch<WpColorManagerV1, ()> for Client {
    fn event(
        state: &mut Self,
        _proxy: &WpColorManagerV1,
        event: wp_color_manager_v1::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        use wp_color_manager_v1::Event;
        match event {
            Event::SupportedTfNamed {
                tf: WEnum::Value(tf),
            } => state.colour.transfers.push(tf),
            Event::SupportedPrimariesNamed {
                primaries: WEnum::Value(primaries),
            } => state.colour.primaries.push(primaries),
            Event::SupportedFeature {
                feature: WEnum::Value(feature),
            } => state.colour.features.push(feature),
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagementOutputV1, ()> for Client {
    fn event(
        state: &mut Self,
        _proxy: &WpColorManagementOutputV1,
        event: wp_color_management_output_v1::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wp_color_management_output_v1::Event::ImageDescriptionChanged = event {
            state.colour.output_changed += 1;
        }
    }
}

impl Dispatch<WpColorManagementSurfaceFeedbackV1, ()> for Client {
    fn event(
        state: &mut Self,
        _proxy: &WpColorManagementSurfaceFeedbackV1,
        event: wp_color_management_surface_feedback_v1::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        use wp_color_management_surface_feedback_v1::Event;
        state.colour.preferred.push(match event {
            Event::PreferredChanged { identity } => u64::from(identity),
            Event::PreferredChanged2 {
                identity_hi,
                identity_lo,
            } => (u64::from(identity_hi) << 32) | u64::from(identity_lo),
            _ => return,
        });
    }
}

impl Dispatch<WpImageDescriptionV1, ()> for Client {
    fn event(
        state: &mut Self,
        proxy: &WpImageDescriptionV1,
        event: wp_image_description_v1::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        use wp_image_description_v1::Event;
        match event {
            Event::Ready { identity } => {
                assert_eq!(proxy.version(), 1, "`ready` is version 1's");
                state.colour.ready.push(u64::from(identity));
            }
            Event::Ready2 {
                identity_hi,
                identity_lo,
            } => state
                .colour
                .ready
                .push((u64::from(identity_hi) << 32) | u64::from(identity_lo)),
            Event::Failed { .. } => state.colour.failed += 1,
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionInfoV1, ()> for Client {
    fn event(
        state: &mut Self,
        _proxy: &WpImageDescriptionInfoV1,
        event: wp_image_description_info_v1::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        use wp_image_description_info_v1::Event;
        match event {
            Event::TfNamed {
                tf: WEnum::Value(tf),
            } => state.colour.tf = Some(tf),
            Event::Luminances {
                min_lum,
                max_lum,
                reference_lum,
            } => state.colour.luminances = Some((min_lum, max_lum, reference_lum)),
            Event::TargetLuminance { min_lum, max_lum } => {
                state.colour.target = Some((min_lum, max_lum));
            }
            Event::Done => state.colour.done += 1,
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagementSurfaceV1, ()> for Client {
    fn event(
        _state: &mut Self,
        _proxy: &WpColorManagementSurfaceV1,
        _event: wp_color_management_surface_v1::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WpImageDescriptionCreatorParamsV1, ()> for Client {
    fn event(
        _state: &mut Self,
        _proxy: &WpImageDescriptionCreatorParamsV1,
        _event: wp_image_description_creator_params_v1::Event,
        (): &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

const MONITOR: &str = "colour-test";

fn panel() -> Panel {
    Panel {
        primaries: crate::hdr::edid::BT2020,
        max_nits: Some(800.0),
        max_average: Some(400.0),
        min_nits: 0.05,
    }
}

struct Desk {
    display: Display<Solium>,
    state: Solium,
    conn: Connection,
    queue: wayland_client::EventQueue<Client>,
    qh: QueueHandle<Client>,
    client: Client,
}

impl Desk {
    /// One monitor, in HDR or not, and a client that connects after.
    fn new(hdr: bool) -> Self {
        let mut display = Display::<Solium>::new().expect("creating a test wayland display");
        let mut state = Solium::new(display.handle());
        state
            .decorations
            .set_style(&mut state.panes, Some("none".to_string()));
        let output = a_screen(&mut state, MONITOR, (0, 0));
        output.create_global::<Solium>(&display.handle());
        if hdr {
            state.colour.lit(MONITOR, Some(panel()));
        }
        let (conn, queue, client) = connect(&mut display, &mut state);
        let qh = queue.handle();
        Self {
            display,
            state,
            conn,
            queue,
            qh,
            client,
        }
    }

    /// There, a pass of the loop, and back.
    fn pump(&mut self) {
        self.carry();
        crate::colour::settle(&mut self.state);
        self.carry();
    }

    fn carry(&mut self) {
        pump(
            &mut self.display,
            &mut self.state,
            &self.conn,
            &self.qh,
            &mut self.queue,
            &mut self.client,
        );
    }

    fn manager(&mut self, version: u32) -> WpColorManagerV1 {
        let registry = self.client.registry.clone().expect("the registry");
        let name = self.client.colour_global.expect("offered");
        let manager = registry.bind(name, version, &self.qh, ());
        self.pump();
        manager
    }

    fn open(&mut self) -> wl_surface::WlSurface {
        let (_window, _toplevel, surface) = open_surface(
            &mut self.display,
            &mut self.state,
            &self.conn,
            &self.client,
            &self.qh,
        );
        self.state.sync_panes();
        self.pump();
        surface
    }

    /// PQ and BT.2020, as a game describes its swapchain.
    fn pq(&mut self, manager: &WpColorManagerV1) -> WpImageDescriptionV1 {
        let creator = manager.create_parametric_creator(&self.qh, ());
        creator.set_tf_named(TransferFunction::St2084Pq);
        creator.set_primaries_named(Primaries::Bt2020);
        creator.set_max_cll(1000);
        creator.set_max_fall(400);
        let image = creator.create(&self.qh, ());
        self.pump();
        image
    }

    /// What the compositor holds the only window's surface to be.
    fn described(&self) -> Option<Description> {
        let window = self.state.space.elements().next().expect("a window");
        let surface = window.toplevel().expect("a toplevel").wl_surface().clone();
        crate::colour::described(&surface)
    }

    fn error(&self) -> Option<(String, u32)> {
        self.conn
            .protocol_error()
            .map(|error| (error.object_interface, error.code))
    }
}

#[test]
fn nothing_is_offered_before_a_monitor_is_in_hdr() {
    let mut desk = Desk::new(false);
    assert_eq!(desk.client.colour_global, None);
    desk.state.colour.lit(MONITOR, Some(panel()));
    let (_conn, _queue, late) = connect(&mut desk.display, &mut desk.state);
    assert!(late.colour_global.is_some());
    desk.state.colour.lit(MONITOR, None);
    let (_conn, _queue, later) = connect(&mut desk.display, &mut desk.state);
    assert!(later.colour_global.is_some(), "once offered, it stays");
}

#[test]
fn what_is_offered_is_what_is_converted() {
    let mut desk = Desk::new(true);
    desk.manager(3);
    let heard = std::mem::take(&mut desk.client.colour);
    assert_eq!(
        heard.transfers,
        [
            TransferFunction::Gamma22,
            TransferFunction::ExtLinear,
            TransferFunction::St2084Pq,
            TransferFunction::CompoundPower24,
        ]
    );
    assert_eq!(
        heard.primaries,
        [Primaries::Srgb, Primaries::Bt2020, Primaries::DisplayP3]
    );
    assert!(heard.features.contains(&Feature::WindowsBt2100));
    assert!(!heard.features.contains(&Feature::IccV2V4));
    assert!(!heard.features.contains(&Feature::SetPrimaries));
    desk.manager(1);
    let old = std::mem::take(&mut desk.client.colour);
    assert!(old.transfers.contains(&TransferFunction::Srgb));
    assert!(!old.transfers.contains(&TransferFunction::CompoundPower24));
    assert!(!old.features.contains(&Feature::WindowsBt2100));
}

#[test]
fn an_hdr_monitor_is_described_by_its_panel_and_white() {
    let mut desk = Desk::new(true);
    let manager = desk.manager(2);
    let wl_output = desk.client.output.clone().expect("a monitor");
    let output = manager.get_output(&wl_output, &desk.qh, ());
    let image = output.get_image_description(&desk.qh, ());
    image.get_information(&desk.qh, ());
    desk.pump();
    let heard = &desk.client.colour;
    assert_eq!(heard.tf, Some(TransferFunction::St2084Pq));
    assert_eq!(heard.luminances, Some((500, 10_000, 203)));
    assert_eq!(heard.target, Some((500, 800)));
    assert_eq!((heard.done, heard.failed), (1, 0));
    // The same description asked for twice is the same one.
    output.get_image_description(&desk.qh, ());
    desk.pump();
    let ready = &desk.client.colour.ready;
    assert!(ready.len() == 2 && ready[0] == ready[1], "{ready:?}");
}

#[test]
fn a_description_is_the_surfaces_from_its_commit_to_the_one_that_unsets_it() {
    let mut desk = Desk::new(true);
    let manager = desk.manager(2);
    let surface = desk.open();
    let colour = manager.get_surface(&surface, &desk.qh, ());
    let image = desk.pq(&manager);
    assert_eq!(desk.client.colour.ready.len(), 1);
    colour.set_image_description(&image, RenderIntent::Perceptual);
    desk.pump();
    assert_eq!(desk.described(), None, "not before the commit");
    surface.commit();
    desk.pump();
    let described = desk.described().expect("described");
    assert_eq!(described.transfer, Transfer::Pq);
    assert_eq!(described.primaries, Named::Bt2020);
    assert_eq!(described.max_cll, Some(1000));
    // Destroying the description leaves the surface as it is, and
    // destroying the surface's colour object does not.
    image.destroy();
    surface.commit();
    desk.pump();
    assert!(desk.described().is_some());
    colour.destroy();
    surface.commit();
    desk.pump();
    assert_eq!(desk.described(), None);
    assert_eq!(desk.error(), None);
    // And it may have another.
    manager.get_surface(&surface, &desk.qh, ());
    desk.pump();
    assert_eq!(desk.error(), None);
}

#[test]
fn windows_scrgb_puts_white_at_203_nits() {
    let mut desk = Desk::new(true);
    let manager = desk.manager(1);
    let surface = desk.open();
    let colour = manager.get_surface(&surface, &desk.qh, ());
    let image = manager.create_windows_scrgb(&desk.qh, ());
    desk.pump();
    colour.set_image_description(&image, RenderIntent::Perceptual);
    surface.commit();
    desk.pump();
    assert_eq!(desk.described(), Some(Description::WINDOWS_SCRGB));
}

#[test]
fn a_client_is_told_when_its_monitor_changes() {
    let mut desk = Desk::new(true);
    let manager = desk.manager(2);
    let surface = desk.open();
    let wl_output = desk.client.output.clone().expect("a monitor");
    manager.get_output(&wl_output, &desk.qh, ());
    manager.get_surface_feedback(&surface, &desk.qh, ());
    desk.pump();
    assert_eq!(desk.client.colour.output_changed, 0, "nothing changed");
    assert!(desk.client.colour.preferred.is_empty());
    desk.state.colour.lit(MONITOR, None);
    desk.pump();
    assert_eq!(desk.client.colour.output_changed, 1);
    assert_eq!(desk.client.colour.preferred.len(), 1);
    desk.pump();
    assert_eq!(desk.client.colour.output_changed, 1, "told once");
}

/// A game asks before its window is anywhere.
#[test]
fn a_surface_on_no_monitor_is_told_of_the_one_in_hdr() {
    let mut desk = Desk::new(true);
    let manager = desk.manager(2);
    let compositor = desk.client.compositor.clone().expect("wl_compositor");
    let surface = compositor.create_surface(&desk.qh, ());
    let feedback = manager.get_surface_feedback(&surface, &desk.qh, ());
    let image = feedback.get_preferred(&desk.qh, ());
    image.get_information(&desk.qh, ());
    desk.pump();
    assert_eq!(desk.client.colour.tf, Some(TransferFunction::St2084Pq));
}

/// Each mistake is the protocol error the protocol gives it.
#[test]
fn a_mistake_is_the_error_it_is() {
    /// `create` destroys what it is sent to, so the client library no longer
    /// has a name for the object in error.
    const DESTROYED: &str = "";
    type Mistake = fn(&mut Desk, &WpColorManagerV1, &wl_surface::WlSurface);
    let mistakes: [(&str, Mistake, &str, u32); 7] = [
        (
            "two colour objects on a surface",
            |desk, manager, surface| {
                manager.get_surface(surface, &desk.qh, ());
                manager.get_surface(surface, &desk.qh, ());
            },
            "wp_color_manager_v1",
            wp_color_manager_v1::Error::SurfaceExists.into(),
        ),
        (
            "primaries by coordinates, not offered",
            |desk, manager, _| {
                let params = manager.create_parametric_creator(&desk.qh, ());
                params.set_primaries(0, 0, 0, 0, 0, 0, 0, 0);
            },
            "wp_image_description_creator_params_v1",
            wp_image_description_creator_params_v1::Error::UnsupportedFeature.into(),
        ),
        (
            "no primaries",
            |desk, manager, _| {
                let params = manager.create_parametric_creator(&desk.qh, ());
                params.set_tf_named(TransferFunction::Gamma22);
                params.create(&desk.qh, ());
            },
            DESTROYED,
            wp_image_description_creator_params_v1::Error::IncompleteSet.into(),
        ),
        (
            "a curve not offered",
            |desk, manager, _| {
                let params = manager.create_parametric_creator(&desk.qh, ());
                params.set_tf_named(TransferFunction::Hlg);
            },
            "wp_image_description_creator_params_v1",
            wp_image_description_creator_params_v1::Error::InvalidTf.into(),
        ),
        (
            "a whole screen brighter than its brightest part",
            |desk, manager, _| {
                let params = manager.create_parametric_creator(&desk.qh, ());
                params.set_tf_named(TransferFunction::St2084Pq);
                params.set_primaries_named(Primaries::Bt2020);
                params.set_max_cll(400);
                params.set_max_fall(500);
                params.create(&desk.qh, ());
            },
            DESTROYED,
            wp_image_description_creator_params_v1::Error::InvalidLuminance.into(),
        ),
        (
            "an intent not offered",
            |desk, manager, surface| {
                let colour = manager.get_surface(surface, &desk.qh, ());
                let image = desk.pq(manager);
                colour.set_image_description(&image, RenderIntent::Saturation);
            },
            "wp_color_management_surface_v1",
            wp_color_management_surface_v1::Error::RenderIntent.into(),
        ),
        (
            "reading back one's own",
            |desk, manager, _| {
                let image = desk.pq(manager);
                image.get_information(&desk.qh, ());
            },
            "wp_image_description_v1",
            wp_image_description_v1::Error::NoInformation.into(),
        ),
    ];
    for (what, mistake, interface, code) in mistakes {
        let mut desk = Desk::new(true);
        let manager = desk.manager(2);
        let surface = desk.open();
        mistake(&mut desk, &manager, &surface);
        let _ = desk.conn.flush();
        let _ = desk.display.dispatch_clients(&mut desk.state);
        let _ = desk.display.flush_clients();
        let _ = desk.queue.blocking_dispatch(&mut desk.client);
        assert_eq!(desk.error(), Some((interface.to_owned(), code)), "{what}");
    }
}
