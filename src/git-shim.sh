# The body of the `git` shim every box is given in place of `git` (SKEIN-1518, slice 7): a push to
# a repository this box holds no write token for files the ask and still runs, and a GitHub call
# that cannot connect says which network policy blocks it. Why, and what it is not, is said where
# the start builds it (`fleet::binds`).
#
# Not a script on its own. `skein box-start` writes each box's shim as `#!/bin/sh`, then the
# four values that are the box's own, then this file, which it carries (`GIT_SHIM_SH`):
#
#   skein_box   the box's name
#   skein_asks  the `skein` whose `box-request write` files the ask
#   skein_git   the real `git`, bound into the box at `<box root>/bin/git.real`
#   skein_fleet the sandbox's name, for the network-policy command (empty when not told)
#
# Static, so the same bytes serve every box; `fleet::launcher_revision` hashes it with the
# launcher.

# Not a push, or nothing scoped: be git, immediately and with no further thought.
[ -n "${SKEIN_GIT_TOKENS-}" ] || exec "$skein_git" "$@"

# Blocked egress vs an auth answer (SKEIN-548, SKEIN-926). A scoped box reaches GitHub DIRECT (the
# box's start puts the GitHub hosts in NO_PROXY), so if the host's deny-by-default network policy blocks
# GitHub the connection never lands and git fails with a bare transport error — which an agent reads
# as "retry", not "ask the person to change a policy". `skein_reach_hint` says the one thing that
# fixes it, and ONLY on a real block: a DIRECT probe that comes back with any HTTP status means
# GitHub answered (a 401/403 is an auth answer, not a block), so `curl` without `-f` exits 0 and no
# hint prints; it exits non-zero only when the transport itself failed to connect. The probe target
# is overridable for tests via `$SKEIN_GITHUB_REACH_URL`, the same seam shape as `$SKEIN_GITHUB_API`.
skein_reach_hint() {
  command -v curl >/dev/null 2>&1 || return 0
  if curl -sS --noproxy '*' -o /dev/null -m 5 --connect-timeout 3 \
      "${SKEIN_GITHUB_REACH_URL:-https://api.github.com/}" >/dev/null 2>&1; then
    return 0
  fi
  # The name is baked in at box start (`skein_fleet`, from $SKEIN_FLEET_NAME) so this command can be
  # pasted unedited. A box started by an OLDER launcher carries no name — then say that plainly. An
  # empty `--sandbox ` would be worse than the placeholder this replaced: it reads as a finished
  # command and is not one.
  if [ -n "${skein_fleet-}" ]; then
    printf '%s\n' "skein: GitHub is blocked by the sandbox's network policy. This is a wall, not a fault, and nothing in this box can lift it: ask the owner with skein_ask_person to run on their host:  sbx policy allow network --sandbox $skein_fleet github.com,api.github.com" >&2
  else
    printf '%s\n' "skein: GitHub is blocked by the sandbox's network policy, and this box was never told its sandbox's name, so skein cannot finish the command. This is a wall, not a fault, and nothing in this box can lift it: ask the owner with skein_ask_person to run 'sbx ls' on their host for the name, then: sbx policy allow network --sandbox THAT-NAME github.com,api.github.com" >&2
  fi
}

# Run the real git, then — only if it failed — add the blocked-egress hint. Used on the paths that
# actually reach GitHub, so a passthrough (`status`, `log`) still execs immediately below and pays
# nothing. Exits with git's own code, so nothing downstream sees a difference on success.
skein_git_run() {
  "$skein_git" "$@"
  rc=$?
  [ "$rc" -ne 0 ] && skein_reach_hint
  exit "$rc"
}

# Find the verb, and how many words come before it. It is not always $1 — `git -C dir push` and
# `git -c k=v push` are ordinary — and an option that takes its value as a separate word must not
# have that value mistaken for the verb.
verb=''
before=0
skip=0
for arg in "$@"; do
  if [ "$skip" = 1 ]; then
    skip=0
  else
    case "$arg" in
      -C | -c | --git-dir | --work-tree | --namespace | --config-env | --attr-source) skip=1 ;;
      -*) ;;
      *) verb="$arg"; break ;;
    esac
  fi
  before=$((before + 1))
done

# Ask git three words, as the command would be run: `skein_asked W1 W2 W3 "$@"` gives the real git
# the options the command has before its verb, so `git -C dir push` is asked about in `dir`.
skein_asked() {
  one="$1" two="$2" three="$3"
  shift 3
  n=0
  for arg in "$@"; do
    [ "$n" = 0 ] && set --
    [ "$n" -lt "$before" ] || break
    set -- "$@" "$arg"
    n=$((n + 1))
  done
  "$skein_git" "$@" "$one" "$two" "$three" 2>/dev/null
}

# Push falls through to the write-request logic below. The other GitHub-reaching verbs run through
# `skein_git_run`, so a box blocked from GitHub gets the policy hint on a fetch or clone too, not
# only on a push. Everything else is git, immediately.
case "$verb" in
  push) ;;
  fetch | pull | clone | ls-remote | fetch-pack) skein_git_run "$@" ;;
  *) exec "$skein_git" "$@" ;;
esac

# The remote is the first bare word after the verb; absent, whatever this branch pushes to, and
# `origin` if even that is unset. Every one of these resolutions runs the REAL git
# (`skein_asked`), and an option of `push` that takes a separate value is not the remote.
remote=''
n=0
skip=0
for arg in "$@"; do
  n=$((n + 1))
  [ "$n" -gt "$((before + 1))" ] || continue
  if [ "$skip" = 1 ]; then skip=0; continue; fi
  case "$arg" in
    --repo | -o | --push-option | --receive-pack | --exec) skip=1 ;;
    -*) ;;
    *) remote="$arg"; break ;;
  esac
done
if [ -z "$remote" ]; then
  branch="$(skein_asked rev-parse --abbrev-ref HEAD "$@" || true)"
  remote="$(skein_asked config --get "branch.$branch.remote" "$@" || true)"
  [ -n "$remote" ] || remote=origin
fi

# A name becomes a URL; a URL is already one. `get-url` also applies the insteadOf rewrite, so an
# `git@github.com:` remote arrives here in the same shape as an HTTPS one.
case "$remote" in
  *://* | *@*:* | *:*/*) url="$remote" ;;
  *) url="$(skein_asked remote get-url "$remote" "$@" || true)" ;;
esac
[ -n "$url" ] || exec "$skein_git" "$@"

# owner/name, and only for github.com — anything else is not ours to have an opinion about.
rest="${url#*://}"
rest="${rest##*@}"
case "$rest" in
  github.com[:/]*) ;;
  *) exec "$skein_git" "$@" ;;
esac
path="${rest#github.com}"
path="${path#:}"
path="${path#/}"
owner="${path%%/*}"
name="${path#*/}"
name="${name%%/*}"
name="${name%.git}"
case "$owner" in '' | *[!A-Za-z0-9._-]* | -*) exec "$skein_git" "$@" ;; esac
case "$name" in '' | *[!A-Za-z0-9._-]* | -*) exec "$skein_git" "$@" ;; esac

# A token for it means this box may write it: nothing to say, get out of the way (but still add the
# blocked-egress hint if the direct push cannot reach GitHub at all).
[ -r "$SKEIN_GIT_TOKENS/${owner}%2F${name}" ] && skein_git_run "$@"

# **One push files one ask, however many shims it passes through** (SKEIN-956). A box started from a
# box runs the git behind the outer box's shim (`binds::behind_shim`), but where the start could not
# find that one, `skein_git` is the outer shim, and each would file an ask under its own box name:
# two cockpit rows for one push. The shim further out has already asked for this repo and named it
# below, so the one further in is only git.
[ "${SKEIN_GIT_ASKED-}" = "$owner/$name" ] && exec "$skein_git" "$@"

# No token. File the ask — `skein box-request write` collapses repeats, so a retrying agent does not grow
# the queue — then run the push anyway so GitHub gives its own answer alongside this one. A scoped
# box now reaches GitHub DIRECT (SKEIN-548 closed for the token's own path), so this push is bounded
# by the token: with none for this repo GitHub answers 403/404 against whatever credential the box
# holds, rather than the proxy answering as the account. The message still must NOT promise a
# particular outcome — a repo the box's read token can see still fetches — only that no WRITE grant
# for it exists here.
filed=1
if [ -x "$skein_asks" ]; then
  branch="$(skein_asked rev-parse --abbrev-ref HEAD "$@" || echo '?')"
  out=$("$skein_asks" box-request write "$skein_box" "$owner/$name" "pushing $branch" 2>&1)
  filed=$?
  [ -n "$out" ] && printf '%s\n' "$out" >&2
fi
cat >&2 <<WHY
skein: this box's GitHub helper hands its token only to this box's own repository, so
nothing here grants you $owner/$name. That is deliberate, not a misconfiguration —
re-authenticating, switching to SSH or editing the remote will not change it.
WHY
# "Approve the request above" is only true if there IS a request above. Filing can fail — the queue
# is read-only from inside a box — and pointing at a request that was never written sends someone
# to look for it in a cockpit that has nothing to show them.
if [ "$filed" = 0 ]; then
  echo "Approve the request above in the cockpit and the access appears within a minute." >&2
  echo "If this push was a mistake, take the request back with skein_withdraw and its id, and the owner is not asked." >&2
else
  echo "skein could not file the request from here, so there is nothing in the cockpit to approve, and skein_request_write files through the same path. This is a wall, not a fault: ask the owner for write access to $owner/$name with skein_ask_person." >&2
fi
SKEIN_GIT_ASKED="$owner/$name"
export SKEIN_GIT_ASKED
skein_git_run "$@"
