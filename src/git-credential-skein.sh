#!/bin/sh
# The credential git asks for, chosen by which repository it is asking about.
#
# Installed beside `box-session.sh` in the fleet root and wired in per box as
# `credential.helper`, with `credential.useHttpPath=true` — without that flag git sends only the
# host, every GitHub URL looks identical here, and the whole point (a different answer per
# repository) is impossible.
#
# Every credential this helper can hand over is a FILE the host placed under $SKEIN_GIT_TOKENS; none
# is read from the environment (there is no $SKEIN_GH_READ, and there never was one anything read).
# The difference between the files is the boundary:
#
#   * $SKEIN_GIT_TOKENS/<owner>%2F<name> — a GitHub App installation token (or a per-repo PAT)
#     scoped to that ONE repository, with write. Placed by the host for the box's own repo, and for
#     any repo its owner has granted in the cockpit. Refreshed before it expires; never minted here,
#     because that would need the App's private key, which no box will ever hold.
#   * $SKEIN_GIT_TOKENS/read/<owner>%2F<name> — a token that reads that ONE repository and cannot
#     push to it, for one its owner granted for reading only.
#   * $SKEIN_GIT_TOKENS/read/<owner> — a read-only installation token, everything the App is
#     installed on for that owner. One file per owner, because an installation token belongs to one
#     installation. The default answer for a repo with no write file.
#   * $SKEIN_GIT_TOKENS/read/_any — the optional cross-repo read-only PAT, for someone who wanted
#     reads without an App. Absent in the ordinary setup.
#
# The lookup itself is below (`for candidate in …`), narrowest first; this list is only what the
# files mean.
#
# While the fleet's GitHub broker answers (SKEIN-2002, `src/ghbroker/`), each of these files holds a
# placeholder instead of its token, and this helper hands the placeholder over unchanged: the broker,
# outside the box, swaps it for the token on the way to GitHub, and only for a request about the
# repository the file was placed for.
#
# So this helper hands over a write credential exactly where a token file exists, and nothing
# anywhere else. GitHub enforces that server-side, which makes it a real bound on the token — and
# not on the box: see the note at the foot of this file, and SKEIN-548.
#
# **Never fails loudly.** A helper that errors takes down every git operation in the box, including
# the reads that were always allowed. Every unexpected shape here exits 0 with no output, which git
# reads as "this helper has nothing" and moves on to the next one. The one thing it says is a line
# on stderr when a GitHub repository has no token here at all (below), and it still exits 0.

case "${1-}" in
  get) ;;
  # `store` and `erase` are deliberate no-ops. These tokens live for an hour and are replaced by the
  # host; letting git cache one would hand the box a credential that outlives the grant behind it.
  *) exit 0 ;;
esac

protocol=''
host=''
path=''
# git writes key=value lines and ends with a blank one. `read` returning nonzero on EOF is the
# normal end of input, not an error.
while IFS='=' read -r key value; do
  [ -n "$key" ] || break
  case "$key" in
    protocol) protocol="$value" ;;
    host) host="$value" ;;
    path) path="$value" ;;
  esac
done

[ "$protocol" = "https" ] || exit 0
[ "$host" = "github.com" ] || exit 0

# owner/name from the path git asked about, with the `.git` suffix and any leading slash removed.
path="${path#/}"
owner="${path%%/*}"
rest="${path#*/}"
name="${rest%%/*}"
name="${name%.git}"
case "$owner" in '' | *[!A-Za-z0-9._-]* | -*) exit 0 ;; esac
case "$name" in '' | *[!A-Za-z0-9._-]* | -*) exit 0 ;; esac

[ -n "${SKEIN_GIT_TOKENS-}" ] || exit 0

# The file called $2 in $1, in whatever case it is spelled there: GitHub reads `Acme/Tools` and
# `acme/tools` as one repository, and the host names each file as the repo was added or granted, which
# need not be as this checkout spells it (SKEIN-2142). $1/$2 when there is none.
skein_file() {
  if [ ! -e "$1/$2" ]; then
    set -- "$1" "$2" "$(ls "$1" 2>/dev/null | grep -ixF -e "$2" | head -n 1)"
  fi
  printf '%s/%s' "$1" "${3:-$2}"
}

# Narrowest first. Each of these is a file the HOST placed; none is minted here, and there is no
# credential in the environment to fall back on.
#
#   <owner>%2F<name>  write, this repository alone. Matches `gitgate::token_file` — the slash is
#                     encoded so a repository name can never become a directory, nor address a file
#                     outside the box's own token directory.
#   read/<owner>%2F<name>  read-only, this repository alone: `state::access::read_token_path`.
#   read/<owner>      read-only across everything the App is installed on for that owner. One file
#                     per owner because an installation token belongs to exactly one installation,
#                     so a personal account and an org are two tokens, not one.
#   read/_any         the optional read-only PAT, for someone who wanted cross-repo reads without
#                     running an App. Absent in the ordinary setup.
token=''
write="$(skein_file "$SKEIN_GIT_TOKENS" "${owner}%2F${name}")"
for candidate in \
  "$write" \
  "$(skein_file "$SKEIN_GIT_TOKENS/read" "${owner}%2F${name}")" \
  "$(skein_file "$SKEIN_GIT_TOKENS/read" "$owner")" \
  "${SKEIN_GIT_TOKENS}/read/_any"
do
  # Looked at twice before it is passed over: the host renames a fresh token into place on every
  # refresh, and on the shared mount a file being replaced can briefly fail to open (SKEIN-1553).
  # Passed over, the push fails or the agent asks for access it has.
  token="$(cat "$candidate" 2>/dev/null)" || { sleep 0.01; token="$(cat "$candidate" 2>/dev/null)"; }
  [ -n "$token" ] && break
done

# Nothing, rather than something that will not work. A repository with no token here is one this box
# has no credential for, and answering with a token scoped elsewhere would turn a clone that would
# have succeeded without one — every public repo — into a 403. Silence lets git fall through to
# whatever the network answers a request carrying no credential, which is still exactly right: the
# wrong token is a 403 where silence is not.
#
# **And for a scoped box, silence now IS a boundary again — SKEIN-548 closed for the git path.**
# This comment used to record the hole: the sandbox proxy terminates TLS for the GitHub hosts and
# answered a request carrying no credential as the ACCOUNT, so `git ls-remote` against a private repo
# that was not this box's — helper answering nothing — listed refs anyway. The start of a box
# (`src/fleet/boxgithub.rs`) puts the GitHub hosts in `NO_PROXY` for a scoped box, so git reaches
# GitHub DIRECT: the proxy never sees the request, and a private repo this box holds no token for is
# refused by GitHub itself (401/404). Silence therefore falls through to a genuinely unauthenticated DIRECT request — public still
# clones, private-and-not-yours does not. What remains outside this helper's reach is a process that
# deliberately routes back through the proxy; the substrate's egress policy (SKEIN-926), not this
# script, is what answers that. A `fleet`-scoped box keeps the proxy on purpose and this note does
# not apply to it.
#
# **Silence on stdout, and one line on stderr saying why** (SKEIN-1339). git asks a helper only
# after GitHub has refused a request carrying no credential, so a public repository never reaches
# here, and git's own words for what follows — "could not read Username for
# 'https://github.com/…'" — name neither the cause nor the fix. A submodule from another repository
# is the usual way in. The line names only the repository git asked about, which git already
# printed; nothing about any other repository's token is said, nor whether one exists.
#
# **Unless this box was granted the repository and the host could not make it a token.** The host
# then leaves one line saying why at why/<owner>%2F<name> (`gitgate::token_reason_file`), and the
# usual line would send the agent to ask for access it already holds. This says the grant exists
# and what the person has to do instead, whether or not a read token answers below it, because a
# push with that read token is refused all the same.
#
# **And unless this box's own repository has no GitHub identity** (SKEIN-2031). Such a box is given no
# token for anything, whatever is added or ticked, so the host leaves one line saying whose choice
# that is and where it is made, at `identity` (`state::access::no_identity_path`), and that is said
# in place of either line below.
if [ -z "$token" ] && [ -r "${SKEIN_GIT_TOKENS}/identity" ]; then
  identity="$(head -n 1 "${SKEIN_GIT_TOKENS}/identity" 2>/dev/null)"
  if [ -n "$identity" ]; then
    printf 'skein: this box has no GitHub token for %s/%s: %s\n' "$owner" "$name" "$identity" >&2
    exit 0
  fi
fi
why=''
reason="$(skein_file "$SKEIN_GIT_TOKENS/why" "${owner}%2F${name}")"
if [ ! -s "$write" ] && [ -r "$reason" ]; then
  why="$(head -n 1 "$reason" 2>/dev/null)"
fi
if [ -n "$why" ]; then
  printf 'skein: this box was granted write access to %s/%s, but skein has no token to give it: %s. Asking for access again will not help; ask the person to tick %s/%s on a token of the identity this box acts as, or add one, in the cockpit under Settings → GitHub identities.\n' \
    "$owner" "$name" "$why" "$owner" "$name" >&2
fi
# **What to do names only what gives this box a token**: asking for the repository, and the owner's
# answer. A repository added in the cockpit, or ticked on a token, gives boxes of its own a token
# and this one nothing. Reading goes first, since a clone or a submodule needs no more.
if [ -z "$token" ]; then
  [ -n "$why" ] && exit 0
  # Granted for reading only, with no token to read it with: the host's line, a whole sentence with
  # its own step, in the same place under `read/` (`state::access::read_reason_path`).
  reason="$(skein_file "$SKEIN_GIT_TOKENS/why/read" "${owner}%2F${name}")"
  [ -r "$reason" ] && why="$(head -n 1 "$reason" 2>/dev/null)"
  if [ -n "$why" ]; then
    printf 'skein: this box was granted %s/%s for reading only, but skein has no token to give it: %s Asking for access again will not help.\n' \
      "$owner" "$name" "$why" >&2
    exit 0
  fi
  printf 'skein: this box has no GitHub token for %s/%s, so git and gh cannot sign in to it. To fetch it, ask the owner with skein_request_write and reading_only true; to push to it as well, leave reading_only out. The token comes when the owner allows it. Adding %s/%s as a repo in the cockpit, or ticking it on a token, does not give this box access.\n' \
    "$owner" "$name" "$owner" "$name" >&2
  exit 0
fi

printf 'username=x-access-token\n'
printf 'password=%s\n' "$token"
