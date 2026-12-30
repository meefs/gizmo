# Training of RANDOM

RANDOM plays what a small neural network makes up. It was trained on sounds that a search found on the emulated instrument itself, by listening to thousands of them. The network and the training come from [randomize](https://github.com/zerosize-audio/randomize). What belongs to the Fizmo is here:

| File | What it is |
|---|---|
| `param_manifest.json` | The parameters that RANDOM sets, written by the harness from `crates/gizmo-plugin/src/igfx_map.rs` |
| `profile.toml` | What the training has to know about them |
| `crates/gizmo-plugin/examples/igfx_harness.rs` | Plays patches through the plugin's own path, as a preset sent to the operating system |

You need your own operating system file, see the main README. It is read from `private-os/os/fizmo.img`, or from the path in `SYNTH_FW_PATH`. Nothing of it gets into the network's file.

```bash
cargo build --release -p gizmo-plugin --example igfx_harness
target/release/examples/igfx_harness --write-manifest igfx/param_manifest.json
export PYTHONPATH=<randomize>/training
python -m randomizer check
python -m randomizer search --seconds 3600
```

The other steps are in the README of randomize. A change to the parameter list means training again; the plugin does not load a model for another list.
