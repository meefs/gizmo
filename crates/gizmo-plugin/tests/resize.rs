//! A resize inside a frame, and a drag of the grip past the window's edge, through the editor's own
//! scaling. The screen is given once before the frame, as the window gives it.

use std::sync::Arc;

use gizmo_plugin::params::{DESIGN, WINDOW};
use gizmo_plugin::scale;
use nih_plug::params::persist::PersistentField;
use nih_plug_egui::EguiState;
use nih_plug_egui::egui::{self, Event, PointerButton, Pos2, Rect, Vec2, ViewportCommand, vec2};
use zerosize_ui::window;

/// The window's input for a frame: its size as it is before the frame, in zoomed points.
fn input(ctx: &egui::Context, ppp: f32, size: (u32, u32), events: Vec<Event>) -> egui::RawInput {
    let viewport = egui::ViewportInfo {
        native_pixels_per_point: Some(ppp),
        ..Default::default()
    };
    let screen = vec2(size.0 as f32, size.1 as f32) / ctx.zoom_factor();
    egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
        viewports: std::iter::once((egui::ViewportId::ROOT, viewport)).collect(),
        events,
        ..Default::default()
    }
}

fn resize(state: &Arc<EguiState>, (w, h): (u32, u32)) {
    state.set(Arc::into_inner(EguiState::from_size(w, h)).unwrap());
}

#[test]
fn a_resize_inside_a_frame_is_laid_out_for_the_new_window() {
    for ppp in [1.0, 2.0] {
        let ctx = egui::Context::default();
        let state = EguiState::from_size(WINDOW.0, WINDOW.1);
        // The last is not the design's shape, as a host may make it.
        let sizes = [800, 800, 1000, 1100, 880, 768, 800].map(|w| (w, w * 3 / 4));
        for size in sizes.into_iter().chain([(1000, 800)]) {
            let mut wanted = Some(size);
            let mut laid_out = Vec2::ZERO;
            let out = ctx.run_ui(input(&ctx, ppp, state.size(), vec![]), |ui| {
                // As `nih_plug_egui` does once the host has agreed, at the start of a pass.
                if let Some(size) = wanted.take() {
                    resize(&state, size);
                }
                scale::apply_zoom(ui.ctx(), &state);
                laid_out = ui.ctx().content_rect().size();
            });
            let pixels = laid_out * out.pixels_per_point;
            let asked = out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .rev()
                .find_map(|c| match c {
                    ViewportCommand::InnerSize(s) => Some(*s * ctx.zoom_factor()),
                    _ => None,
                });
            out.drop_without_applying_deltas();

            let design = vec2(DESIGN.0 as f32, DESIGN.1 as f32);
            let window = vec2(size.0 as f32, size.1 as f32);
            assert!(
                size.0 * 3 != size.1 * 4 || (laid_out - design).length() < 0.1,
                "{size:?} at {ppp}x: laid out {laid_out:?} points"
            );
            assert!(
                (pixels - window * ppp).length() < 0.1,
                "{size:?} at {ppp}x: laid out {pixels:?} pixels"
            );
            // Whatever size the window is told to be is the one it has.
            if let Some(asked) = asked {
                assert!((asked - window).length() < 0.1, "{size:?}: asked {asked:?}");
            }
        }
    }
}

#[test]
fn a_drag_of_the_grip_goes_on_outside_the_window_until_the_release() {
    let ctx = egui::Context::default();
    let state = EguiState::from_size(WINDOW.0, WINDOW.1);
    // The grip as `scale::grip` draws it, with what it asks for, which the state keeps to itself.
    let frame = |events: Vec<Event>| {
        let mut request = None;
        let mut down = false;
        let out = ctx.run_ui(input(&ctx, 1.0, state.size(), events), |ui| {
            scale::apply_zoom(ui.ctx(), &state);
            let grip = window::resize_grip(ui, state.size(), DESIGN, scale::DEFAULT_SCALE);
            request = grip.request.or(request);
            down = ui.input(|i| i.pointer.primary_down());
        });
        out.drop_without_applying_deltas();
        if let Some(size) = request {
            resize(&state, size);
        }
        down
    };
    // Positions in window points, which the window divides by the zoom.
    let at = |x: f32, y: f32| Pos2::new(x, y) / ctx.zoom_factor();
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    };

    frame(vec![]);
    frame(vec![]);
    frame(vec![Event::PointerMoved(at(795.0, 595.0))]);
    frame(vec![button(at(795.0, 595.0), true)]);
    // The window's edge is passed, which macOS reports even with the button held.
    for (x, y) in [(900.0, 675.0), (1100.0, 825.0)] {
        assert!(frame(vec![
            Event::PointerGone,
            Event::PointerMoved(at(x, y))
        ]));
    }
    assert!(state.size().0 > 1000, "grown to {:?}", state.size());
    // And back in, smaller than at the start.
    frame(vec![Event::PointerMoved(at(770.0, 578.0))]);
    assert!(state.size().0 < WINDOW.0, "shrunk to {:?}", state.size());

    frame(vec![Event::PointerGone]);
    assert!(!frame(vec![button(at(2000.0, 1500.0), false)]));
    let settled = state.size();
    frame(vec![Event::PointerMoved(at(1200.0, 900.0))]);
    assert_eq!(state.size(), settled, "the drag had ended");
}
