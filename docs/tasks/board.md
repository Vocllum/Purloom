# Studio development status

The current build has 14 workspace crates. It builds on the earlier `lotus/r2-progression` integration. The original task log stays private. This page tracks work that can be checked in this repository.

## Ready to review

- Insert a device at a specific position in the chain, cancel the insertion, or change tracks while the menu is open.
- Adjust track gain from the mixer or inspector and undo individual edits.
- Navigate between devices and check that keyboard focus returns to the mixer.
- Close and reopen the browser to check that it remembers the active category, search text and scroll position.

The [studio preview](../../README.md#studio-preview) shows the arrangement, mixer, piano roll and device graph. The examples use the built-in demo.

## Verification

Build the worker before running the plugin export tests. Run the window tests in a desktop session.

```sh
cargo build --locked -p purloom-plugin-host --bin purloom-plugin-worker
cargo test --locked -p purloom-app --test ui_craft_gate
cargo test --locked -p purloom-app --test e2e_v2_suite -- --test-threads=1
```

## Before distributing binaries

- Include the [source license](../../LICENSE) and provide corresponding source for the distributed version.
- Complete the third-party notice review, including fonts and plugin interfaces.
- Separate checks for internal design and research records from checks that a contributor can reproduce with this repository alone.
