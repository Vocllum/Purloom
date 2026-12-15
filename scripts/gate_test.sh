#!/usr/bin/env bash
set -uo pipefail

gate="$(cd "$(dirname "$0")" && pwd)/gate.sh"
tmp_base="$(CDPATH= cd -- "${TMPDIR:-/tmp}" && pwd -P)" || exit 2
work="$(mktemp -d "$tmp_base/lotus-gate-test.XXXXXX")" || exit 2
trap 'rm -rf "$work"' EXIT

stubs="$work/stubs"
repo="$work/repo"
caller_config="$work/caller-config"
mkdir -p "$stubs" "$repo" "$work/home" "$work/tmp" "$caller_config/purloom"
printf '%s\n' 'caller settings' > "$work/sentinel"

cat > "$stubs/cargo" << 'EOF'
#!/usr/bin/env bash
printf '%s|%s\n' "$*" "${RUSTFLAGS:-unset}" >> "$STUB_LOG"
printf '%s|%s|%s|%s\n' "${PURLOOM_AUDIO:-unset}" "${DISPLAY:-unset}" "${WAYLAND_DISPLAY:-unset}" "${WAYLAND_SOCKET:-unset}" >> "$STUB_LOG.env"
verb="$1"
if [ -n "${STUB_R2_CONFIG:-}" ]; then
  for path in "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME" "$TMPDIR"; do
    if [[ "$path" != "$PWD"/purloom-r2.*/* ]] || [ ! -d "$path" ]; then
      echo "unsafe R2 scratch path: $path"
      exit 72
    fi
  done
  echo "R2 scratch paths are absolute and private"
  exit 73
fi
if [ "$verb" = tree ]; then
  echo "purloom-app v0.1.0"
  exit 0
fi
if [ -n "${STUB_FAIL_VERB:-}" ] && [ "$verb" = "$STUB_FAIL_VERB" ]; then
  echo "error: stub failure"
  exit 101
fi
if [ "$verb" = test ]; then
  if [ -n "${STUB_WRITE_CONFIG:-}" ]; then
    bash -c '
      config=${XDG_CONFIG_HOME:-$HOME/.config}
      mkdir -p "$config/purloom" &&
        printf "%s\n" "test settings" > "$config/purloom/preferences.json" &&
        printf "%s\n" "$config" >> "$STUB_LOG.config"
    ' || exit 1
  fi
  case "${STUB_DELIVERY:-}" in
    empty) echo "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"; exit 0 ;;
  esac
  suite() {
    local file="$1" name count ignored=0 status
    shift
    count=$#
    if [ "$file" = "e2e_v2_suite/main.rs" ] && [ "${STUB_DELIVERY:-}" = wrong-target ]; then
      file=unrelated.rs
    fi
    printf '     Running tests/%s (target/debug/deps/fixture)\nrunning %s tests\n' "$file" "$count"
    for name in "$@"; do
      status=ok
      case "$name:${STUB_DELIVERY:-}" in
        production_flow::*:absent) name=unrelated ;;
        production_flow::*:ignored) status=ignored; ignored=1 ;;
        production_flow::*:twice) echo "test $name ... ok" ;;
        muted_live_warp_*:missing-engine) name=unrelated ;;
      esac
      echo "test $name ... $status"
    done
    if [ "$file" = production_signal_contract.rs ] && [ "${STUB_DELIVERY:-}" = truncated ]; then
      return 0
    fi
    echo "test result: ok. $((count-ignored)) passed; 0 failed; $ignored ignored; 0 measured; 0 filtered out; finished in 0.00s"
  }
  suite app_integration_suite.rs \
    a3_recording_take::recording_guard::recording_pdc::count_in::eight_bars_without_ui_polls_keep_the_exact_audible_take \
    crash_recovery_live::recovery_escape_then_save_as_and_reopen_preserves_both_versions_and_audio
  suite e2e_v2_suite/main.rs \
    production_flow::production_flow_import_edit_mute_undo_reopen_and_deliver_native_pcm \
    audio_clip_mute::audio_clip_dock_mute_preserves_its_neighbor_settings_and_saved_undoable_audio \
    mpe_render::piano_roll_pitch_bend_changes_only_its_voice_in_export_after_save_and_undo
  suite native_clap_delivery.rs \
    n3u_pending_insert_cannot_publish_a_dry_master_or_track_print \
    saved_insert_v2_manual_scan_delivers_verified_gain_on_two_distinct_tracks
  suite native_instrument_delivery.rs \
    isolated_vst3_print_survives_reopening_and_master_export_without_the_plugin
  suite production_signal_contract.rs \
    native_song_preserves_trim_position_and_send_tap_in_the_delivered_pcm
  if [[ "$*" == *--workspace* ]]; then
    suite clip_mute.rs \
      live_clip_mute_retargets_a_full_overlap_without_dropping_pending_releases
    suite clip_mute_retirement.rs \
      a_mid_seam_switch_blends_the_neighbor_envelope_up_to_the_raw_comp_cut \
      muted_live_warp_retires_its_pcm_and_voice_without_another_plan_swap
    suite launcher_mute_live.rs \
      launcher_mute_keeps_phase_across_loop_wraps_and_never_attenuates_incoming_audio
    suite warp_continuity.rs \
      pitched_warp_keeps_phase_when_recompiled_through_full_plan_or_one_bus
  fi
fi
if [ -n "${STUB_EDIT_FILE:-}" ]; then
  echo edited >> "$STUB_EDIT_FILE"
fi
if [ -n "${STUB_SPAWN:-}" ]; then
  sleep 4 &
fi
exit 0
EOF
cat > "$stubs/rustup" << 'EOF'
#!/usr/bin/env bash
if [ "$1 $2" = "target list" ]; then
  printf '%s\n' aarch64-apple-darwin x86_64-pc-windows-msvc x86_64-unknown-linux-gnu
fi
exit 0
EOF
cat > "$stubs/rustc" << 'EOF'
#!/usr/bin/env bash
echo "rustc 1.85.1 (stub)"
EOF
cat > "$stubs/pkg-config" << 'EOF'
#!/usr/bin/env bash
if [ -n "${STUB_ALSA_SYSTEM:-}" ]; then
  exit 0
fi
IFS=: read -ra dirs <<< "${PKG_CONFIG_PATH:-}"
for dir in "${dirs[@]}"; do
  [ -f "$dir/alsa.pc" ] && exit 0
done
exit 1
EOF
cat > "$stubs/apt-get" << 'EOF'
#!/usr/bin/env bash
if [ "$1" = download ]; then
  for package in "${@:2}"; do
    : > "${package}_1_amd64.deb"
  done
fi
exit 0
EOF
cat > "$stubs/dpkg" << 'EOF'
#!/usr/bin/env bash
if [ "$1" = -x ]; then
  lib="$3/usr/lib/x86_64-linux-gnu"
  mkdir -p "$lib/pkgconfig"
  : > "$lib/pkgconfig/alsa.pc"
  ln -sf libasound.so.2.0.0 "$lib/libasound.so"
fi
exit 0
EOF
cat > "$stubs/dpkg-architecture" << 'EOF'
#!/usr/bin/env bash
echo x86_64-linux-gnu
EOF
chmod +x "$stubs"/*

git -C "$repo" init -q
git -C "$repo" config user.name test
git -C "$repo" config user.email test@example.invalid
printf 'fn main() {}\n' > "$repo/a.rs"
git -C "$repo" add a.rs
git -C "$repo" commit -q -m init
tree=$(git -C "$repo" rev-parse 'HEAD^{tree}')

failures=0
runs=0
out=""
code=0

run_gate() {
  runs=$((runs + 1))
  : > "$work/cargo.log"
  : > "$work/cargo.log.env"
  : > "$work/cargo.log.config"
  cp "$work/sentinel" "$caller_config/purloom/preferences.json"
  out=$(cd "$repo" && env HOME="$work/home" XDG_CONFIG_HOME="$caller_config" TMPDIR="$work/tmp" \
    PATH="$stubs:$PATH" STUB_LOG="$work/cargo.log" STUB_ALSA_SYSTEM=1 \
    GATE_CACHE_DIR="$work/cache" GATE_LOG_DIR="$work/logs-$runs" GATE_LOCK_FILE="$work/lock" \
    GATE_MIN_FREE_GB=0 CARGO_TARGET_DIR="$work/target" "$@" 2>&1)
  code=$?
}

expect() {
  local name="$1" want_code="$2" want_text="$3"
  if [ "$code" -ne "$want_code" ] || ! grep -q -- "$want_text" <<< "$out"; then
    failures=$((failures + 1))
    printf 'FAIL %s: exit %s (want %s), looking for "%s"\n' "$name" "$code" "$want_code" "$want_text"
    printf '%s\n' "$out" | sed 's/^/    | /'
  else
    printf 'ok   %s\n' "$name"
  fi
}

expect_isolated_config() {
  local name="$1"
  local -a paths
  mapfile -t paths < "$work/cargo.log.config"
  if [ "${#paths[@]}" -eq 2 ] && [[ "${paths[0]}" = /* ]] &&
    [ "${paths[0]}" = "${paths[1]}" ] && [ ! -e "${paths[0]}" ] &&
    cmp -s "$work/sentinel" "$caller_config/purloom/preferences.json" &&
    [ ! -e "$work/home/.config/purloom/preferences.json" ]; then
    printf 'ok   %s\n' "$name"
  else
    failures=$((failures + 1))
    printf 'FAIL %s\n' "$name"
  fi
}

run_gate env STUB_WRITE_CONFIG=1 "$gate"
expect "a clean full run passes" 0 "GATE PASS head="
expect "the verdict carries the tree hash" 0 "tree=$tree"
expect "the test counts come from this run" 0 "workspace passed=14 failed=0 ignored=0 suites=9 | linux-audio passed=9 failed=0 ignored=0 suites=5"
expect_isolated_config "both test steps write through an isolated config path and the gate removes it on success"
first_config=$(sort -u "$work/cargo.log.config")

for fault in empty absent ignored twice wrong-target truncated missing-engine; do
  run_gate env STUB_DELIVERY="$fault" "$gate"
  expect "a zero exit cannot hide $fault delivery evidence" 1 "GATE FAIL"
done

run_gate env TMPDIR=. STUB_WRITE_CONFIG=1 "$gate"
expect "a relative TMPDIR inside the worktree does not affect the verdict" 0 "GATE PASS head="
expect_isolated_config "a relative TMPDIR still gives the test processes an absolute config path"

run_gate "$gate" --fast
expect "--fast does not count as a pass" 3 "GATE FAST-PASS"
if grep -q '^test ' "$work/cargo.log"; then
  failures=$((failures + 1))
  echo "FAIL --fast ran the tests"
fi

run_gate env GATE_LOG_DIR="$work/shared" "$gate"
run_gate env GATE_LOG_DIR="$work/shared" "$gate" --fast
expect "test counts of an earlier run in the same log directory are not reused" 3 "tests: workspace n/a"

run_gate "$gate" --skip tree
expect "--skip does not count as a pass" 3 "GATE PASS-WITH-SKIPS"

run_gate "$gate" --skip nonsense
expect "an unknown step is refused" 2 "unknown step"

run_gate "$gate" --skip "fmt clippy"
expect "a skip list in one argument is refused" 2 "unknown step"

run_gate "$gate" --fast --skip fmt --skip clippy
expect "an empty selection is refused" 2 "no step is selected"

run_gate env STUB_FAIL_VERB=clippy STUB_WRITE_CONFIG=1 "$gate"
expect "a failing step fails the gate" 1 "GATE FAIL"
expect "the failing step is named" 1 "clippy *FAIL"
expect_isolated_config "the gate removes the isolated config after a failed step"
if [ "$(sort -u "$work/cargo.log.config")" = "$first_config" ]; then
  failures=$((failures + 1))
  echo "FAIL a later run reused the first run's config directory"
fi

run_gate env STUB_EDIT_FILE="$repo/a.rs" "$gate"
expect "a change during the run fails the gate" 1 "state changed during the run"
git -C "$repo" checkout -q -- a.rs

printf 'x\n' > "$repo/untracked.txt"
run_gate "$gate"
expect "a dirty tree is refused" 2 "working tree is not clean"
run_gate "$gate" --allow-dirty
expect "--allow-dirty on a dirty tree does not count as a pass" 3 "GATE PASS-ALLOW-DIRTY"
rm -f "$repo/untracked.txt"
run_gate "$gate" --allow-dirty
expect "--allow-dirty on a clean tree does not count as a pass either" 3 "GATE PASS-ALLOW-DIRTY"

git -C "$repo" config status.showUntrackedFiles no
printf 'x\n' > "$repo/untracked.txt"
run_gate "$gate"
expect "untracked files count even when git is configured to hide them" 2 "working tree is not clean"
rm -f "$repo/untracked.txt"
run_gate env STUB_EDIT_FILE="$repo/created.rs" "$gate"
expect "a file created during the run is noticed even when git hides untracked files" 1 "state changed during the run"
rm -f "$repo/created.rs"
git -C "$repo" config --unset status.showUntrackedFiles

runtime_file="$work/libasound.so.2"
: > "$runtime_file"
alsa_lib="$work/cache/alsa/usr/lib/x86_64-linux-gnu"
run_gate env STUB_ALSA_SYSTEM= GATE_ALSA_RUNTIME="$work/no-such-libasound.so.2" "$gate"
expect "a missing ALSA runtime fails the run" 1 "GATE FAIL"
if grep -q "the ALSA runtime library is missing" "$work/logs-$runs/clippy-linux-audio.log" && [ ! -e "$work/cache/alsa/.complete-v2" ]; then
  echo "ok   a missing ALSA runtime is explained and nothing is cached as complete"
else
  failures=$((failures + 1))
  echo "FAIL a missing ALSA runtime was not explained, or a completion marker was written"
fi
run_gate env STUB_ALSA_SYSTEM= GATE_ALSA_RUNTIME="$runtime_file" "$gate"
expect "the rootless ALSA fallback passes when the runtime exists" 0 "GATE PASS head="
if [ "$(readlink -f "$alsa_lib/libasound.so")" = "$(readlink -f "$runtime_file")" ] && [ -f "$work/cache/alsa/.complete-v2" ]; then
  echo "ok   the fallback links the development symlink to the runtime and marks the cache complete"
else
  failures=$((failures + 1))
  echo "FAIL the fallback layout is wrong"
fi

run_gate env -u HOME "$gate"
expect "a missing HOME is a precondition failure" 2 "HOME is not set"

mkdir -p "$work/home/.cargo/bin" "$work/sys-stubs"
cp "$stubs/cargo" "$stubs/rustup" "$stubs/rustc" "$work/home/.cargo/bin/"
cp "$stubs/pkg-config" "$stubs/apt-get" "$stubs/dpkg" "$stubs/dpkg-architecture" "$work/sys-stubs/"
run_gate env PATH="$work/sys-stubs:/usr/bin:/bin" "$gate"
expect "rustup in HOME/.cargo/bin is found when missing from PATH" 0 "GATE PASS head="
rm -rf "$work/home/.cargo" "$work/sys-stubs"

run_gate env TMPDIR="$work/missing-tmp" "$gate"
expect "a missing config directory is a precondition failure" 2 "cannot create a config directory"
if [ -s "$work/cargo.log" ]; then
  failures=$((failures + 1))
  echo "FAIL cargo ran without an isolated config directory"
fi

run_gate env GATE_MIN_FREE_GB=abc "$gate"
expect "a malformed override is a precondition failure" 2 "must be whole numbers"

run_gate env RUSTFLAGS=-Dwarnings "$gate"
expect "ambient RUSTFLAGS is ignored and reported" 0 "ignored environment: RUSTFLAGS"
if grep -q '|-Dwarnings$' "$work/cargo.log"; then
  failures=$((failures + 1))
  echo "FAIL RUSTFLAGS reached cargo"
fi

run_gate env PURLOOM_AUDIO=speakers DISPLAY=:0 WAYLAND_DISPLAY=wayland-0 WAYLAND_SOCKET=3 "$gate"
expect "a run passes when the caller exports sound and a display" 0 "GATE PASS head="
if [ -s "$work/cargo.log.env" ] && [ "$(sort -u "$work/cargo.log.env")" = "null|unset|unset|unset" ]; then
  echo "ok   every step runs silent and without a display, whatever the caller exports"
else
  failures=$((failures + 1))
  echo "FAIL a step saw sound or a display: $(sort -u "$work/cargo.log.env" | tr '\n' ' ')"
fi

run_gate env -u PURLOOM_AUDIO "$gate"
expect "a run passes when the caller sets no audio variable" 0 "GATE PASS head="
if [ -s "$work/cargo.log.env" ] && [ "$(sort -u "$work/cargo.log.env")" = "null|unset|unset|unset" ]; then
  echo "ok   every step sees PURLOOM_AUDIO=null even when the caller does not set it"
else
  failures=$((failures + 1))
  echo "FAIL with no audio variable from the caller a step saw: $(sort -u "$work/cargo.log.env" | tr '\n' ' ')"
fi

run_gate env GATE_ALLOW_WINDOW=1 PURLOOM_AUDIO=speakers DISPLAY=:0 WAYLAND_DISPLAY=wayland-0 WAYLAND_SOCKET=3 "$gate"
expect "a run with GATE_ALLOW_WINDOW=1 passes" 0 "GATE PASS head="
if [ -s "$work/cargo.log.env" ] && [ "$(sort -u "$work/cargo.log.env")" = "null|:0|wayland-0|3" ]; then
  echo "ok   GATE_ALLOW_WINDOW=1 keeps the display variables and the run stays silent"
else
  failures=$((failures + 1))
  echo "FAIL with GATE_ALLOW_WINDOW=1 a step saw: $(sort -u "$work/cargo.log.env" | tr '\n' ' ')"
fi

run_gate env STUB_SPAWN=1 "$gate"
if flock -n "$work/lock" true; then
  echo "ok   children of a step do not keep the lock"
else
  failures=$((failures + 1))
  echo "FAIL a child of a step still holds the lock"
fi

deps="$work/target/debug/deps"
mkdir -p "$deps"
make_deps() {
  : > "$deps/suite-0123abcd"
  chmod +x "$deps/suite-0123abcd"
  : > "$deps/libdep-0123abcd.rlib"
  : > "$deps/libmacro-0123abcd.so"
  chmod +x "$deps/libmacro-0123abcd.so"
}
make_deps
run_gate "$gate"
if [ ! -e "$deps/suite-0123abcd" ] && [ -e "$deps/libdep-0123abcd.rlib" ] && [ -e "$deps/libmacro-0123abcd.so" ]; then
  echo "ok   test executables are pruned after a run and the dependency outputs are kept"
else
  failures=$((failures + 1))
  echo "FAIL pruning removed the wrong files or none"
fi
make_deps
run_gate env GATE_KEEP_BINARIES=1 "$gate"
if [ -e "$deps/suite-0123abcd" ]; then
  echo "ok   GATE_KEEP_BINARIES keeps the test executables"
else
  failures=$((failures + 1))
  echo "FAIL GATE_KEEP_BINARIES did not keep the test executables"
fi

flock "$work/lock" sleep 3 &
holder=$!
sleep 1
run_gate env GATE_LOCK_WAIT_SECONDS=1 "$gate"
expect "a held lock is waited for and then given up" 2 "gave up waiting for the gate lock"
wait "$holder"

mkdir -p "$repo/scripts"
cp "$(dirname "$gate")/e2e_r2_gate.sh" "$repo/scripts/" || exit 2
run_gate env TMPDIR=. STUB_R2_CONFIG=1 R2_CARGO="$stubs/cargo" bash scripts/e2e_r2_gate.sh --baseline
expect "R2 resolves a relative TMPDIR before launching any build step" 73 "R2 scratch paths are absolute and private"

printf '%s runs, %s failures\n' "$runs" "$failures"
[ "$failures" -eq 0 ]
