use purloom_app::{
    render_device_chain, sample_chain, write_ui_snapshot, SNAPSHOT_HEIGHT, SNAPSHOT_WIDTH,
};
use purloom_gfx::rasterize;

#[test]
fn the_device_chain_snapshot_is_deterministic_and_full_size() {
    let mut model = sample_chain();
    let first = rasterize(&render_device_chain(&mut model)).unwrap();
    let second = rasterize(&render_device_chain(&mut model)).unwrap();
    assert_eq!(
        (first.width(), first.height()),
        (SNAPSHOT_WIDTH, SNAPSHOT_HEIGHT)
    );
    assert_eq!(first.encode_png().unwrap(), second.encode_png().unwrap());

    let dir = std::env::temp_dir().join(format!("purloom-ui-snapshot-{}", std::process::id()));
    let path = write_ui_snapshot(&dir).unwrap();
    assert_eq!(path, dir.join("device-chain.png"));
    assert_eq!(std::fs::read(&path).unwrap(), first.encode_png().unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_sample_chain_targets_only_controls_it_contains() {
    let model = sample_chain();
    for modulator in &model.modulators {
        for route_ref in &modulator.routes {
            let exists = model.cards.iter().any(|card| {
                card.controls.iter().any(|ctrl| {
                    ctrl.key == route_ref.target
                        && ctrl.routes.iter().any(|ring| ring.route == route_ref.route)
                })
            });
            assert!(
                exists,
                "{} targets missing route {:?}",
                modulator.name, route_ref
            );
        }
    }
}
