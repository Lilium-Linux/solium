//! `wp_color_management_v1`, version 3, as its requests are answered. What
//! is done with the answers is `super`'s.

use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use smithay::{
    backend::renderer::element::Id,
    output::{Output, WeakOutput},
    reexports::{
        wayland_protocols::wp::color_management::v1::server::{
            wp_color_management_output_v1::{self, WpColorManagementOutputV1},
            wp_color_management_surface_feedback_v1::{self, WpColorManagementSurfaceFeedbackV1},
            wp_color_management_surface_v1::{self, WpColorManagementSurfaceV1},
            wp_color_manager_v1::{
                self, Feature, Primaries, RenderIntent, TransferFunction, WpColorManagerV1,
            },
            wp_image_description_creator_icc_v1::{self, WpImageDescriptionCreatorIccV1},
            wp_image_description_creator_params_v1::{self, WpImageDescriptionCreatorParamsV1},
            wp_image_description_info_v1::{self, WpImageDescriptionInfoV1},
            wp_image_description_v1::{self, Cause, WpImageDescriptionV1},
        },
        wayland_server::{
            Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum, Weak,
            protocol::wl_surface::WlSurface,
        },
    },
    wayland::compositor::{Cacheable, with_states},
};

use super::{
    Surface,
    description::{self, Coordinates, Description, Light, Named, Transfer},
};
use crate::state::Solium;

const VERSION: u32 = 3;

/// Whether the global is offered: read by its `can_view`.
#[derive(Debug, Clone)]
pub(crate) struct Offered(Arc<AtomicBool>);

pub(super) fn advertise(display: &DisplayHandle, offered: Arc<AtomicBool>) {
    display.create_global::<Solium, WpColorManagerV1, _>(VERSION, Offered(offered));
}

/// An identity as the protocol's newer events carry one. Its older ones
/// carry the low half alone, which 4 billion descriptions do not fill.
pub(super) const fn halves(identity: u64) -> (u32, u32) {
    #[expect(clippy::cast_possible_truncation, reason = "the low half")]
    let low = identity as u32;
    ((identity >> 32) as u32, low)
}

/// What a surface is described as, double-buffered with its commits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Described(pub(crate) Option<Description>);

impl Cacheable for Described {
    fn commit(&mut self, _dh: &DisplayHandle) -> Self {
        *self
    }
    fn merge_into(self, into: &mut Self, _dh: &DisplayHandle) {
        *into = self;
    }
}

fn describe(surface: &WlSurface, description: Option<Description>) {
    with_states(surface, |states| {
        states.cached_state.get::<Described>().pending().0 = description;
    });
}

/// An image description object: what it describes, or nothing when it
/// failed, and whether a client may read it back.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Image {
    description: Option<Description>,
    readable: bool,
}

/// Make the object ready, or failed when there is nothing to describe.
fn image(
    data_init: &mut DataInit<'_, Solium>,
    object: New<WpImageDescriptionV1>,
    made: Result<(Description, u64), (Cause, &str)>,
    readable: bool,
) {
    let object = data_init.init(
        object,
        Image {
            description: made.ok().map(|(description, _)| description),
            readable,
        },
    );
    match made {
        Ok((_, identity)) => {
            let (high, low) = halves(identity);
            if object.version() >= 2 {
                object.ready2(high, low);
            } else {
                object.ready(low);
            }
        }
        Err((cause, why)) => object.failed(cause, why.to_owned()),
    }
}

/// What the parametric creator has been told so far.
#[derive(Debug, Default)]
pub(crate) struct Params {
    transfer: Option<Transfer>,
    primaries: Option<Named>,
    light: Option<Light>,
    target_primaries: Option<Coordinates>,
    target_light: Option<(u32, u32)>,
    max_cll: Option<u32>,
    max_fall: Option<u32>,
}

impl Params {
    /// The description they make, or the protocol error they are.
    fn finish(
        &self,
        version: u32,
    ) -> Result<Description, (wp_image_description_creator_params_v1::Error, &'static str)> {
        use wp_image_description_creator_params_v1::Error;
        let (Some(transfer), Some(primaries)) = (self.transfer, self.primaries) else {
            return Err((
                Error::IncompleteSet,
                "a transfer function and primaries are required",
            ));
        };
        if let (Some(fall), Some(cll)) = (self.max_fall, self.max_cll)
            && fall > cll
        {
            return Err((Error::InvalidLuminance, "max_fall is over max_cll"));
        }
        let light = self.light.unwrap_or(Light::of(transfer));
        // Version 1 alone holds the content's light to the mastering range.
        if version < 2 {
            let (least, most) = self.target_light.unwrap_or((light.min, light.max));
            let outside = |nits: u32| nits > most || u64::from(nits) * 10_000 <= u64::from(least);
            if self.max_cll.is_some_and(outside) || self.max_fall.is_some_and(outside) {
                return Err((
                    Error::InvalidLuminance,
                    "max_cll or max_fall is outside the mastering range",
                ));
            }
        }
        Ok(Description {
            light,
            target_primaries: self.target_primaries,
            target_light: self.target_light,
            max_cll: self.max_cll,
            max_fall: self.max_fall,
            ..Description::plain(transfer, primaries)
        })
    }
}

/// A named transfer function, as far as the surface shaders do it. The two
/// sRGB names were taken out in version 2 for meaning two things at once;
/// the protocol's advice is gamma 2.2.
fn transfer(named: WEnum<TransferFunction>) -> Option<Transfer> {
    Some(match named.into_result().ok()? {
        TransferFunction::Gamma22 | TransferFunction::Srgb => Transfer::GAMMA22,
        TransferFunction::ExtLinear => Transfer::Linear,
        TransferFunction::St2084Pq => Transfer::Pq,
        TransferFunction::CompoundPower24 => Transfer::Compound,
        _ => return None,
    })
}

fn primaries(named: WEnum<Primaries>) -> Option<Named> {
    Some(match named.into_result().ok()? {
        Primaries::Srgb => Named::Srgb,
        Primaries::Bt2020 => Named::Bt2020,
        Primaries::DisplayP3 => Named::DisplayP3,
        _ => return None,
    })
}

impl GlobalDispatch<WpColorManagerV1, Offered> for Solium {
    /// What the conversion does, and nothing it does not.
    /// `state::tests::real_client::colour::what_is_offered_is_what_is_converted`.
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<WpColorManagerV1>,
        _offered: &Offered,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager = data_init.init(resource, ());
        let version = manager.version();
        manager.supported_intent(RenderIntent::Perceptual);
        for feature in [
            Feature::Parametric,
            Feature::SetTfPower,
            Feature::SetLuminances,
            Feature::SetMasteringDisplayPrimaries,
            Feature::WindowsScrgb,
        ] {
            manager.supported_feature(feature);
        }
        if version >= 3 {
            manager.supported_feature(Feature::WindowsBt2100);
        }
        manager.supported_tf_named(TransferFunction::Gamma22);
        manager.supported_tf_named(TransferFunction::ExtLinear);
        manager.supported_tf_named(TransferFunction::St2084Pq);
        manager.supported_tf_named(if version >= 2 {
            TransferFunction::CompoundPower24
        } else {
            TransferFunction::Srgb
        });
        for named in [Primaries::Srgb, Primaries::Bt2020, Primaries::DisplayP3] {
            manager.supported_primaries_named(named);
        }
        manager.done();
    }

    fn can_view(_client: Client, offered: &Offered) -> bool {
        offered.0.load(Ordering::Relaxed)
    }
}

impl Dispatch<WpColorManagerV1, ()> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        manager: &WpColorManagerV1,
        request: wp_color_manager_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use wp_color_manager_v1::{Error, Request};
        match request {
            Request::GetOutput { id, output } => {
                let output = Output::from_resource(&output);
                let object = data_init.init(id, output.as_ref().map(Output::downgrade));
                if let Some(output) = output {
                    let told = state.shown_by(&output);
                    let held = output.downgrade();
                    state.colour.outputs.push((object.downgrade(), held, told));
                }
            }
            Request::GetSurface { id, surface } => {
                let object = data_init.init(id, surface.downgrade());
                let taken = with_states(&surface, |states| {
                    states.data_map.insert_if_missing_threadsafe(Taken::default);
                    states.data_map.get::<Taken>().is_none_or(|taken| {
                        let mut held = taken.0.lock().unwrap_or_else(PoisonError::into_inner);
                        let other = held.as_ref().is_some_and(|held| held.upgrade().is_ok());
                        if !other {
                            *held = Some(object.downgrade());
                        }
                        other
                    })
                });
                if taken {
                    manager.post_error(
                        Error::SurfaceExists,
                        "this surface already has a color management object",
                    );
                    return;
                }
                let held = surface.downgrade();
                if !state
                    .colour
                    .surfaces
                    .iter()
                    .any(|each| each.surface == held)
                {
                    state.colour.surfaces.push(Surface {
                        drawn_as: Id::from_wayland_resource(&surface),
                        surface: held,
                        described: None,
                        id: Id::new(),
                    });
                }
            }
            Request::GetSurfaceFeedback { id, surface } => {
                let object = data_init.init(id, surface.downgrade());
                let told = state.preferred(&surface);
                state
                    .colour
                    .feedbacks
                    .push((object.downgrade(), surface.downgrade(), told));
            }
            Request::CreateIccCreator { obj } => {
                data_init.init(obj, ());
                manager.post_error(
                    Error::UnsupportedFeature,
                    "ICC profiles are not among the features offered",
                );
            }
            Request::CreateParametricCreator { obj } => {
                data_init.init(obj, Mutex::default());
            }
            Request::CreateWindowsScrgb { image_description } => {
                let made = Ok((Description::WINDOWS_SCRGB, state.colour.fresh()));
                image(data_init, image_description, made, false);
            }
            Request::CreateWindowsBt2100 { image_description } => {
                let made = Ok((Description::WINDOWS_BT2100, state.colour.fresh()));
                image(data_init, image_description, made, false);
            }
            Request::GetImageDescription {
                image_description, ..
            } => {
                // No protocol Solium speaks hands out a reference.
                let made = Err((Cause::Unsupported, "this refers to no image description"));
                image(data_init, image_description, made, false);
            }
            _ => {}
        }
    }
}

/// The `wp_color_management_surface_v1` a surface has, so a second one is
/// the protocol error it is.
#[derive(Debug, Default)]
struct Taken(Mutex<Option<Weak<WpColorManagementSurfaceV1>>>);

impl Dispatch<WpColorManagementOutputV1, Option<WeakOutput>> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        _object: &WpColorManagementOutputV1,
        request: wp_color_management_output_v1::Request,
        output: &Option<WeakOutput>,
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let wp_color_management_output_v1::Request::GetImageDescription { image_description } =
            request
        else {
            return;
        };
        // A monitor that went is still held for a while by others, so it is
        // asked for by its place in the space.
        let here = output
            .as_ref()
            .and_then(WeakOutput::upgrade)
            .filter(|output| state.space.outputs().any(|each| each == output));
        let made = match here {
            Some(output) => {
                let shown = state.shown_by(&output);
                Ok((shown, state.colour.identity(shown)))
            }
            None => Err((Cause::NoOutput, "this monitor is gone")),
        };
        image(data_init, image_description, made, true);
    }
}

impl Dispatch<WpColorManagementSurfaceV1, Weak<WlSurface>> for Solium {
    fn request(
        _state: &mut Self,
        _client: &Client,
        object: &WpColorManagementSurfaceV1,
        request: wp_color_management_surface_v1::Request,
        surface: &Weak<WlSurface>,
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        use wp_color_management_surface_v1::{Error, Request};
        let surface = surface.upgrade();
        let gone = || object.post_error(Error::Inert, "its surface is gone");
        match request {
            Request::SetImageDescription {
                image_description,
                render_intent,
            } => {
                let Ok(surface) = surface else {
                    return gone();
                };
                if render_intent != WEnum::Value(RenderIntent::Perceptual) {
                    object.post_error(Error::RenderIntent, "only the perceptual intent is offered");
                    return;
                }
                let Some(description) = image_description
                    .data::<Image>()
                    .and_then(|image| image.description)
                else {
                    object.post_error(
                        Error::ImageDescription,
                        "this image description is not ready",
                    );
                    return;
                };
                describe(&surface, Some(description));
            }
            Request::UnsetImageDescription => match surface {
                Ok(surface) => describe(&surface, None),
                Err(_) => gone(),
            },
            Request::Destroy => {
                if let Ok(surface) = surface {
                    describe(&surface, None);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WpColorManagementSurfaceFeedbackV1, Weak<WlSurface>> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        object: &WpColorManagementSurfaceFeedbackV1,
        request: wp_color_management_surface_feedback_v1::Request,
        surface: &Weak<WlSurface>,
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use wp_color_management_surface_feedback_v1::{Error, Request};
        // Every description here is parametric, so the two are one.
        let (Request::GetPreferred { image_description }
        | Request::GetPreferredParametric { image_description }) = request
        else {
            return;
        };
        let Ok(surface) = surface.upgrade() else {
            let made = Err((Cause::NoOutput, "its surface is gone"));
            image(data_init, image_description, made, false);
            object.post_error(Error::Inert, "its surface is gone");
            return;
        };
        let preferred = state.preferred(&surface);
        let made = Ok((preferred, state.colour.identity(preferred)));
        image(data_init, image_description, made, true);
    }
}

impl Dispatch<WpImageDescriptionCreatorIccV1, ()> for Solium {
    /// Never reached: making one is the error.
    fn request(
        _state: &mut Self,
        _client: &Client,
        _object: &WpImageDescriptionCreatorIccV1,
        request: wp_image_description_creator_icc_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wp_image_description_creator_icc_v1::Request::Create { image_description } = request
        {
            let made = Err((Cause::Unsupported, "ICC profiles are not supported"));
            image(data_init, image_description, made, false);
        }
    }
}

impl Dispatch<WpImageDescriptionCreatorParamsV1, Mutex<Params>> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        object: &WpImageDescriptionCreatorParamsV1,
        request: wp_image_description_creator_params_v1::Request,
        params: &Mutex<Params>,
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use wp_image_description_creator_params_v1::{Error, Request};
        let mut held = params.lock().unwrap_or_else(PoisonError::into_inner);
        let once = |was_set: bool| {
            if was_set {
                object.post_error(Error::AlreadySet, "this was set before");
            }
        };
        match request {
            Request::Create { image_description } => {
                let made = held.finish(object.version());
                let image_of = match made {
                    Ok(description) => Ok((description, state.colour.fresh())),
                    Err(_) => Err((Cause::Unsupported, "the parameters are in error")),
                };
                image(data_init, image_description, image_of, false);
                if let Err((error, why)) = made {
                    object.post_error(error, why);
                }
            }
            Request::SetTfNamed { tf } => match transfer(tf) {
                Some(transfer) => once(held.transfer.replace(transfer).is_some()),
                None => {
                    object.post_error(Error::InvalidTf, "this transfer function is not offered")
                }
            },
            Request::SetTfPower { eexp } => {
                if (10_000..=100_000).contains(&eexp) {
                    once(held.transfer.replace(Transfer::Power(eexp)).is_some());
                } else {
                    object.post_error(Error::InvalidTf, "an exponent is from 1.0 to 10.0");
                }
            }
            Request::SetPrimariesNamed { primaries: named } => match primaries(named) {
                Some(named) => once(held.primaries.replace(named).is_some()),
                None => object.post_error(
                    Error::InvalidPrimariesNamed,
                    "these primaries are not offered",
                ),
            },
            Request::SetPrimaries { .. } => object.post_error(
                Error::UnsupportedFeature,
                "primaries by coordinates are not among the features offered",
            ),
            Request::SetLuminances {
                min_lum,
                max_lum,
                reference_lum,
            } => {
                let over = |nits: u32| u64::from(nits) * 10_000 > u64::from(min_lum);
                if over(max_lum) && over(reference_lum) {
                    let light = Light {
                        min: min_lum,
                        max: max_lum,
                        reference: reference_lum,
                    };
                    once(held.light.replace(light).is_some());
                } else {
                    object.post_error(
                        Error::InvalidLuminance,
                        "the most and the reference must be over the least",
                    );
                }
            }
            Request::SetMasteringDisplayPrimaries {
                r_x,
                r_y,
                g_x,
                g_y,
                b_x,
                b_y,
                w_x,
                w_y,
            } => once(
                held.target_primaries
                    .replace([r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y])
                    .is_some(),
            ),
            Request::SetMasteringLuminance { min_lum, max_lum } => {
                if u64::from(max_lum) * 10_000 > u64::from(min_lum) {
                    once(held.target_light.replace((min_lum, max_lum)).is_some());
                } else {
                    object.post_error(Error::InvalidLuminance, "the most must be over the least");
                }
            }
            Request::SetMaxCll { max_cll } => once(held.max_cll.replace(max_cll).is_some()),
            Request::SetMaxFall { max_fall } => once(held.max_fall.replace(max_fall).is_some()),
            _ => {}
        }
    }
}

impl Dispatch<WpImageDescriptionV1, Image> for Solium {
    fn request(
        state: &mut Self,
        _client: &Client,
        object: &WpImageDescriptionV1,
        request: wp_image_description_v1::Request,
        held: &Image,
        _handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use wp_image_description_v1::{Error, Request};
        let Request::GetInformation { information } = request else {
            return;
        };
        let information = data_init.init(information, ());
        match held.description {
            None => object.post_error(Error::NotReady, "this image description is not ready"),
            Some(_) if !held.readable => {
                object.post_error(Error::NoInformation, "this one cannot be read back");
            }
            Some(description) => state.colour.asked.push((information, description)),
        }
    }
}

impl Dispatch<WpImageDescriptionInfoV1, ()> for Solium {
    /// It has no requests: `done` ends it.
    fn request(
        _state: &mut Self,
        _client: &Client,
        _object: &WpImageDescriptionInfoV1,
        _request: wp_image_description_info_v1::Request,
        (): &(),
        _handle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

pub(super) fn inform(to: &WpImageDescriptionInfoV1, description: &Description) {
    let own = description::millionths(description.primaries.coordinates());
    let [r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y] = own;
    to.primaries(r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y);
    to.primaries_named(match description.primaries {
        Named::Srgb => Primaries::Srgb,
        Named::Bt2020 => Primaries::Bt2020,
        Named::DisplayP3 => Primaries::DisplayP3,
    });
    match description.transfer {
        Transfer::GAMMA22 => to.tf_named(TransferFunction::Gamma22),
        Transfer::Power(by) => to.tf_power(by),
        Transfer::Compound => to.tf_named(TransferFunction::CompoundPower24),
        Transfer::Linear => to.tf_named(TransferFunction::ExtLinear),
        Transfer::Pq => to.tf_named(TransferFunction::St2084Pq),
    }
    let light = description.light;
    to.luminances(light.min, light.max, light.reference);
    let [r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y] = description.target_primaries.unwrap_or(own);
    to.target_primaries(r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y);
    let (least, most) = description.target_light.unwrap_or((light.min, light.max));
    to.target_luminance(least, most);
    if let Some(nits) = description.max_cll {
        to.target_max_cll(nits);
    }
    if let Some(nits) = description.max_fall {
        to.target_max_fall(nits);
    }
    to.done();
}
