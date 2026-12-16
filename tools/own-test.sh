#!/bin/bash
# own-test.sh: run this worktree's tests from private copies of the executables cargo built for it.
#
# Every lane builds into one shared .target (owner, 2026-12-10), and cargo gives every worktree of
# skein the SAME paths (deps/skein-<hash>, deps/<test>-<hash>, debug/skein, debug/skein-server), so
# another lane's build replaces them under a running loop. This copies the ones cargo reports for
# THIS build, under cargo's build lock and only if they were compiled in this worktree, and runs
# them under bwrap with .target/debug overlaid by the private copies, because a test reaches
# skein/skein-server through a path env!() baked in at compile time, which no runtime variable can
# redirect. SKEIN_SERVER_BIN, SKEIN_BIN and
# CARGO_BIN_EXE_<bin> are exported too, pointing at the copies, for anything that reads them at runtime.
#
# usage: own-test.sh [--runs N] [--keep] <cargo test target args> [-- <test binary args>]
#        own-test.sh --from DIR [--runs N] [-- <test binary args>]     # kept copies, no build
#        own-test.sh --whose FILE    # the checkouts FILE was compiled in, one per line, and exit
#   e.g. own-test.sh --lib -- apiauth::tests
#        own-test.sh --runs 50 --keep --test cli_add_local -- skein_add_local
# With --runs N > 1 it prints a pass/fail count per test binary and the failing test names.
#
# Run from the lane's own worktree. The shared target is the main checkout's `.target`, unless
# CARGO_TARGET_DIR names another.
set -euo pipefail
die() { echo "own-test: $*" >&2; exit 2; }
main=$(cd "$(git rev-parse --git-common-dir)/.." && pwd)
export PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$main/.target} CARGO_PROFILE_DEV_DEBUG=line-tables-only
runs=1 keep= from= whose_of=
while :; do case ${1-} in
  --runs) runs=$2; shift 2 ;; --keep) keep=1; shift ;; --from) from=$2; shift 2 ;;
  --whose) whose_of=$2; shift 2 ;; *) break ;;
esac; done
cargo_args=(); while [ $# -gt 0 ] && [ "$1" != -- ]; do cargo_args+=("$1"); shift; done
if [ $# -gt 0 ]; then shift; fi   # the --

# "<fresh> <is-a-test> <path>" for every executable this build produced.
built() {
  cargo test "${cargo_args[@]}" --no-run --message-format=json-render-diagnostics \
    | jq -r 'select(.reason=="compiler-artifact" and .executable!=null) | "\(.profile.test) \(.executable)"'
}
# The checkout(s) a binary was compiled in: its debug info names rustc's working directory.
#
# A worktree is `$main/.worktrees/<name>` as a WHOLE path: the name ends at a `/`, a NUL or the end
# of the file, never in the middle of a word. Without that boundary a path the compiler laid down
# right before an unrelated literal (`…/.worktrees/rb-boxspec14` then `src…`) read as a second
# worktree, `rb-boxspec14src`, and the lane's own binary was refused as another lane's (SKEIN-1976).
# The main checkout itself is named only before `/src/`, `/tests/` or a NUL, as before: every path
# under it starts the same way. And a name is kept only if git lists it as a worktree, so a string
# that merely looks like one is not taken for a lane that built over this one.
worktrees() { git -C "$main" worktree list --porcelain | sed -n 's/^worktree //p'; }
whose() {
  grep -aoP "\Q$main\E(/\.worktrees/[A-Za-z0-9._-]+(?=/|\x00|\z)|(?=\x00|/src/|/tests/))" "$1" \
    | sort -u | grep -Fxf <(worktrees) || true
}
if [ -n "$whose_of" ]; then whose "$whose_of"; exit 0; fi

if [ -n "$from" ]; then
  dir=$from; root=$(cat "$dir/root")
else
  root=$(git rev-parse --show-toplevel); lane=$(basename "$root"); lane=${lane#rb-}
  dir=/var/tmp/skein-ownbin-$lane/$$
  [ -n "$keep" ] || trap 'rm -rf "$dir"' EXIT
  cd "$root"
  # Lanes share one target dir, so build-then-copy runs under a lock every lane's own-test takes:
  # without it another lane's build lands between this build and its copy (the usage lane lost 12
  # attempts in a row on 2026-12-14). cargo's own lock is taken inside, separately.
  exec 8> /var/tmp/skein-owntest-build.lock; flock 8
  for attempt in 1 2 3; do
    rm -rf "$dir"; mkdir -p "$dir/debug" "$dir/tests"; echo "$root" > "$dir/root"
    list=$(built) || die "cargo test --no-run failed"
    [ -n "$list" ] || die "cargo reported no executables for: ${cargo_args[*]}"
    # Copy holding cargo's own build lock, so no other lane's cargo can write while we look and copy,
    # and only if every executable was compiled in THIS worktree (another lane may have built since).
    exec 9> "$CARGO_TARGET_DIR/debug/.cargo-build-lock"; flock 9
    foreign=
    while read -r test exe; do
      if [ "$(whose "$exe")" != "$root" ]; then foreign="$exe ($(whose "$exe" | xargs))"; break; fi
      if [ "$test" = true ]; then dst=$dir/tests/${exe##*/}; else dst=$dir/debug/${exe##*/}; fi
      cat "$exe" > "$dst"; chmod +x "$dst"
    done <<< "$list"
    exec 9>&-
    if [ -z "$foreign" ]; then (cd "$dir" && shopt -s nullglob && sha256sum debug/* tests/* > copies.sha); break; fi
    echo "own-test: another lane built over $foreign before the copy (attempt $attempt of 3)" >&2
    # Said whole, because the tempting next step is plain `cargo test`, and that is the race this
    # script exists for: its CARGO_BIN_EXE_skein is the shared .target/debug/skein, which another
    # lane's build replaces with its own skein under the running tests (43 false failures in
    # fleet_launch, SKEIN-1976).
    if [ "$attempt" = 3 ]; then die "gave up after 3 attempts: other lanes kept building into the shared target.
  Do not fall back to plain \`cargo test\`: its tests run whichever lane's skein and skein-server
  were built last, so what it reports may not be this worktree's code.
  Instead: run this same command again in a minute (the builds it lost to will have finished), or
  run the test on GitHub CI through a try branch (try/<name> with a .ci-try.toml, CONTRIBUTING.md,
  \"Trying one test on CI\")."; fi
  done
  exec 8>&-
  git -C "$root" log -1 --format='own-test: copies of %h %s' >&2
  if [ -n "$keep" ]; then echo "own-test: kept in $dir (rerun: own-test.sh --from $dir --runs N -- ...)" >&2; fi
fi

# What cargo itself gives a test it runs: the [env] table of .cargo/config.toml (SKEIN_TEST=1 and the
# forced-empty SKEIN_HOME/SKEIN_FLEET_ROOT that keep tests off the live store) and CARGO_MANIFEST_DIR.
mapfile -t envs < <(python3 -I - "$root/.cargo/config.toml" <<'EOF'
import os, sys, tomllib
try: table = tomllib.load(open(sys.argv[1], "rb")).get("env", {})
except FileNotFoundError: table = {}
for k, v in table.items():
    v = v if isinstance(v, dict) else {"value": v}
    if v.get("force") or k not in os.environ: print(f"{k}={v['value']}")
EOF
)
envs+=("CARGO_MANIFEST_DIR=$root")
for b in "$dir"/debug/*; do if [ -e "$b" ]; then envs+=("CARGO_BIN_EXE_${b##*/}=$b"); fi; done
if [ -e "$dir/debug/skein" ]; then envs+=("SKEIN_BIN=$dir/debug/skein"); fi
if [ -e "$dir/debug/skein-server" ]; then envs+=("SKEIN_SERVER_BIN=$dir/debug/skein-server"); fi

run() {   # run <test copy> <args...>, refusing a copy that changed since it was made
  (cd "$dir" && sha256sum --quiet --status -c copies.sha) || die "a copy in $dir changed since it was made"
  env "${envs[@]}" bwrap --dev-bind / / --ro-bind "$dir/debug" "$CARGO_TARGET_DIR/debug" --chdir "$root" -- "$@"
}

status=0; : > "$dir/failed"
for t in "$dir"/tests/*; do
  if [ "$runs" = 1 ]; then run "$t" "$@" || status=1; continue; fi
  pass=0 fail=0
  for _ in $(seq "$runs"); do
    (cd "$dir" && sha256sum --quiet --status -c copies.sha) || die "a copy in $dir changed since it was made"
    if out=$(run "$t" "$@" 2>&1); then pass=$((pass+1)); else
      fail=$((fail+1)); grep -E '^test .* FAILED$' <<< "$out" >> "$dir/failed" || true; fi
  done
  echo "${t##*/}: $pass passed, $fail failed of $runs"; [ "$fail" = 0 ] || status=1
done
if [ -s "$dir/failed" ]; then sort "$dir/failed" | uniq -c; fi
exit $status
