#!/usr/bin/env bash
set -uo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)" || exit 2
export PURLOOM_AUDIO=null
unset PURLOOM_AUDIO_TESTS PURLOOM_AUDIO_DEVICE PURLOOM_MIDI_TESTS RUST_TEST_NOCAPTURE
if [ "${GATE_ALLOW_WINDOW:-0}" != 1 ]; then
  unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET
fi

steps_all="fmt clippy test tree clippy-linux-audio test-linux-audio check-macos clippy-macos check-windows clippy-windows"
steps_fast="fmt clippy"
macos_target=aarch64-apple-darwin
windows_target=x86_64-pc-windows-msvc

usage() {
  printf '%s\n' \
    'usage: scripts/gate.sh [--fast] [--allow-dirty] [--skip STEP]...' \
    "steps: $steps_all" \
    "--fast runs only: $steps_fast" \
    'exit status: 0 full pass on a clean tree' \
    '             1 a step failed or the tree changed during the run' \
    '             2 a precondition failed' \
    '             3 the steps passed but the run does not meet the merge standard (--fast, --skip, --allow-dirty)' \
    'the gate sets PURLOOM_AUDIO=null and clears DISPLAY, WAYLAND_DISPLAY and WAYLAND_SOCKET, so no step makes sound or opens a window; GATE_ALLOW_WINDOW=1 keeps the display variables' \
    'the test steps require named production and real-time checks, not only a successful Cargo exit'
    'gate steps use a temporary XDG_CONFIG_HOME on Linux' \
    'the test executables in the target directory are deleted after a run to save disk (a run rebuilds them anyway); GATE_KEEP_BINARIES=1 keeps them'
}

die() {
  printf 'GATE ERROR %s\n' "$1" >&2
  exit 2
}

is_step() {
  local step
  for step in $steps_all; do
    [ "$step" = "$1" ] && return 0
  done
  return 1
}

absolute() {
  case "$1" in
    /*) printf '%s' "$1" ;;
    *) printf '%s/%s' "$PWD" "$1" ;;
  esac
}

fast=0
allow_dirty=0
skipped=""
while [ $# -gt 0 ]; do
  case "$1" in
    --fast) fast=1 ;;
    --allow-dirty) allow_dirty=1 ;;
    --skip)
      shift
      [ $# -gt 0 ] || die "--skip needs a step name"
      is_step "$1" || die "unknown step '$1'"
      skipped="$skipped $1"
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

[ -n "${HOME:-}" ] || die "HOME is not set"
if ! command -v rustup > /dev/null && [ -x "$HOME/.cargo/bin/rustup" ]; then
  export PATH="$HOME/.cargo/bin:$PATH"
fi
for tool in git flock df rustup rustc cargo awk; do
  command -v "$tool" > /dev/null || die "$tool is not on PATH"
done

min_free_gb="${GATE_MIN_FREE_GB:-5}"
lock_wait="${GATE_LOCK_WAIT_SECONDS:-7200}"
case "$min_free_gb$lock_wait" in
  *[!0-9]*) die "GATE_MIN_FREE_GB and GATE_LOCK_WAIT_SECONDS must be whole numbers" ;;
esac

cache_dir=$(absolute "${GATE_CACHE_DIR:-$HOME/.cache/pluto-gate}")
lock_file=$(absolute "${GATE_LOCK_FILE:-$cache_dir/gate.lock}")
alsa_prefix=$(absolute "${GATE_ALSA_PREFIX:-$cache_dir/alsa}")
CARGO_TARGET_DIR=$(absolute "${CARGO_TARGET_DIR:-$cache_dir/target}")
cross_target_dir=$(absolute "${GATE_CROSS_TARGET_DIR:-${CARGO_TARGET_DIR}-cross}")
log_dir_request="${GATE_LOG_DIR:-}"
[ -z "$log_dir_request" ] || log_dir_request=$(absolute "$log_dir_request")
export CARGO_TARGET_DIR
export CARGO_TERM_COLOR=never
export CARGO_INCREMENTAL=0

repo_root=$(git rev-parse --show-toplevel 2> /dev/null) || die "not inside a git work tree"
cd "$repo_root" || die "cannot enter $repo_root"

tree_state() {
  local status head tree
  status=$(git status --porcelain --untracked-files=all) || return 1
  head=$(git rev-parse HEAD) || return 1
  tree=$(git rev-parse 'HEAD^{tree}') || return 1
  printf '%s %s %s\n' "$head" "$tree" "$(printf '%s' "$status" | git hash-object --stdin)"
}

assert_clean_enough() {
  local status
  status=$(git status --porcelain --untracked-files=all) || die "cannot read the git status"
  dirty=0
  if [ -n "$status" ]; then
    [ "$allow_dirty" -eq 1 ] || die "working tree is not clean (commit or stash, or pass --allow-dirty)"
    dirty=1
  fi
}

dirty=0
assert_clean_enough

to_run=0
for step in $steps_all; do
  [[ " $skipped " == *" $step "* ]] && continue
  if [ "$fast" -eq 1 ] && [[ " $steps_fast " != *" $step "* ]]; then
    continue
  fi
  to_run=$((to_run + 1))
done
[ "$to_run" -gt 0 ] || die "no step is selected"

check_free() {
  local free
  mkdir -p "$1" || die "cannot create $1"
  free=$(df -B1 --output=avail "$1" | tail -n 1 | tr -dc '0-9')
  [ -n "$free" ] || die "cannot read the free space under $1"
  [ "$free" -ge $((min_free_gb * 1073741824)) ] || die "less than $min_free_gb GiB free under $1"
}
check_free "$cache_dir"
check_free "$CARGO_TARGET_DIR"
check_free "$cross_target_dir"

mkdir -p "$(dirname "$lock_file")" || die "cannot create the directory of $lock_file"
exec 9> "$lock_file" || die "cannot open the lock file $lock_file"
if ! flock -n 9; then
  printf 'waiting for the gate lock %s\n' "$lock_file" >&2
  flock -w "$lock_wait" 9 || die "gave up waiting for the gate lock after ${lock_wait}s"
fi

assert_clean_enough
state_before=$(tree_state) || die "cannot read the git state"
read -r head_sha tree_sha _ <<< "$state_before"
[ "$dirty" -eq 0 ] || tree_sha="dirty"

if [ -n "$log_dir_request" ]; then
  log_dir="$log_dir_request"
  mkdir -p "$log_dir" || die "cannot create $log_dir"
else
  log_dir=$(mktemp -d "${TMPDIR:-/tmp}/pluto-gate.XXXXXX") || die "cannot create a log directory"
fi

config_dir=$(mktemp -d "$(absolute "${TMPDIR:-/tmp}")/purloom-gate-config.XXXXXX") || die "cannot create a config directory"
trap 'rm -rf -- "$config_dir"' EXIT

ignored_env=""
for var in RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS RUSTDOCFLAGS CARGO_BUILD_TARGET CARGO_FEATURE_PURE; do
  if [ -n "${!var:-}" ]; then
    ignored_env="$ignored_env $var"
    unset "$var"
  fi
done

started=$SECONDS
git ls-files -z | xargs -0 -r touch -c || die "cannot touch the tracked files"

summary=""
failed=0
skip_count=0

record() {
  printf 'STEP %-20s %-6s %4ss\n' "$1" "$2" "$3"
  summary="$summary$1=$2/$3s "
  printf -v "status_${1//-/_}" '%s' "$2"
  case "$2" in
    FAIL) failed=$((failed + 1)) ;;
    SKIP) skip_count=$((skip_count + 1)) ;;
  esac
}

verify_delivery() {
  local scope log report
  case "$1" in
    test) scope=workspace ;;
    test-linux-audio) scope=app ;;
    *) return 0 ;;
  esac
  log="$log_dir/$1.log"
  if ! report=$(awk -v scope="$scope" -f "$script_dir/check_delivery.awk" "$log" 2>&1); then
    printf '%s\n' "$report" >> "$log"
    return 1
  fi
  printf '%s\n' "$report" >> "$log"
}

run_step() {
  local name="$1" begin rc
  rm -f "$log_dir/$name.log"
  if [ "$fast" -eq 1 ] && [[ " $steps_fast " != *" $name "* ]]; then
    record "$name" NOTRUN 0
    return
  fi
  if [[ " $skipped " == *" $name "* ]]; then
    record "$name" SKIP 0
    return
  fi
  begin=$SECONDS
  (XDG_CONFIG_HOME="$config_dir" invoke_step "$name") > "$log_dir/$name.log" 2>&1 9>&-
  rc=$?
  if [ "$rc" -eq 0 ] && ! verify_delivery "$name"; then
    rc=1
  fi
  if [ "$rc" -eq 0 ]; then
    record "$name" PASS $((SECONDS - begin))
  else
    record "$name" FAIL $((SECONDS - begin))
    tail -n 15 "$log_dir/$name.log" | sed 's/^/    | /' >&2
  fi
}

provide_alsa() {
  local arch lib work runtime
  if pkg-config --exists alsa 2> /dev/null; then
    return 0
  fi
  command -v apt-get > /dev/null || return 1
  command -v dpkg > /dev/null || return 1
  arch=$(dpkg-architecture -qDEB_HOST_MULTIARCH 2> /dev/null || printf '%s-linux-gnu' "$(uname -m)")
  lib="$alsa_prefix/usr/lib/$arch"
  runtime=$(readlink -f "${GATE_ALSA_RUNTIME:-/usr/lib/$arch/libasound.so.2}")
  if [ ! -e "$runtime" ]; then
    echo "the ALSA runtime library is missing: install libasound2 (libasound2t64 on newer releases) or libasound2-dev"
    return 1
  fi
  if [ ! -f "$alsa_prefix/.complete-v2" ]; then
    work=$(mktemp -d) || return 1
    if ! (cd "$work" && apt-get download libasound2-dev && dpkg -x "$work"/libasound2-dev_*.deb "$alsa_prefix"); then
      rm -rf "$work"
      return 1
    fi
    rm -rf "$work"
    rm -f "$lib/libasound.so"
    ln -s "$runtime" "$lib/libasound.so" || return 1
    touch "$alsa_prefix/.complete-v2" || return 1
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

invoke_step() {
  case "$1" in
    fmt) step_fmt ;;
    clippy) step_clippy ;;
    test) step_test ;;
    tree) step_tree ;;
    clippy-linux-audio) step_clippy_linux_audio ;;
    test-linux-audio) step_test_linux_audio ;;
    check-macos) step_check_macos ;;
    clippy-macos) step_clippy_macos ;;
    check-windows) step_check_windows ;;
    clippy-windows) step_clippy_windows ;;
  esac
}

count_tests() {
  local status_name="status_${1//-/_}" status
  status="${!status_name:-}"
  if [ "$status" = PASS ] || [ "$status" = FAIL ]; then
    awk '/^test result:/ {p += $4; f += $6; i += $8; n++} END {printf "passed=%d failed=%d ignored=%d suites=%d", p, f, i, n}' "$log_dir/$1.log"
  else
    printf 'n/a'
  fi
}

prune_binaries() {
  local dir
  for dir in "$CARGO_TARGET_DIR/debug/deps" "$cross_target_dir"/*/debug/deps; do
    [ -d "$dir" ] || continue
    find "$dir" -maxdepth 1 -type f -perm -u+x ! -name '*.so' ! -name '*.*' -delete
  done
}

for name in $steps_all; do
  run_step "$name"
done

rm -rf -- "$config_dir" && trap - EXIT
[ -n "${GATE_KEEP_BINARIES:-}" ] || prune_binaries

changed=0
state_after=$(tree_state) || state_after="unreadable"
if [ "$state_after" != "$state_before" ]; then
  changed=1
  echo "the git state changed during the run" >&2
fi

if [ "$failed" -gt 0 ] || [ "$changed" -eq 1 ]; then
  verdict=FAIL
  code=1
elif [ "$fast" -eq 1 ]; then
  verdict=FAST-PASS
  code=3
elif [ "$skip_count" -gt 0 ]; then
  verdict=PASS-WITH-SKIPS
  code=3
elif [ "$allow_dirty" -eq 1 ]; then
  verdict=PASS-ALLOW-DIRTY
  code=3
else
  verdict=PASS
  code=0
fi

cross_ran=0
for name in check-macos clippy-macos check-windows clippy-windows; do
  status_name="status_${name//-/_}"
  if [ "${!status_name:-}" = PASS ]; then
    cross_ran=1
  fi
done

{
  printf 'GATE %s head=%s tree=%s elapsed=%ss\n' "$verdict" "$head_sha" "$tree_sha" "$((SECONDS - started))"
  printf 'toolchain: %s on %s\n' "$(rustc -V)" "$(uname -sm)"
  printf 'steps: %s\n' "$summary"
  printf 'tests: workspace %s | linux-audio %s\n' "$(count_tests test)" "$(count_tests test-linux-audio)"
  [ -z "$ignored_env" ] || printf 'ignored environment:%s\n' "$ignored_env"
  [ "$changed" -eq 0 ] || printf 'the head, tree or working-tree state differs from the start of the run\n'
  [ "$cross_ran" -eq 0 ] || printf 'not proven by the macOS and Windows steps: linking, running, file-system semantics, real audio and MIDI devices\n'
  printf 'logs: %s\n' "$log_dir"
} | tee "$log_dir/summary.txt" || { echo "gate summary could not be saved" >&2; exit 1; }

exit "$code"
