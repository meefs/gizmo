# egui-baseview
![Test](https://github.com/BillyDM/egui-baseview/workflows/Rust/badge.svg)
[![License](https://img.shields.io/crates/l/egui-baseview.svg)](https://github.com/BillyDM/egui-baseview/blob/main/LICENSE)

A [`baseview`](https://github.com/RustAudio/baseview) backend for [`egui`](https://github.com/emilk/egui).

<div align="center">
    <img src="screenshot.png">
</div>

## Audio Plugins

This backend is officially supported by [`nih-plug`](https://github.com/robbert-vdh/nih-plug). The nih-plug example plugin can be found [here](https://github.com/robbert-vdh/nih-plug/tree/master/plugins/examples/gain_gui_egui).

There is also an (outdated) vst2 example plugin [here](https://github.com/DGriffin91/egui_baseview_test_vst2).

## Prerequisites

### Linux

Install dependencies, e.g.,

```sh
sudo apt-get install libx11-dev libxcursor-dev libxcb-dri2-0-dev libxcb-icccm4-dev libx11-xcb-dev mesa-common-dev libgl1-mesa-dev libglu1-mesa-dev
```


## Vendored copy

This is egui-baseview at commit ec70c3fe, kept in this repository with changes for
editors that are resized by a grip. egui's zoom factor is honoured. The screen rectangle and pointer positions
are given to egui in zoomed points, and the frame is drawn at egui's own pixels per point
(native times zoom), so an editor can scale its whole UI to the window with
`Context::set_zoom_factor`. Upstream draws at the native pixels per point and ignores the zoom.

Keeping the grip under the pointer while the window is resized is the kit's job
(`zerosize_ui::window::apply_zoom`). The window here only keeps the pointer's position when the
pointer leaves it, so that a button released outside is still reported. On Linux, as on macOS, a
text field that becomes active takes the keyboard focus (see `vendor/baseview`).

Ported to egui 0.37. The `wgpu` feature, which the plugin does not use, is not built or tested:
only its texture upload was ported, and it still asks for `wgpu` 24. The update callback is given
the root `Ui`, and egui's own `run_ui` runs the passes. egui learns the modifiers from
`Event::ModifiersChanged`, which the window pushes when they change. An `InnerSize` viewport
command counts in egui's zoomed points, as with winit, and the last one of a frame wins.
