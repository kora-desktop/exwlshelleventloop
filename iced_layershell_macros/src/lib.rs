use darling::{
    FromDeriveInput, FromMeta,
    ast::{Data, NestedMeta},
    util::{Flag, Ignored},
};
use proc_macro2::TokenStream as TokenStream2;
use syn::{DeriveInput, Generics, Ident, Variant, Visibility};

use quote::quote;

/// to_layer_message is to convert a normal enum to the enum usable in iced_layershell
/// It impl the try_into trait for the enum and make it can be convert to the actions in
/// layershell.
///
/// It will automatic add the fields which match the actions in iced_layershell
#[manyhow::manyhow]
#[proc_macro_attribute]
pub fn to_layer_message(attr: TokenStream2, input: TokenStream2) -> manyhow::Result<TokenStream2> {
    let meta = NestedMeta::parse_meta_list(attr)?;

    let ToLayerMessageAttr { multi } = ToLayerMessageAttr::from_list(&meta)?;

    let is_multi = multi.is_present();

    let derive_input = syn::parse2::<DeriveInput>(input)?;
    let attrs = &derive_input.attrs;
    let MessageEnum {
        vis,
        ident,
        generics,
        data,
    } = MessageEnum::from_derive_input(&derive_input)?;

    let (impl_gen, ty_gen, where_gen) = generics.split_for_impl();
    let variants = data.take_enum().unwrap();

    let (additional_variants, impl_quote) = match is_multi {
        true => {
            let additional_variants = quote! {
                AnchorChange{id: iced_layershell::reexport::IcedId, anchor: iced_layershell::reexport::Anchor},
                SetInputRegion{ id: iced_layershell::reexport::IcedId, callback: iced_layershell::actions::ActionCallback },
                SetBlurRegion{ id: iced_layershell::reexport::IcedId, callback: iced_layershell::actions::ActionCallback, radii: Vec<[u32; 4]>, geometry: Vec<(f32, f32, f32, f32)>, opacity: Vec<f32> },
                SetAdaptiveForegroundRegion{ id: iced_layershell::reexport::IcedId, callback: iced_layershell::actions::ActionCallback },
                AnchorSizeChange{id: iced_layershell::reexport::IcedId, anchor:iced_layershell::reexport::Anchor, size: (u32, u32)},
                LayerChange{id: iced_layershell::reexport::IcedId, layer:iced_layershell::reexport::Layer},
                /// Margin: top, left, bottom, right
                MarginChange{id: iced_layershell::reexport::IcedId, margin: (i32, i32, i32, i32)},
                SizeChange{id: iced_layershell::reexport::IcedId, size: (u32, u32)},
                /// Corner radius: [top_left, top_right, bottom_right, bottom_left] or None to unset
                CornerRadiusChange{id: iced_layershell::reexport::IcedId, radii: Option<[u32; 4]>},
                TransitionChange{id: iced_layershell::reexport::IcedId, transition: iced_layershell::reexport::LayerTransition},
                /// Ask the compositor for keyboard focus on this surface. One-shot
                /// and advisory; a layer surface otherwise only gets focus on a click.
                RequestFocus{id: iced_layershell::reexport::IcedId},
                /// Arm click-outside dismiss on this surface: the compositor then delivers
                /// one `iced::Event::Dismiss` when the user clicks or taps outside it,
                /// the bare desktop included.
                ArmDismiss{id: iced_layershell::reexport::IcedId},
                /// Disarm click-outside dismiss on this surface.
                DisarmDismiss{id: iced_layershell::reexport::IcedId},
                /// Position the surface vertically within its output's usable area:
                /// top edge at `usable_top + round(fraction * usable_height) + offset`,
                /// clamped to at least `min_margin` below the usable top. Maintained
                /// across relayouts by the compositor.
                SetVerticalPlacement{id: iced_layershell::reexport::IcedId, fraction: f64, offset: i32, min_margin: i32},
                /// Clear compositor-side vertical placement, reverting to standard positioning.
                UnsetVerticalPlacement{id: iced_layershell::reexport::IcedId},
                /// Cap the surface height to `max(round(fraction * usable_height), min_height)` px.
                SetMaxHeight{id: iced_layershell::reexport::IcedId, fraction: f64, min_height: i32},
                /// Clear the compositor-side height cap.
                UnsetMaxHeight{id: iced_layershell::reexport::IcedId},
                /// Opt the surface into the compositor-drawn edge resize sash (width bounds in px, max 0 = full output).
                SetEdgeResize{id: iced_layershell::reexport::IcedId, min_width: i32, max_width: i32},
                /// Disable the compositor-drawn edge resize for the surface.
                UnsetEdgeResize{id: iced_layershell::reexport::IcedId},
                ExclusiveZoneChange{id: iced_layershell::reexport::IcedId, zone_size: i32},
                /// The edge the exclusive zone is taken from; empty lets the anchors imply it.
                ExclusiveEdgeChange{id: iced_layershell::reexport::IcedId, edge: iced_layershell::reexport::Anchor},
                KeyboardInteractivityChange{id: iced_layershell::reexport::IcedId, interactivity: iced_layershell::reexport::KeyboardInteractivity},
                VirtualKeyboardPressed {
                    time: u32,
                    key: u32,
                },
                NewLayerShell { settings: iced_layershell::reexport::NewLayerShellSettings, id: iced_layershell::reexport::IcedId },
                NewBaseWindow { settings: iced_layershell::actions::IcedXdgWindowSettings, id: iced_layershell::reexport::IcedId },
                NewPopUp { settings: iced_layershell::actions::IcedNewPopupSettings, id: iced_layershell::reexport::IcedId },
                NewMenu { settings: iced_layershell::actions::IcedNewMenuSettings, id: iced_layershell::reexport::IcedId },
                NewInputPanel { settings: iced_layershell::reexport::NewInputPanelSettings, id: iced_layershell::reexport::IcedId },
                /// Enable/disable a keyboard-shortcuts inhibitor for the surface so it
                /// receives all keys (incl. compositor shortcuts like Alt+Tab) directly.
                KeyboardShortcutsInhibitChange{id: iced_layershell::reexport::IcedId, enabled: bool},
                /// Leave the surface out of screen captures while it stays on screen, or put it back.
                CaptureExcludedChange{id: iced_layershell::reexport::IcedId, excluded: bool},
                RemoveWindow(iced_layershell::reexport::IcedId),
                ForgetLastOutput,
                /// Redraw the icon of the drag in flight (see `LayershellCustomAction::DragIconChange`).
                DragIconChange(iced_layershell::actions::DragIcon),
                /// Hide the window without destroying it (uses layer_surface_visibility protocol)
                HideWindow(iced_layershell::reexport::IcedId),
                /// Show the window if it was previously hidden
                ShowWindow(iced_layershell::reexport::IcedId),
                /// Put this layer surface in a Kora workspace, shown only while that
                /// workspace is on screen (`kora_workspace_realm_v1` v2; machine-plane
                /// clients only).
                AssignRealm{id: iced_layershell::reexport::IcedId, workspace: String},
                /// Name the part of this surface that stands for a window, where the
                /// compositor may send it as it is minimized; `None` takes it back.
                SetToplevelRectangle{id: iced_layershell::reexport::IcedId, toplevel: u32, rectangle: Option<iced_layershell::reexport::core::Rectangle<i32>>},
                ToplevelAction(iced_layershell::actions::ToplevelAction),
                ScreencopyAction(iced_layershell::actions::ScreencopyAction),
                WorkspaceAction(iced_layershell::actions::WorkspaceAction),
            };

            let impl_quote = quote! {
                impl #impl_gen #ident #ty_gen #where_gen {
                    fn layershell_open(settings: iced_layershell::reexport::NewLayerShellSettings) -> (iced_layershell::reexport::IcedId, iced_layershell::reexport::Task<Self>) {
                        let id = iced_layershell::reexport::IcedId::unique();
                        (
                            id,
                            iced_layershell::reexport::Task::done(Self::NewLayerShell { settings, id })
                        )

                    }
                    fn popup_open(settings: iced_layershell::actions::IcedNewPopupSettings) -> (iced_layershell::reexport::IcedId, iced_layershell::reexport::Task<Self>) {
                        let id = iced_layershell::reexport::IcedId::unique();
                        (
                            id,
                            iced_layershell::reexport::Task::done(Self::NewPopUp { settings, id })
                        )

                    }
                    fn base_window_open(settings: iced_layershell::actions::IcedXdgWindowSettings) -> (iced_layershell::reexport::IcedId, iced_layershell::reexport::Task<Self>) {
                        let id = iced_layershell::reexport::IcedId::unique();
                        (
                            id,
                            iced_layershell::reexport::Task::done(Self::NewBaseWindow { settings, id })
                        )

                    }
                    fn menu_open(settings: iced_layershell::actions::IcedNewMenuSettings) -> (iced_layershell::reexport::IcedId, iced_layershell::reexport::Task<Self>) {
                        let id = iced_layershell::reexport::IcedId::unique();
                        (
                            id,
                            iced_layershell::reexport::Task::done(Self::NewMenu { settings, id })
                        )

                    }
                }
                impl #impl_gen TryInto<iced_layershell::actions::LayershellCustomActionWithId> for #ident #ty_gen #where_gen {
                    type Error = Self;

                    fn try_into(self) -> Result<iced_layershell::actions::LayershellCustomActionWithId, Self::Error> {
                        use iced_layershell::actions::LayershellCustomAction;
                        use iced_layershell::actions::LayershellCustomActionWithId;

                        match self {
                            Self::SetInputRegion{ id, callback } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::SetInputRegion(callback))),
                            Self::SetBlurRegion{ id, callback, radii, geometry, opacity } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::SetBlurRegion{ callback, radii, geometry, opacity })),
                            Self::SetAdaptiveForegroundRegion{ id, callback } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::SetAdaptiveForegroundRegion{ callback })),
                            Self::AnchorChange { id, anchor } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::AnchorChange(anchor))),
                            Self::AnchorSizeChange { id, anchor, size } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::AnchorSizeChange(anchor, size))),
                            Self::LayerChange { id, layer } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::LayerChange(layer))),
                            Self::MarginChange { id, margin } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::MarginChange(margin))),
                            Self::SizeChange { id, size } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::SizeChange(size))),
                            Self::CornerRadiusChange { id, radii } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::CornerRadiusChange(radii))),
                            Self::TransitionChange { id, transition } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::TransitionChange(transition))),
                            Self::RequestFocus { id } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::RequestFocus)),
                            Self::ArmDismiss { id } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::ArmDismiss)),
                            Self::DisarmDismiss { id } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::DisarmDismiss)),
                            Self::SetVerticalPlacement { id, fraction, offset, min_margin } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::SetVerticalPlacement { fraction, offset, min_margin })),
                            Self::UnsetVerticalPlacement { id } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::UnsetVerticalPlacement)),
                            Self::SetMaxHeight { id, fraction, min_height } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::SetMaxHeight { fraction, min_height })),
                            Self::UnsetMaxHeight { id } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::UnsetMaxHeight)),
                            Self::SetEdgeResize { id, min_width, max_width } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::SetEdgeResize { min_width, max_width })),
                            Self::UnsetEdgeResize { id } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::UnsetEdgeResize)),
                            Self::ExclusiveZoneChange { id, zone_size } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::ExclusiveZoneChange(zone_size))),
                            Self::ExclusiveEdgeChange { id, edge } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::ExclusiveEdgeChange(edge))),
                            Self::KeyboardInteractivityChange { id, interactivity } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::KeyboardInteractivityChange(interactivity))),
                            Self::VirtualKeyboardPressed { time, key } => Ok(LayershellCustomActionWithId::new(
                                None,
                                LayershellCustomAction::VirtualKeyboardPressed { time, key })
                            ),
                            Self::NewLayerShell {settings, id } => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::NewLayerShell { settings, id })),
                            Self::NewBaseWindow {settings, id } => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::NewBaseWindow { settings, id })),
                            Self::NewPopUp { settings, id } => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::NewPopUp { settings, id })),
                            Self::NewMenu { settings, id } =>  Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::NewMenu {settings, id })),
                            Self::NewInputPanel {settings, id } => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::NewInputPanel { settings, id })),
                            Self::KeyboardShortcutsInhibitChange { id, enabled } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::KeyboardShortcutsInhibitChange(enabled))),
                            Self::CaptureExcludedChange { id, excluded } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::CaptureExcludedChange(excluded))),
                            Self::RemoveWindow(id) => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::RemoveWindow)),
                            Self::ForgetLastOutput => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::ForgetLastOutput)),
                            Self::DragIconChange(icon) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::DragIconChange(icon))),
                            Self::HideWindow(id) => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::HideWindow)),
                            Self::ShowWindow(id) => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::ShowWindow)),
                            Self::AssignRealm{ id, workspace } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::AssignRealm { workspace })),
                            Self::SetToplevelRectangle{ id, toplevel, rectangle } => Ok(LayershellCustomActionWithId::new(Some(id), LayershellCustomAction::SetToplevelRectangle { toplevel, rectangle })),
                            Self::ToplevelAction(action) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::ToplevelAction(action))),
                            Self::ScreencopyAction(action) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::ScreencopyAction(action))),
                            Self::WorkspaceAction(action) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::WorkspaceAction(action))),
                            _ => Err(self)
                        }
                    }
                }
            };
            (additional_variants, impl_quote)
        }
        false => {
            let additional_variants = quote! {
                AnchorChange(iced_layershell::reexport::Anchor),
                SetInputRegion(iced_layershell::actions::ActionCallback),
                SetBlurRegion{ callback: iced_layershell::actions::ActionCallback, radii: Vec<[u32; 4]>, geometry: Vec<(f32, f32, f32, f32)>, opacity: Vec<f32> },
                SetAdaptiveForegroundRegion{ callback: iced_layershell::actions::ActionCallback },
                // Ancher and Size (width, height)
                AnchorSizeChange(iced_layershell::reexport::Anchor, (u32, u32)),
                LayerChange(iced_layershell::reexport::Layer),
                /// Margin: top, left, bottom, right
                MarginChange((i32, i32, i32, i32)),
                SizeChange((u32, u32)),
                /// Corner radius: [top_left, top_right, bottom_right, bottom_left] or None to unset
                CornerRadiusChange(Option<[u32; 4]>),
                TransitionChange(iced_layershell::reexport::LayerTransition),
                /// Ask the compositor for keyboard focus on this surface. One-shot
                /// and advisory; a layer surface otherwise only gets focus on a click.
                RequestFocus,
                /// Position the surface vertically within its output's usable area:
                /// top edge at `usable_top + round(fraction * usable_height) + offset`,
                /// clamped to at least `min_margin` below the usable top. Maintained
                /// across relayouts by the compositor.
                SetVerticalPlacement{ fraction: f64, offset: i32, min_margin: i32 },
                /// Clear compositor-side vertical placement, reverting to standard positioning.
                UnsetVerticalPlacement,
                /// Cap the surface height to `max(round(fraction * usable_height), min_height)` px.
                SetMaxHeight{ fraction: f64, min_height: i32 },
                /// Clear the compositor-side height cap.
                UnsetMaxHeight,
                /// Opt the surface into the compositor-drawn edge resize sash (width bounds in px, max 0 = full output).
                SetEdgeResize{ min_width: i32, max_width: i32 },
                /// Disable the compositor-drawn edge resize for the surface.
                UnsetEdgeResize,
                ExclusiveZoneChange(i32),
                /// The edge the exclusive zone is taken from; empty lets the anchors imply it.
                ExclusiveEdgeChange(iced_layershell::reexport::Anchor),
                KeyboardInteractivityChange(iced_layershell::reexport::KeyboardInteractivity),
                VirtualKeyboardPressed {
                    time: u32,
                    key: u32,
                },
                /// Hide the window without destroying it (uses layer_surface_visibility protocol)
                HideWindow,
                /// Show the window if it was previously hidden
                ShowWindow,
                /// Put this layer surface in a Kora workspace (see the multi form).
                AssignRealm{workspace: String},
                /// Name the part of this surface that stands for a window (see the multi form).
                SetToplevelRectangle{toplevel: u32, rectangle: Option<iced_layershell::reexport::core::Rectangle<i32>>},
                /// Forget which output the surface was last on so it follows the cursor
                ForgetLastOutput,
                /// Redraw the icon of the drag in flight (see `LayershellCustomAction::DragIconChange`).
                DragIconChange(iced_layershell::actions::DragIcon),
                /// Arm click-outside dismiss: once armed, the compositor delivers an
                /// `iced::Event::Dismiss` when the user clicks/taps outside this
                /// surface's dismiss group.
                ArmDismiss,
                /// Disarm click-outside dismiss.
                DisarmDismiss,
                /// Opt the dismiss controller out of dismissing on clicks that land
                /// on other layer-shell surfaces (panels, docks). Clicks on app
                /// content / the desktop still dismiss. Needs dismiss protocol v2.
                SetDismissIgnoreLayerClicks,
                /// Enable/disable a keyboard-shortcuts inhibitor for the surface so it
                /// receives all keys (incl. compositor shortcuts like Alt+Tab) directly.
                KeyboardShortcutsInhibitChange(bool),
                /// Leave the surface out of screen captures while it stays on screen, or put it back.
                CaptureExcludedChange(bool),
                ToplevelAction(iced_layershell::actions::ToplevelAction),
                ScreencopyAction(iced_layershell::actions::ScreencopyAction),
                WorkspaceAction(iced_layershell::actions::WorkspaceAction),
            };
            let impl_quote = quote! {
                impl #impl_gen TryInto<iced_layershell::actions::LayershellCustomActionWithId> for #ident #ty_gen #where_gen {
                    type Error = Self;

                    fn try_into(self) -> Result<iced_layershell::actions::LayershellCustomActionWithId, Self::Error> {
                        use iced_layershell::actions::LayershellCustomAction;
                        use iced_layershell::actions::LayershellCustomActionWithId;

                        match self {
                            Self::SetInputRegion(callback) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::SetInputRegion(callback))),
                            Self::SetBlurRegion{ callback, radii, geometry, opacity } => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::SetBlurRegion{ callback, radii, geometry, opacity })),
                            Self::SetAdaptiveForegroundRegion{ callback } => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::SetAdaptiveForegroundRegion{ callback })),
                            Self::AnchorChange(anchor) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::AnchorChange(anchor))),
                            Self::AnchorSizeChange(anchor, size) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::AnchorSizeChange(anchor, size))),
                            Self::LayerChange(layer) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::LayerChange(layer))),

                            Self::MarginChange(margin) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::MarginChange(margin))),
                            Self::SizeChange(size) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::SizeChange(size))),
                            Self::CornerRadiusChange(radii) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::CornerRadiusChange(radii))),
                            Self::TransitionChange(transition) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::TransitionChange(transition))),
                            Self::RequestFocus => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::RequestFocus)),
                            Self::SetVerticalPlacement { fraction, offset, min_margin } => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::SetVerticalPlacement { fraction, offset, min_margin })),
                            Self::UnsetVerticalPlacement => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::UnsetVerticalPlacement)),
                            Self::SetMaxHeight { fraction, min_height } => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::SetMaxHeight { fraction, min_height })),
                            Self::UnsetMaxHeight => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::UnsetMaxHeight)),
                            Self::SetEdgeResize { min_width, max_width } => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::SetEdgeResize { min_width, max_width })),
                            Self::UnsetEdgeResize => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::UnsetEdgeResize)),
                            Self::ExclusiveZoneChange(zone_size) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::ExclusiveZoneChange(zone_size))),
                            Self::ExclusiveEdgeChange(edge) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::ExclusiveEdgeChange(edge))),
                            Self::KeyboardInteractivityChange(interactivity) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::KeyboardInteractivityChange(interactivity))),
                            Self::VirtualKeyboardPressed { time, key } => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::VirtualKeyboardPressed {
                                time,
                                key
                            })),
                            Self::HideWindow => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::HideWindow)),
                            Self::ShowWindow => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::ShowWindow)),
                            Self::AssignRealm{ workspace } => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::AssignRealm { workspace })),
                            Self::SetToplevelRectangle{ toplevel, rectangle } => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::SetToplevelRectangle { toplevel, rectangle })),
                            Self::ForgetLastOutput => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::ForgetLastOutput)),
                            Self::DragIconChange(icon) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::DragIconChange(icon))),
                            Self::ArmDismiss => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::ArmDismiss)),
                            Self::DisarmDismiss => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::DisarmDismiss)),
                            Self::SetDismissIgnoreLayerClicks => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::SetDismissIgnoreLayerClicks)),
                            Self::KeyboardShortcutsInhibitChange(enabled) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::KeyboardShortcutsInhibitChange(enabled))),
                            Self::CaptureExcludedChange(excluded) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::CaptureExcludedChange(excluded))),
                            Self::ToplevelAction(action) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::ToplevelAction(action))),
                            Self::ScreencopyAction(action) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::ScreencopyAction(action))),
                            Self::WorkspaceAction(action) => Ok(LayershellCustomActionWithId::new(None, LayershellCustomAction::WorkspaceAction(action))),
                            _ => Err(self)
                        }
                    }
                }
            };

            (additional_variants, impl_quote)
        }
    };

    Ok(quote! {
        #(#attrs)*
        #vis enum #ident #ty_gen #where_gen {
            #(#variants,)*
            #additional_variants
        }

        #impl_quote
    })
}

#[derive(FromMeta)]
struct ToLayerMessageAttr {
    multi: Flag,
}

#[derive(FromDeriveInput)]
#[darling(supports(enum_any))]
struct MessageEnum {
    vis: Visibility,
    ident: Ident,
    generics: Generics,
    data: Data<Variant, Ignored>,
}
