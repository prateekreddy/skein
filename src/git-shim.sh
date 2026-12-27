# The body of the `git` shim every box is given in place of `git` (SKEIN-1518, slice 7): a push to
# a repository this box holds no write token for files the ask and still runs, and a GitHub call
# that cannot connect says what the owner can do about it. Why, and what it is not, is said where
# the start builds it (`fleet::binds`).
#
# Not a script on its own. `skein box-start` writes each box's shim as `#!/bin/sh`, then the
# five values that are the box's own, then this file, which it carries (`GIT_SHIM_SH`):
#
#   skein_box   the box's name
#   skein_asks  the `skein` whose `box-request write` files the ask
#   skein_git   the real `git`, bound into the box at `<box root>/bin/git.real`
#   skein_blocked  what to say when the sandbox's network policy refuses GitHub, empty for a fleet
#                  that runs where there is none
#   skein_unreached  what to say when GitHub did not answer and no more is known
#
# Static, so the same bytes serve every box; `fleet::launcher_revision` hashes it with the
# launcher.

# Not a push, or nothing scoped: be git, immediately and with no further thought.
[ -n "${SKEIN_GIT_TOKENS-}" ] || exec "$skein_git" "$@"

# No answer vs an auth answer (SKEIN-548, SKEIN-926). A scoped box reaches GitHub direct (its start
# puts the GitHub hosts in NO_PROXY) or through skein's broker (HTTPS_PROXY), so where GitHub cannot
# be reached git fails with a bare transport error. `skein_reach_hint` says what that is, and only
# when GitHub did not answer: the probe goes the way git goes, by that same environment, and any HTTP
# status means GitHub answered (a 401/403 is an auth answer), so `curl` without `-f` exits 0 and no
# hint prints. The probe target is overridable for tests via `$SKEIN_GITHUB_REACH_URL`, the same seam
# shape as `$SKEIN_GITHUB_API`.
#
# A connection that dropped fails as one the sandbox's network policy refuses does, so it is called a
# wall only when that is known: the box goes to GitHub direct, the sandbox's own proxy gets there or
# is what refuses, and direct still fails after it. `health::reach` tells the two apart the same way.
skein_reaches() {
  curl -sS -o /dev/null -m 5 --connect-timeout 3 "$@" \
    "${SKEIN_GITHUB_REACH_URL:-https://api.github.com/}" 2>/dev/null
}
skein_reach_hint() {
  command -v curl >/dev/null 2>&1 || return 0
  ! skein_reaches >/dev/null || return 0
  hint="$skein_unreached"
  case "${skein_blocked:+,${NO_PROXY-},}" in
    *,api.github.com,*)
      # What the proxy answered, then GitHub's answer through it. A 5xx is the proxy's own word for a
      # host it could not reach.
      [ -z "${HTTPS_PROXY-}" ] || case "$(skein_reaches -x "$HTTPS_PROXY" --noproxy '' \
        -w '%{http_connect} %{http_code}')" in
        403\ * | *\ [1-4][0-9][0-9])
          ! skein_reaches >/dev/null || return 0
          hint="$skein_blocked" ;;
      esac ;;
  esac
  printf '%s\n' "$hint" >&2
}

# Run the real git, then — only if it failed — add that hint. Used on the paths that
# actually reach GitHub, so a passthrough (`status`, `log`) still execs immediately below and pays
# nothing. Exits with git's own code, so nothing downstream sees a difference on success.
#
# A command that may push where the shim cannot read (`unsure`) says so too, and how to ask.
skein_git_run() {
  "$skein_git" "$@"
  rc=$?
  if [ "$rc" -ne 0 ]; then
    skein_reach_hint
    [ -z "$unsure" ] || printf '%s\n' "skein: \`git $verb\` may push, and skein cannot tell where to, so the owner was not asked. If GitHub refused a push, ask for write access to that repository with skein_request_write." >&2
  fi
  exit "$rc"
}

# Find the verb, and how many words come before it. It is not always $1 — `git -C dir push` and
# `git -c k=v push` are ordinary — and an option that takes its value as a separate word must not
# have that value mistaken for the verb. An option that has git print something and stop leaves no
# verb at all: `git --help push` shows a page.
skein_verb() {
  verb=''
  before=0
  skip=0
  for arg in "$@"; do
    if [ "$skip" = 1 ]; then
      skip=0
    else
      case "$arg" in
        -C | -c | --git-dir | --work-tree | --namespace | --config-env | --attr-source) skip=1 ;;
        -h | --help | -v | --version | --exec-path | --html-path | --man-path | --info-path | --list-cmds=*)
          return ;;
        -*) ;;
        *) verb="$arg"; return ;;
      esac
    fi
    before=$((before + 1))
  done
}

# Ask git something, as the command would be run: `skein_asked N W1 .. WN "$@"` gives the real git
# the options the command has before its verb and then the N words, so `git -C dir push` is asked
# about in `dir`.
skein_asked() {
  words="$1"
  shift
  n=0
  while [ "$n" -lt "$words" ]; do
    set -- "$@" "$1"
    shift
    n=$((n + 1))
  done
  # Now the command's own words, then the N.
  last=$(($# - words))
  n=0
  for arg in "$@"; do
    [ "$n" = 0 ] && set --
    if [ "$n" -lt "$before" ] || [ "$n" -ge "$last" ]; then
      set -- "$@" "$arg"
    fi
    n=$((n + 1))
  done
  "$skein_git" "$@" 2>/dev/null
}

# Where the push goes: the first bare word after the verb, else what `--repo` names, else what the
# configuration says. An option of `push` that takes a separate value is not the remote, and a push
# asked for its help is not a push. Git takes options after the remote too, so every word is read.
#
# Sets `asks` when this box has no token for it, with the repository in `owner` and `name` and the
# branch in `branch`; `held` when it has one, or the push is only a dry run; neither for a
# repository elsewhere; and no `verb` when it only asked for help.
skein_push() {
  remote=''
  dry=''
  bare=''
  repo=''
  n=0
  skip=''
  for arg in "$@"; do
    n=$((n + 1))
    [ "$n" -gt "$((before + 1))" ] || continue
    if [ -n "$skip" ]; then
      [ "$skip" = repo ] && repo="$arg"
      skip=''
      continue
    fi
    if [ -n "$bare" ]; then
      [ -n "$remote" ] || remote="$arg"
      continue
    fi
    case "$arg" in
      -h | --help) verb=''; return ;;
      --) bare=1 ;;
      --repo) skip=repo ;;
      --repo=*) repo="${arg#--repo=}" ;;
      --push-option | --receive-pack | --exec | --recurse-submodules) skip=value ;;
      # The shortest of it git takes is `--dr`, and the last of the two said is the one that counts.
      --dr*) dry=1 ;;
      --no-dr*) dry='' ;;
      --*) ;;
      # Short options can share a word (`-nv`), and `o` takes the rest of its word, or the next one.
      -*)
        flags="${arg%%o*}"
        case "$flags" in *n*) dry=1 ;; esac
        [ "$arg" != "${flags}o" ] || skip=value ;;
      *) [ -n "$remote" ] || remote="$arg" ;;
    esac
  done
  # A dry run pushes nothing, so there is nothing to ask for.
  if [ -n "$dry" ]; then
    held=1
    return
  fi
  [ -n "$remote" ] || remote="$repo"
  skein_goes "$@"
}

# `git subtree push --prefix=DIR REPOSITORY REFSPEC` runs git's own `git push REPOSITORY`, past this
# shim. It has no dry run, and without both words it pushes nothing.
skein_subtree() {
  remote=''
  does=''
  n=0
  skip=''
  for arg in "$@"; do
    n=$((n + 1))
    [ "$n" -gt "$((before + 1))" ] || continue
    if [ -n "$skip" ]; then
      skip=''
      continue
    fi
    case "$arg" in
      -h | --help) return ;;
      -P | -b | -m | --prefix | --annotate | --branch | --onto | --message) skip=1 ;;
      -*) ;;
      *)
        if [ -z "$does" ]; then
          [ "$arg" = push ] || return
          does=push
        elif [ -z "$remote" ]; then
          remote="$arg"
        else
          verb=push
        fi ;;
    esac
  done
  [ "$verb" != push ] || skein_goes "$@"
}

# The file called $2 in $1, in whatever case it is spelled there: GitHub reads `Acme/Tools` and
# `acme/tools` as one repository, and the host names each file as the repo was added or granted, which
# need not be as this checkout spells it (SKEIN-2142). $1/$2 when there is none.
skein_file() {
  if [ ! -e "$1/$2" ]; then
    set -- "$1" "$2" "$(ls "$1" 2>/dev/null | grep -ixF -e "$2" | head -n 1)"
  fi
  printf '%s/%s' "$1" "${3:-$2}"
}

# Which repository a push to `remote` is to, or a push that names none when that is empty. Sets what
# `skein_push` says.
skein_goes() {
  # No command of git's names the remote of a bare push on every HEAD (`@{push}` and `for-each-ref`
  # need a branch with a commit, and the first a branch the other side has), so its settings are read
  # in the order `git push` reads them. With none set it is the only remote there is, else `origin`.
  if [ -z "$remote" ]; then
    branch="$(skein_asked 3 symbolic-ref -q HEAD "$@" || true)"
    branch="${branch#refs/heads/}"
    for key in "branch.$branch.pushRemote" remote.pushDefault "branch.$branch.remote"; do
      remote="$(skein_asked 3 config --get "$key" "$@" || true)"
      [ -z "$remote" ] || break
    done
  fi
  if [ -z "$remote" ]; then
    remote="$(skein_asked 1 remote "$@" || true)"
    case "$remote" in
      '' | *"
"*) remote=origin ;;
    esac
  fi

  # Git says which URLs that is: `remote show -n` reads the configuration and not the network, takes
  # a URL as well as a name, and applies `pushurl`, `pushInsteadOf` and `insteadOf` as a push does. A
  # remote can have several push URLs, and one push goes to them all: the ask is for the first this
  # box has no token for. Only github.com's count; anything else is not ours to have an opinion about.
  #
  # A host that is a name for GitHub in ~/.ssh/config is one of those: skein gives a box no ssh key,
  # and what the owner can grant is a token, which git uses over https only, so asking would not make
  # that push work. (`git@github.com:` is rewritten to https in a box; such a name is not.)
  while IFS= read -r line; do
    case "$line" in
      '  Push  URL: '*) rest="${line#'  Push  URL: '}" ;;
      *) continue ;;
    esac
    # Its ssh answers at `ssh.github.com` too, on port 443. What follows the host's colon is a port in
    # an address with a scheme, and the path in one without.
    scheme="${rest%%://*}"
    [ "$scheme" != "$rest" ] || scheme=''
    rest="${rest#*://}"
    rest="${rest##*@}"
    case "$rest" in
      github.com[:/]* | ssh.github.com[:/]*) ;;
      *) continue ;;
    esac
    path="${rest#*github.com}"
    [ -z "$scheme" ] || path="${path#:*/}"
    path="${path#:}"
    path="${path#/}"
    owner="${path%%/*}"
    name="${path#*/}"
    name="${name%%/*}"
    name="${name%.git}"
    case "$owner" in '' | *[!A-Za-z0-9._-]* | -*) continue ;; esac
    case "$name" in '' | *[!A-Za-z0-9._-]* | -*) continue ;; esac
    if [ -r "$(skein_file "$SKEIN_GIT_TOKENS" "${owner}%2F${name}")" ]; then
      held=1
    else
      asks=1
      break
    fi
  done <<URLS
$(LC_ALL=C; export LC_ALL; skein_asked 4 remote show -n "$remote" "$@")
URLS
  [ -z "$asks" ] || branch="$(skein_asked 3 rev-parse --abbrev-ref HEAD "$@" || echo '?')"
}

# What the command is, once git has put an alias's words in the alias's place: `verb`, and for a push
# what `skein_push` sets. The words made here are only read. Git runs the command as it was given.
#
# An alias is split at its spaces, and one with quotes that has `push` in it as git splits it. One
# that is a shell command (`!…`) is not read: git runs it with its own `git` first on the PATH, and
# only running it says what it does. With `push` in it, it may push (`unsure`); one that runs a script
# that pushes is not known from any other.
#
# Nor is it read where `git lfs push` sends: the server can be set in `.lfsconfig` and in settings of
# its own, which only git-lfs reads. The files a push needs go with `git push`, which asks.
skein_read() {
  case "$verb" in
    push) skein_push "$@"; return ;;
    subtree) skein_subtree "$@"; return ;;
    lfs)
      shift "$((before + 1))"
      [ "${1-}" != push ] || unsure=1
      return ;;
    # Git's own commands, which no alias can stand for: nothing is asked for the ones a box runs all
    # day. One missing here costs a read of the configuration.
    '' | add | am | apply | archive | bisect | blame | branch | bundle | cat-file | check-attr | \
      check-ignore | check-ref-format | checkout | checkout-index | cherry | cherry-pick | clean | \
      clone | commit | commit-graph | commit-tree | config | count-objects | credential | describe | \
      diff | diff-files | diff-index | diff-tree | difftool | fast-export | fast-import | fetch | \
      fetch-pack | for-each-ref | format-patch | fsck | gc | grep | hash-object | help | \
      index-pack | init | log | ls-files | ls-remote | ls-tree | maintenance | merge | \
      merge-base | merge-file | merge-tree | mergetool | mv | name-rev | notes | pack-objects | \
      pack-refs | patch-id | prune | pull | range-diff | read-tree | rebase | receive-pack | \
      reflog | remote | repack | replace | rerere | reset | restore | rev-list | rev-parse | \
      revert | rm | send-pack | shortlog | show | show-ref | sparse-checkout | stage | stash | \
      status | stripspace | submodule | switch | symbolic-ref | tag | unpack-objects | \
      update-index | update-ref | upload-pack | var | verify-commit | verify-pack | verify-tag | \
      version | whatchanged | worktree | write-tree) return ;;
  esac
  # An alias can name another. Git refuses one that comes back to itself.
  deep=$((deep + 1))
  [ "$deep" -le 10 ] || return
  alias="$(skein_asked 3 config --get "alias.$verb" "$@")" || return
  lines=''
  case "$alias" in
    '!'*push*) unsure=1; return ;;
    '' | '!'*) return ;;
    *push*[\"\'\\]* | *[\"\'\\]*push*)
      # One word a line, without its quotes.
      lines=1
      alias="$(printf '%s\n' "$alias" | xargs printf '%s\n' 2>/dev/null)" || return ;;
  esac
  n=0
  for arg in "$@"; do
    [ "$n" -gt 0 ] || set --
    if [ "$n" -eq "$before" ]; then
      set -f
      [ -z "$lines" ] || IFS='
'
      # Unquoted: its words.
      set -- "$@" $alias
      unset IFS
      set +f
    else
      set -- "$@" "$arg"
    fi
    n=$((n + 1))
  done
  skein_verb "$@"
  skein_read "$@"
}

held=''
asks=''
unsure=''
deep=0
skein_verb "$@"
skein_read "$@"

# Push falls through to the write-request logic below. The other GitHub-reaching verbs run through
# `skein_git_run`, so a box GitHub does not answer gets the hint on a fetch or clone too, not
# only on a push, and so does one that may push. Everything else is git, immediately.
[ -z "$unsure" ] || skein_git_run "$@"
case "$verb" in
  push) ;;
  fetch | pull | clone | ls-remote | fetch-pack) skein_git_run "$@" ;;
  *) exec "$skein_git" "$@" ;;
esac

# A token for it means this box may write it: nothing to say, get out of the way (but still add the
# hint if the push cannot reach GitHub at all).
if [ -z "$asks" ]; then
  [ -z "$held" ] || skein_git_run "$@"
  exec "$skein_git" "$@"
fi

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
  out=$("$skein_asks" box-request write "$skein_box" "$owner/$name" "pushing $branch" 2>&1)
  filed=$?
  [ -n "$out" ] && printf '%s\n' "$out" >&2
fi
cat >&2 <<WHY
skein: this box's GitHub helper hands a token to push with only to this box's own repository, so
nothing here lets it push to $owner/$name. That is deliberate, not a misconfiguration —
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
