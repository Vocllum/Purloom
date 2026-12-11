#!/usr/bin/env bash
set -uo pipefail

usage() {
  printf '%s\n' \
    'usage: scripts/mac-test.sh <git ref>   (for example origin/main)' \
    'archives the ref, copies it to the Mac over ssh and runs the macOS tests there: cargo test --workspace, a release build, purloom demo and purloom devices (no sound)' \
    'the remote tests, build and smoke commands use a temporary HOME' \
    'exit status: 0 everything passed; 1 a test or build step failed; 2 a precondition failed (also a host that is not a Mac); 3 the Mac has no rustup; 4 the toolchain could not be installed or verified; 255 ssh failed' \
    'environment: MAC_HOST (ssh host, default mac), MAC_DIR (one directory name under the home of the Mac user, default pluto-mactest), MAC_MIRROR (ustc by default; official uses the Rust servers directly)'
}

die() {
  printf 'MAC-TEST ERROR %s\n' "$1" >&2
  exit 2
}

case "${1:-}" in
  -h | --help)
    usage
    exit 0
    ;;
  '' | -*)
    usage >&2
    exit 2
    ;;
esac
ref="$1"

host="${MAC_HOST:-mac}"
remote_dir="${MAC_DIR:-pluto-mactest}"
mirror="${MAC_MIRROR:-ustc}"
case "$host" in
  '' | -* | *[!A-Za-z0-9_.@:-]*) die "MAC_HOST must be an ssh host name without spaces or a leading dash" ;;
esac
case "$remote_dir" in
  '' | *[!A-Za-z0-9_-]*) die "MAC_DIR must be one plain directory name of letters, digits, - and _" ;;
esac
case "$mirror" in
  ustc | official) ;;
  *) die "MAC_MIRROR must be ustc or official" ;;
esac

for tool in git ssh scp curl awk; do
  command -v "$tool" > /dev/null || die "$tool is not on PATH"
done

repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel) || die "not inside a git checkout"
sha=$(git -C "$repo" rev-parse --short=12 "$ref^{commit}") || die "unknown ref $ref"
channel=$(git -C "$repo" show "$ref:rust-toolchain.toml" | sed -n 's/^channel = "\(.*\)"$/\1/p')
[ -n "$channel" ] || die "no channel in rust-toolchain.toml at $ref"

manifest_hash=none
if [ "$mirror" = ustc ]; then
  manifest_hash=$(curl -sSf --max-time 60 "https://static.rust-lang.org/dist/channel-rust-$channel.toml.sha256" | awk '{print $1}')
  case "$manifest_hash" in
    *[!0-9a-f]* | '') die "could not read the official manifest hash for $channel" ;;
  esac
  [ "${#manifest_hash}" -eq 64 ] || die "could not read the official manifest hash for $channel"
fi

name="pluto-$sha"
work=$(mktemp -d) || die "mktemp failed"
log="$work/mac-$sha.log"
ssh_opts=(-o BatchMode=yes -o ConnectTimeout=15 -o ServerAliveInterval=15 -o ServerAliveCountMax=8)

git -C "$repo" archive --format=tar.gz --prefix="$name/" -o "$work/$name.tar.gz" "$sha" || die "git archive failed"
ssh "${ssh_opts[@]}" "$host" "mkdir -p ~/$remote_dir" || die "cannot reach $host over ssh"
scp -q "${ssh_opts[@]}" "$work/$name.tar.gz" "$host:$remote_dir/" || die "scp failed"
rm -f "$work/$name.tar.gz"

ssh "${ssh_opts[@]}" "$host" "bash -s" "$name" "$remote_dir" "$channel" "$mirror" "$manifest_hash" << 'REMOTE' 2>&1 | tee "$log"
set -u
name="$1"
dir="$HOME/$2"
channel="$3"
mirror="$4"
manifest_hash="$5"
[ "$(uname -s)" = Darwin ] || { echo "this host is not a Mac: $(uname -sm)"; exit 2; }
echo "host: $(uname -sm)"
export PATH="$HOME/.cargo/bin:$PATH"
cd "$dir" || exit 2
rm -f "$name-test.log"
command -v rustup > /dev/null || { echo "no rustup on this Mac"; exit 3; }
cargo_flags=""
if [ "$mirror" = ustc ]; then
  export RUSTUP_DIST_SERVER=https://mirrors.ustc.edu.cn/rust-static
  export RUSTUP_UPDATE_ROOT=https://mirrors.ustc.edu.cn/rust-static/rustup
  cargo_flags='--config source.crates-io.replace-with="ustc" --config source.ustc.registry="sparse+https://mirrors.ustc.edu.cn/crates.io-index/"'
fi
if ! rustup run "$channel" cargo clippy --version > /dev/null 2>&1 < /dev/null; then
  if [ "$mirror" = ustc ]; then
    mirrored=$(curl -sSf --max-time 60 "$RUSTUP_DIST_SERVER/dist/channel-rust-$channel.toml.sha256" | awk '{print $1}')
    [ "$mirrored" = "$manifest_hash" ] || { echo "the mirror's manifest for $channel differs from the official one"; exit 4; }
  fi
  rustup toolchain install "$channel" --profile minimal --component rustfmt --component clippy < /dev/null || exit 4
fi
tar xzmf "$name.tar.gz" || exit 2
rm -f "$name.tar.gz"
cd "$name" || exit 2
export CARGO_TARGET_DIR="$dir/target" CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_TERM_COLOR=never
rustup show active-toolchain < /dev/null
test_home=$(mktemp -d "$dir/.purloom-config.XXXXXX") || { echo "cannot create an isolated HOME"; exit 2; }
trap 'rm -rf -- "$test_home"' EXIT
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export HOME="$test_home"
log="$dir/$name-test.log"
nice -n 10 cargo test --locked --workspace --no-fail-fast $cargo_flags < /dev/null 2>&1 | tee "$log" | grep -E --line-buffered "^test result|FAILED|panicked|error(\[|:)"
tests_rc=${PIPESTATUS[0]}
echo "tests exit: $tests_rc"
awk '/^test result:/ {p += $4; f += $6; i += $8; s++} END {printf "tests: passed=%d failed=%d ignored=%d suites=%d\n", p, f, i, s}' "$log"
nice -n 10 cargo build --locked --release -p purloom-app $cargo_flags < /dev/null 2>&1 | tail -n 3
build_rc=${PIPESTATUS[0]}
echo "release build exit: $build_rc"
demo_rc=1
devices_rc=1
if [ "$build_rc" -eq 0 ]; then
  mkdir -p "$dir/$name/demo-out"
  "$CARGO_TARGET_DIR/release/purloom" demo "$dir/$name/demo-out" < /dev/null 2>&1 | tail -n 5
  demo_rc=${PIPESTATUS[0]}
  echo "demo exit: $demo_rc"
  "$CARGO_TARGET_DIR/release/purloom" devices < /dev/null 2>&1 | tail -n 10
  devices_rc=${PIPESTATUS[0]}
  echo "devices exit: $devices_rc"
fi
final=0
[ "$tests_rc" -eq 0 ] && [ "$build_rc" -eq 0 ] && [ "$demo_rc" -eq 0 ] && [ "$devices_rc" -eq 0 ] || final=1
echo "REMOTE-DONE exit=$final"
exit "$final"
REMOTE
rc=${PIPESTATUS[0]}
if [ "$rc" -eq 0 ] && ! grep -q '^REMOTE-DONE exit=0$' "$log"; then
  printf 'MAC-TEST ERROR the remote script ended without its final line\n' >&2
  rc=1
fi
full_log="$work/$name-test.log"
scp -q "${ssh_opts[@]}" "$host:$remote_dir/$name-test.log" "$work/" 2> /dev/null || full_log=unavailable

printf 'MAC-TEST %s head=%s channel=%s mirror=%s exit=%s log=%s full-test-log=%s\n' "$([ "$rc" -eq 0 ] && echo PASS || echo FAIL)" "$sha" "$channel" "$mirror" "$rc" "$log" "$full_log"
exit "$rc"
