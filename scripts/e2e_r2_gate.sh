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
  (default, --r2)  Full R2 gate: cleanroom scan, zero unwired stub check,
                   per-crate cargo fmt --check across all 12 workspace crates,
                   cargo clippy --locked --workspace --all-targets -- -D warnings,
                   all [R2] + [BASE] E2E suites (e2e_r2_* without --include-ignored),
                   purloom-mcp, purloom-plugin-host, and purloom-interchange tests.
  --baseline       Baseline verification: cleanroom scan, cargo fmt --check,
                   cargo clippy, and active [BASE] E2E suites only.
EOF
      exit 0
      ;;
    *)
      echo "unknown option: $arg" >&2
      exit 2
      ;;
  esac
done

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

export CARGO_TERM_COLOR=never
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"
if [ -n "${CARGO_JOBS:-}" ]; then
  case "$CARGO_JOBS" in
    -j*) jobs_flag="$CARGO_JOBS" ;;
    *) jobs_flag="-j$CARGO_JOBS" ;;
  esac
else
  jobs_flag=""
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
    \) -print | grep -q .; then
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
  if find docs/research/ -type f ! \( -name '*.md' -o -name '*.svg' -o -name '*.png' -o -name '*.txt' \) | grep -q .; then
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

echo "==> [2/4] cargo fmt --check (per-crate across workspace)"
for crate in \
  purloom-core \
  purloom-audio-io \
  purloom-dsp \
  purloom-devices \
  purloom-engine \
  purloom-plugin-host \
  purloom-interchange \
  purloom-canvas \
  purloom-gfx \
  purloom-ui \
  purloom-app \
  purloom-mcp
do
  cargo fmt --check -p "$crate"
done

echo "==> [3/4] cargo clippy --locked --workspace --all-targets -- -D warnings"
# shellcheck disable=SC2086
cargo clippy --locked --workspace --all-targets $jobs_flag -- -D warnings

echo "==> [4/4] E2E test suites (mode=$mode)"
if [ "$mode" = "r2" ]; then
  if grep -rn "R2 behavioral stub" crates/purloom-app/tests/e2e_r2_*.rs 2>/dev/null; then
    echo "ERROR: unwired R2 behavioral stub test(s) remaining in crates/purloom-app/tests/e2e_r2_*.rs" >&2
    exit 1
  fi
  # shellcheck disable=SC2086
  cargo test --locked -p purloom-app --test 'e2e_r2_*' $jobs_flag
  # shellcheck disable=SC2086
  cargo test --locked -p purloom-mcp $jobs_flag
  if grep -q "purloom-plugin-host" Cargo.toml; then
    # shellcheck disable=SC2086
    cargo test --locked -p purloom-plugin-host $jobs_flag
  fi
  if grep -q "purloom-interchange" Cargo.toml; then
    # shellcheck disable=SC2086
    cargo test --locked -p purloom-interchange $jobs_flag
  fi
else
  # shellcheck disable=SC2086
  cargo test --locked -p purloom-app --test 'e2e_r2_*' $jobs_flag
fi

echo "E2E R2 GATE ($mode): PASS"
