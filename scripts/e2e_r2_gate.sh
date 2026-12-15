#!/usr/bin/env bash
set -euo pipefail

mode="r2"
for arg in "$@"; do
  case "$arg" in
    --r2)
      mode="r2"
      ;;
    --baseline)
      mode="baseline"
      ;;
    --help|-h)
      cat <<'EOF'
usage: scripts/e2e_r2_gate.sh [--r2|--baseline]

Modes:
  (default, --r2)  Cleanroom and stub checks, workspace fmt/Clippy, the registered
                   BASE and R2 modules in app_integration_suite, plus tests for
                   purloom-mcp, purloom-plugin-host and purloom-interchange.
  --baseline       Cleanroom, workspace fmt/Clippy, and just the BASE cases in
                   those app modules. Neither mode runs ignored tests.

Cargo runs offline with null audio, no display and isolated XDG state.
R2_CARGO may name one Cargo executable or wrapper; defaults to cargo.
EOF
      exit 0
      ;;
    *)
      echo "unknown option: $arg" >&2
      exit 2
      ;;
  esac
done

tmp_base="$(CDPATH= cd -- "${TMPDIR:-/tmp}" && pwd -P)" || exit 2
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

cargo_cmd="${R2_CARGO:-cargo}"
if ! command -v "$cargo_cmd" >/dev/null; then
  printf 'ERROR: Cargo executable not found: %s\n' "$cargo_cmd" >&2
  exit 2
fi

export CARGO_TERM_COLOR=never
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
export CARGO_NET_OFFLINE=true RUSTUP_AUTO_INSTALL=0 PURLOOM_AUDIO=null
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET PURLOOM_AUDIO_TESTS PURLOOM_AUDIO_DEVICE PURLOOM_MIDI_TESTS RUST_TEST_NOCAPTURE XAUTHORITY DBUS_SESSION_BUS_ADDRESS

scratch="$(mktemp -d "$tmp_base/purloom-r2.XXXXXX")"
trap 'rm -rf -- "$scratch"' EXIT
export XDG_CONFIG_HOME="$scratch/config" XDG_CACHE_HOME="$scratch/cache"
export XDG_DATA_HOME="$scratch/data" XDG_STATE_HOME="$scratch/state"
export TMPDIR="$scratch/tmp" XDG_RUNTIME_DIR="$scratch/run"
mkdir -m 700 "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME" "$TMPDIR" "$XDG_RUNTIME_DIR"

jobs=()
if [ -n "${CARGO_JOBS:-}" ]; then
  count="${CARGO_JOBS#-j}"
  count="${count# }"
  if [[ ! "$count" =~ ^[1-9][0-9]*$ ]]; then
    echo "ERROR: CARGO_JOBS must be a positive job count" >&2
    exit 2
  fi
  jobs=(--jobs "$count")
fi

scan_unnegated_decomp() {
  awk -v pat='decomp''iled' '
  {
    orig = tolower($0)
    off = 1
    while (1) {
      sub_str = substr(orig, off)
      rel = index(sub_str, pat)
      if (rel == 0) break
      abs_pos = off + rel - 1
      prefix = substr(orig, 1, abs_pos - 1)
      n = split(prefix, toks, /[ \t\r]+/)
      neg = 0
      for (i = 1; i <= n; i++) {
        tok = toks[i]
        gsub(/^[^a-z0-9-]+|[^a-z0-9-]+$/, "", tok)
        if (tok == "zero" || tok == "no" || tok == "not" || tok == "never" || tok == "without" || tok == "forbid" || tok == "prohibit") {
          neg = 1
          break
        }
      }
      if (!neg) {
        printf "%s:%d:%s\n", FILENAME, FNR, $0 > "/dev/stderr"
        found = 1
      }
      off = abs_pos + length(pat)
    }
  }
  END { if (found) exit 1 }
  ' "$@"
}

echo "==> [1/4] Cleanroom product boundary scan"
scan_dirs=()
[ -d crates ] && scan_dirs+=(crates)
[ -d scripts ] && scan_dirs+=(scripts)

if [ "${#scan_dirs[@]}" -gt 0 ]; then
  if find "${scan_dirs[@]}" -path '*/target' -prune -o -type f \( \
      -iname '*.r[e]p' -o -iname '*.i[d]b' -o -iname '*.i6[4]' -o -iname '*.bn[d]b' \
      -o -iname '*.g[z]f' -o -iname '*.exe' -o -iname '*.dll' -o -iname '*.pdb' \
      -o -iname '*.so' -o -iname '*.dylib' -o -iname '*.class' -o -iname '*.jar' \
      -o -iname '*.zip' -o -iname '*.7z' -o -iname '*.sqlite' -o -iname '*.db' \
    \) -print -quit | grep -q .; then
    echo "ERROR: disallowed binary/RE file detected in crates/ or scripts/" >&2
    exit 1
  fi

  if grep -rnEi \
      --exclude-dir=target \
      "Bitwig[-]Code-Map|bitwig[-]map|0x1[4]0|research/(assets|evid[e]nce|bitwig[-]map)|(^|[^[:alnum:]])(ghi[d]ra|ri[z]in|bn[d]b|i[d]a|ida6[4]|idap[r]o)([^[:alnum:]]|\$)|(^|[^.:])\.([i]db|[i]64|bn[d]b|r[e]p)([^[:alnum:]_:]|\$)" \
      "${scan_dirs[@]}" 2>/dev/null; then
    echo "ERROR: cleanroom violation detected in crates/ or scripts/" >&2
    exit 1
  fi

  mapfile -t code_text_files < <(find "${scan_dirs[@]}" -path '*/target' -prune -o -type f \
      ! -iname '*.png' ! -iname '*.wav' ! -iname '*.ttf' ! -iname '*.otf' \
      ! -iname '*.woff2' ! -iname '*.ico' ! -iname '*.icns' -print)
  if [ "${#code_text_files[@]}" -gt 0 ]; then
    if ! scan_unnegated_decomp "${code_text_files[@]}"; then
      echo "ERROR: unnegated decomp""iled reference detected in crates/ or scripts/" >&2
      exit 1
    fi
  fi
fi

if [ -d docs/research ]; then
  if find docs/research/ -type f ! \( -name '*.md' -o -name '*.svg' -o -name '*.png' -o -name '*.txt' \) -print -quit | grep -q .; then
    echo "ERROR: disallowed non-doc binary/source artifact in docs/research/" >&2
    exit 1
  fi
  if grep -rnEi \
      "0x1[4]0|research/evid[e]nce|(^|[^[:alnum:]])(ghi[d]ra|ri[z]in|bn[d]b|i[d]a|ida6[4]|idap[r]o)([^[:alnum:]]|\$)|(^|[^.:])\.([i]db|[i]64|bn[d]b|r[e]p)([^[:alnum:]_:]|\$)" \
      docs/research/ 2>/dev/null; then
    echo "ERROR: forbidden RVA/evidence/RE reference detected in docs/research/" >&2
    exit 1
  fi
  mapfile -t r2_docs < <(find docs/research/ -type f -name 'R2-*' \( -name '*.md' -o -name '*.txt' \))
  if [ "${#r2_docs[@]}" -gt 0 ]; then
    if grep -rnEi "Bitw[i]g-Code-Map|resear[c]h/assets" "${r2_docs[@]}" 2>/dev/null; then
      echo "ERROR: forbidden proprietary map/assets reference in R2-* cleanroom doc" >&2
      exit 1
    fi
  fi
  mapfile -t research_docs < <(find docs/research/ -type f \( -name '*.md' -o -name '*.txt' \))
  if [ "${#research_docs[@]}" -gt 0 ]; then
    if ! scan_unnegated_decomp "${research_docs[@]}"; then
      echo "ERROR: unnegated decomp""iled reference detected in docs/research/" >&2
      exit 1
    fi
  fi
fi

echo "==> [2/4] cargo fmt --all -- --check"
"$cargo_cmd" fmt --all -- --check

echo "==> [3/4] cargo clippy --locked --workspace --all-targets -- -D warnings"
"$cargo_cmd" clippy --locked --workspace --all-targets "${jobs[@]}" -- -D warnings

modules=(
  e2e_r2_cli_lifecycle
  e2e_r2_governance
  e2e_r2_mixing_clips
  e2e_r2_modular_plugin
)
harness=crates/purloom-app/tests/app_integration_suite.rs
r2_files=()
for module in "${modules[@]}"; do
  path="crates/purloom-app/tests/app_cases/$module.rs"
  if [ ! -f "$path" ] || ! grep -Fxq "mod $module;" "$harness"; then
    echo "ERROR: $module is missing or not registered in $harness" >&2
    exit 1
  fi
  r2_files+=("$path")
done

# These cases became active when the R2 targets were implemented.
r2_only=(
  e2e_r2_cli_lifecycle::t1_e2_06_open_project_symlink_containment_and_save_guard
  e2e_r2_cli_lifecycle::t2_e2_06_symlink_escape_variants
  e2e_r2_cli_lifecycle::t2_e2_07_history_property_and_save_point_eviction_matrix
  e2e_r2_governance::t1_e1_05_mirror_archive_and_status_design_sync
  e2e_r2_governance::t1_e1_06_r2_design_correction_and_cleanroom_distills
  e2e_r2_governance::t2_e1_04_archive_immutability_sha256
  e2e_r2_governance::t2_e1_05_unconfirmed_spec_guard
  e2e_r2_governance::t2_e1_06_frozen_research_immutability
  e2e_r2_governance::t2_e1_07_cleanroom_distill_boundary
  e2e_r2_mixing_clips::t1_e4_04_clip_sharing_link_copy_unique
  e2e_r2_mixing_clips::t1_e4_05_container_and_nested_clips
  e2e_r2_mixing_clips::t1_e4_06_track_groups_sends_returns_and_cue_bus
  e2e_r2_mixing_clips::t2_e4_05_link_copy_unique_cross_mode_and_multi_undo
  e2e_r2_mixing_clips::t2_e4_06_container_clip_bounds_and_cyclic_nesting_refusal
  e2e_r2_mixing_clips::t2_e4_07_group_send_cycle_prevention_and_solo_cue_edge_matrix
  e2e_r2_modular_plugin::t1_e5_03_a05_unclamped_intermediate_math
  e2e_r2_modular_plugin::t1_e5_04_a07_a08_audio_rate_modulation_and_feedback_cycle_cut
  e2e_r2_modular_plugin::t1_e5_05_live_graph_and_bus_pdc_latency_propagation
  e2e_r2_modular_plugin::t1_e5_06_plugin_host_lifecycle_and_worker_generation_fencing
  e2e_r2_modular_plugin::t2_e5_04_a05_math_overflow_nan_and_subnormal_hygiene
  e2e_r2_modular_plugin::t2_e5_05_feedback_cycle_rejection_vs_delayed_cycle_stability
  e2e_r2_modular_plugin::t2_e5_06_dynamic_pdc_realignment_on_bypass_or_swap
  e2e_r2_modular_plugin::t2_e5_07_plugin_host_faults_timeout_bad_state_and_crash
)
skip=()
for test in "${r2_only[@]}"; do
  module="${test%%::*}"
  name="${test##*::}"
  if ! grep -q "^fn $name(" "crates/purloom-app/tests/app_cases/$module.rs"; then
    echo "ERROR: R2 test classification no longer matches $test" >&2
    exit 1
  fi
  if [ "$mode" = baseline ]; then
    skip+=(--skip "$test")
  fi
done

run_tests() {
  local label="$1" log
  shift
  log="$scratch/$label.log"
  "$cargo_cmd" test --locked "${jobs[@]}" "$@" 2>&1 | tee "$log"
  if ! awk '/^test result:/ { passed += $4 } END { exit !(passed > 0) }' "$log"; then
    echo "ERROR: $label did not report any passing tests" >&2
    return 1
  fi
}

echo "==> [4/4] Registered R2 application tests (mode=$mode)"
if [ "$mode" = r2 ]; then
  if grep -nF "R2 behavioral stub" "${r2_files[@]}"; then
    echo "ERROR: unwired R2 behavioral stub test(s) in app_integration_suite" >&2
    exit 1
  fi
fi
run_tests app -p purloom-app --test app_integration_suite e2e_r2_ -- "${skip[@]}"
for module in "${modules[@]}"; do
  count=$(grep -c '^#\[test\]' "crates/purloom-app/tests/app_cases/$module.rs")
  if [ "$mode" = baseline ]; then
    for test in "${r2_only[@]}"; do
      if [[ "$test" == "$module::"* ]]; then count=$((count-1)); fi
    done
  fi
  if ! awk -v prefix="$module::" -v expected="$count" \
    '$1 == "test" && index($2, prefix) == 1 && $3 == "..." && $4 == "ok" { if (!seen[$2]++) n++ }
     END { exit !(expected > 0 && n == expected) }' "$scratch/app.log"; then
    echo "ERROR: app_integration_suite did not pass all $count expected $module tests" >&2
    exit 1
  fi
done

if [ "$mode" = r2 ]; then
  for crate in purloom-mcp purloom-plugin-host purloom-interchange; do
    run_tests "$crate" -p "$crate"
  done
fi

echo "E2E R2 GATE ($mode): PASS"
