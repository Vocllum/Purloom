#!/usr/bin/env bash
set -uo pipefail

steps_all="fmt clippy test tree clippy-linux-audio test-linux-audio check-macos clippy-macos check-windows clippy-windows"
steps_fast="fmt clippy"
macos_target=aarch64-apple-darwin
windows_target=x86_64-pc-windows-msvc

usage() {
  printf '%s\n' \
    'usage: scripts/gate.sh [--fast] [--allow-dirty] [--skip STEP]...' \
    "steps: $steps_all" \
    "--fast runs only: $steps_fast" \
    'exit status: 0 pass, 1 a step failed, 2 a precondition failed'
}

die() {
  printf 'GATE ERROR %s\n' "$1" >&2
  exit 2
}

fast=0
allow_dirty=0
skipped=" "
while [ $# -gt 0 ]; do
  case "$1" in
    --fast) fast=1 ;;
    --allow-dirty) allow_dirty=1 ;;
    --skip)
      shift
      [ $# -gt 0 ] || die "--skip needs a step name"
      [[ " $steps_all " == *" $1 "* ]] || die "unknown step $1"
      skipped="$skipped$1 "
      ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      usage >&2
      exit 2
      ;;
  esac
  shift
done

command -v cargo > /dev/null || die "cargo is not on PATH"
repo_root=$(git rev-parse --show-toplevel 2> /dev/null) || die "not inside a git work tree"
cd "$repo_root" || die "cannot enter $repo_root"

cache_dir="${GATE_CACHE_DIR:-$HOME/.cache/pluto-gate}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$cache_dir/target}"
cross_target_dir="${GATE_CROSS_TARGET_DIR:-${CARGO_TARGET_DIR}-cross}"
export CARGO_TERM_COLOR=never
export CARGO_INCREMENTAL=0
log_dir="${GATE_LOG_DIR:-$(mktemp -d "${TMPDIR:-/tmp}/pluto-gate.XXXXXX")}"
mkdir -p "$cache_dir" "$log_dir" || die "cannot create $cache_dir or $log_dir"

exec 9> "${GATE_LOCK_FILE:-${TMPDIR:-/tmp}/pluto-gate.lock}"
flock -w "${GATE_LOCK_WAIT_SECONDS:-7200}" 9 || die "another gate run still holds the lock"

dirty=0
if [ -n "$(git status --porcelain)" ]; then
  [ "$allow_dirty" -eq 1 ] || die "working tree is not clean (commit or stash, or pass --allow-dirty)"
  dirty=1
fi

min_free_gb="${GATE_MIN_FREE_GB:-5}"
free_gb=$(df --output=avail -BG "$cache_dir" | tail -n 1 | tr -dc '0-9')
[ "${free_gb:-0}" -ge "$min_free_gb" ] || die "less than $min_free_gb GB free under $cache_dir"

head_sha=$(git rev-parse HEAD)
tree_sha=$(git rev-parse 'HEAD^{tree}')
[ "$dirty" -eq 0 ] || tree_sha="dirty"

git ls-files -z -- '*.rs' | xargs -0 -r touch

summary=""
failed=0
skip_count=0

record() {
  printf 'STEP %-20s %-6s %4ss\n' "$1" "$2" "$3"
  summary="$summary$1=$2/$3s "
  case "$2" in
    FAIL) failed=$((failed + 1)) ;;
    SKIP) skip_count=$((skip_count + 1)) ;;
  esac
}

run_step() {
  local name="$1" fn start rc
  fn="step_${name//-/_}"
  if [ "$fast" -eq 1 ] && [[ " $steps_fast " != *" $name "* ]]; then
    record "$name" NOTRUN 0
    return
  fi
  if [[ "$skipped" == *" $name "* ]]; then
    record "$name" SKIP 0
    return
  fi
  start=$SECONDS
  "$fn" > "$log_dir/$name.log" 2>&1
  rc=$?
  if [ "$rc" -eq 0 ]; then
    record "$name" PASS $((SECONDS - start))
  else
    record "$name" FAIL $((SECONDS - start))
    tail -n 15 "$log_dir/$name.log" | sed 's/^/    | /' >&2
  fi
}

provide_alsa() {
  local prefix lib work runtime
  if pkg-config --exists alsa 2> /dev/null; then
    return 0
  fi
  prefix="${GATE_ALSA_PREFIX:-$cache_dir/alsa}"
  lib="$prefix/usr/lib/x86_64-linux-gnu"
  if [ ! -f "$lib/pkgconfig/alsa.pc" ]; then
    command -v apt-get > /dev/null || return 1
    work=$(mktemp -d) || return 1
    (cd "$work" && apt-get download libasound2-dev) || return 1
    dpkg -x "$work"/libasound2-dev_*.deb "$prefix" || return 1
    rm -rf "$work"
    runtime=$(readlink -f /usr/lib/x86_64-linux-gnu/libasound.so.2) || return 1
    rm -f "$lib/libasound.so"
    ln -s "$runtime" "$lib/libasound.so" || return 1
  fi
  export PKG_CONFIG_PATH="$lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
  export LIBRARY_PATH="$lib${LIBRARY_PATH:+:$LIBRARY_PATH}"
  pkg-config --exists alsa
}

cross() {
  local verb="$1" target="$2" installed
  shift 2
  installed=$(rustup target list --installed) || return 1
  if ! grep -qx "$target" <<< "$installed"; then
    echo "installing the rust-std component for $target"
    rustup target add "$target" || return 1
  fi
  CARGO_FEATURE_PURE=1 CARGO_TARGET_DIR="$cross_target_dir" \
    cargo "$verb" --locked --workspace --all-targets --target "$target" "$@"
}

step_fmt() {
  cargo fmt --check
}

step_clippy() {
  cargo clippy --locked --workspace --all-targets -- -D warnings
}

step_test() {
  cargo test --locked --workspace --no-fail-fast
}

step_tree() {
  local deps
  deps=$(cargo tree --locked -p purloom-app --target x86_64-unknown-linux-gnu -e normal) || return 1
  if printf '%s\n' "$deps" | grep -E 'cpal|midir|alsa'; then
    echo "the default Linux build must not depend on an audio backend"
    return 1
  fi
  echo "no audio backend in the default Linux tree"
}

step_clippy_linux_audio() {
  provide_alsa || {
    echo "cannot provide the ALSA development files"
    return 1
  }
  cargo clippy --locked -p purloom-app --all-targets --features linux-audio -- -D warnings
}

step_test_linux_audio() {
  provide_alsa || {
    echo "cannot provide the ALSA development files"
    return 1
  }
  cargo test --locked -p purloom-app --features linux-audio --no-fail-fast
}

step_check_macos() {
  cross check "$macos_target"
}

step_clippy_macos() {
  cross clippy "$macos_target" -- -D warnings
}

step_check_windows() {
  cross check "$windows_target"
}

step_clippy_windows() {
  cross clippy "$windows_target" -- -D warnings
}

count_tests() {
  if [ -f "$1" ]; then
    awk '/^test result:/ {p += $4; f += $6; i += $8; n++} END {printf "passed=%d failed=%d ignored=%d suites=%d", p, f, i, n}' "$1"
  else
    printf 'n/a'
  fi
}

for name in $steps_all; do
  run_step "$name"
done

if [ "$failed" -gt 0 ]; then
  verdict=FAIL
elif [ "$fast" -eq 1 ]; then
  verdict=FAST-PASS
elif [ "$skip_count" -gt 0 ]; then
  verdict=PASS-WITH-SKIPS
else
  verdict=PASS
fi

{
  printf 'GATE %s head=%s tree=%s elapsed=%ss\n' "$verdict" "$head_sha" "$tree_sha" "$SECONDS"
  printf 'toolchain: %s on %s\n' "$(rustc -V)" "$(uname -sm)"
  printf 'steps: %s\n' "$summary"
  printf 'tests: workspace %s | linux-audio %s\n' "$(count_tests "$log_dir/test.log")" "$(count_tests "$log_dir/test-linux-audio.log")"
  printf 'not proven by the macOS and Windows steps: linking, running, file-system semantics, real audio and MIDI devices\n'
  printf 'logs: %s\n' "$log_dir"
} | tee "$log_dir/summary.txt"

[ "$failed" -eq 0 ]
