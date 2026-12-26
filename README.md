# Purloom Studio

Purloom Studio is a desktop digital audio workstation written in Rust. It brings audio and MIDI editing, device routing, mixing and offline rendering into one workspace. Windows is the primary target, with development also underway for macOS and Linux.

## Project history

The maintainer recalls planning Purloom around July or August 2026 and starting development in September. The surviving Git history begins on **2 November 2026**. This repository was created in December to bring that private development history into a repository for open-source work. It preserves authorship, author and commit dates, and merge relationships.

We removed internal notes and third-party design references, replaced private addresses and machine names, and made the Windows packaging path portable. These changes generated new commit IDs. Some documentation-only commits now have no file changes. References to earlier commit IDs and pull requests refer to the original private repository.

## Studio preview

Purloom rendered these views of its built-in demo with the `ui-snapshot` command. Select a picture to see it at full resolution.

[![Arrangement with audio clips, MIDI notes and the device chain in the Day theme](docs/screenshots/arrange.png)](docs/screenshots/arrange.png)

| Mixer · Night | Piano roll · Tide | Device graph · Frost |
| --- | --- | --- |
| [![Track levels and sends](docs/screenshots/mixer.png)](docs/screenshots/mixer.png) | [![MIDI notes and velocities](docs/screenshots/edit.png)](docs/screenshots/edit.png) | [![Synthesizer routing](docs/screenshots/graph.png)](docs/screenshots/graph.png) |

<details>
<summary>Reproduce the screenshots</summary>

```sh
cargo build --locked -p purloom-app --bin purloom
cargo run --locked -p purloom-app --bin purloom -- ui-snapshot arrange.png --cpu --width 1600 --height 1000 --view arrange --theme day
cargo run --locked -p purloom-app --bin purloom -- ui-snapshot mixer.png --cpu --width 1600 --height 1000 --view mix --theme night
cargo run --locked -p purloom-app --bin purloom -- ui-snapshot edit.png --cpu --width 1600 --height 1000 --view edit --theme tide
cargo run --locked -p purloom-app --bin purloom -- ui-snapshot graph.png --cpu --width 1600 --height 1000 --graph --theme frost
```

</details>

## How a song reaches the speakers

The editor records each arrangement change as an undoable command. The engine compiles the project into a processing graph. The graph can run during playback or feed the offline WAV exporter. The plugin host handles CLAP and VST3 plugins, including scanning and worker supervision.

```mermaid
flowchart TD
    UI[Desktop editor] --> Studio[Studio]
    CLI[Command line] --> Studio
    Studio --> Project[Project and undo history]
    Project --> Engine[Audio engine]
    Devices[Devices and DSP] --> Engine
    Plugins[Plugin host] --> Engine
    Engine --> Audio[Playback]
    Engine --> WAV[WAV export]
```

## Build and try it

The workspace pins Rust 1.85.1. Cargo defaults to silent audio for development. The example creates a sample song, inspects it and renders it to a WAV file without a hardware audio device. Use fresh paths for the sample and the export.

```sh
cargo build --locked --workspace
cargo run --locked -p purloom-app --bin purloom -- sample-project sample-song
cargo run --locked -p purloom-app --bin purloom -- inspect sample-song --json --compile
cargo run --locked -p purloom-app --bin purloom -- export sample-song sample.wav --format f32 --json
```

Run `cargo run --locked -p purloom-app --bin purloom` to open the desktop app. On Linux, hardware audio support requires ALSA development headers and the `linux-audio` feature.

## Verification

```sh
cargo check --locked --workspace --all-targets
cargo test --locked -p purloom-core --lib
```

Some repository governance tests refer to design and research documents that remain private. Those checks require the original internal materials.

## License

Purloom Studio is licensed under the [GNU General Public License, version 3 only](LICENSE) (`GPL-3.0-only`). No additional module exceptions apply. Third-party dependencies and fonts retain their own licenses.

Geist and Geist Mono are copyright 2024 The Geist Project Authors. Instrument Serif is copyright 2022 The Instrument Serif Project Authors. The bundled fonts use the [SIL Open Font License 1.1](crates/purloom-ui-core/fonts/OFL.txt).
