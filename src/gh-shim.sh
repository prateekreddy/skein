# The body of the `gh` shim every box is given in place of `gh` (SKEIN-1518, slice 7): it sets
# `GH_TOKEN` for each call from the box's placed tokens, by the git credential helper's lookup for
# the repository the call is about. Why, and what it is not, is said where the start builds it
# (`fleet::binds`).
#
# Not a script on its own. `skein box-start` writes each box's shim as `#!/bin/sh`, then the
# three values that are the box's own, then this file, which it carries (`GH_SHIM_SH`):
#
#   skein_gh         the real `gh`, bound into the box at `<box root>/bin/gh.real`
#   skein_gh_helper  the fleet's git credential helper, `.skein/git-credential-skein`
#   skein_gh_own     the box's own repository as owner/name, empty for one not on GitHub
#
# `skein_gh` stays the second line: a box started from inside another box reads it there to find
# the binary behind the outer box's shim (SKEIN-1342). Static, so the same bytes serve every box;
# `fleet::launcher_revision` hashes it with the launcher.

# A GH_TOKEN set on purpose (skein exports none in a scoped box): use it unchanged.
[ -n "${GH_TOKEN-}" ] && exec "$skein_gh" "$@"
# The repository this call is about, as gh would choose it; the box's own when nothing says. One
# given as a plain word comes first, as gh takes it over `-R` and `GH_REPO`: `gh repo clone acme/lib`,
# or a link to a pull request or an issue. A word an option takes as its value is not it.
skein_gh_repo=''
skein_gh_word=''
case "${1-} ${2-}" in
  'repo clone' | 'repo view' | 'repo fork' | 'repo sync') skein_gh_word=repo ;;
  'pr create' | 'pr new' | 'issue create' | 'issue new') ;;
  'pr '?* | 'issue '?*) skein_gh_word=link ;;
esac
if [ -n "$skein_gh_word" ]; then
  skein_gh_prev=2
  for skein_gh_arg in "$@"; do
    # The two words of the command, and then an option's value.
    if [ "$skein_gh_prev" -gt 0 ]; then
      skein_gh_prev=$((skein_gh_prev - 1))
      continue
    fi
    case "$skein_gh_word:$skein_gh_arg" in
      *:--) break ;;
      repo:-[ubqts] | repo:--upstream-remote-name | repo:--branch | repo:--jq | repo:--json | \
        repo:--template | repo:--fork-name | repo:--org | repo:--remote-name | repo:--source)
        skein_gh_prev=1 ;;
      link:-[bt] | link:--body | link:--title | link:--subject | link:--comment | link:--branch | \
        link:--template | link:--duplicate-of) skein_gh_prev=1 ;;
      # Only there is it the comment to leave; elsewhere it takes no value.
      link:-c) case "$2" in close | reopen) skein_gh_prev=1 ;; esac ;;
      *:-*) ;;
      repo:*/*) skein_gh_repo="$skein_gh_arg"; break ;;
      repo:*) break ;;
      link:https://github.com/*/* | link:http://github.com/*/*)
        skein_gh_repo="$skein_gh_arg"; break ;;
    esac
  done
fi
[ -z "$skein_gh_repo" ] && skein_gh_repo="${GH_REPO-}"
if [ -z "$skein_gh_repo" ]; then
  skein_gh_prev=''
  for skein_gh_arg in "$@"; do
    case "$skein_gh_prev" in -R | --repo) skein_gh_repo="$skein_gh_arg"; break ;; esac
    case "$skein_gh_arg" in
      --) break ;;
      --repo=*) skein_gh_repo="${skein_gh_arg#--repo=}"; break ;;
      -R?*) skein_gh_repo="${skein_gh_arg#-R}"; break ;;
    esac
    skein_gh_prev="$skein_gh_arg"
  done
fi
if [ -z "$skein_gh_repo" ] && [ "${1-}" = api ]; then
  for skein_gh_arg in "$@"; do
    case "$skein_gh_arg" in
      # `{owner}/{repo}` is gh's own placeholder for the current directory's repository.
      repos/\{* | /repos/\{*) break ;;
      repos/*/* | /repos/*/*)
        skein_gh_arg="${skein_gh_arg#/}"; skein_gh_arg="${skein_gh_arg#repos/}"
        skein_gh_repo="${skein_gh_arg%%[/?#]*}/$(printf '%s' "${skein_gh_arg#*/}" | sed 's#[/?#].*##')"
        break ;;
    esac
  done
fi
# Nothing named one: the call is about this directory's repository, or about none (`gh api user`).
skein_gh_unnamed=''
[ -z "$skein_gh_repo" ] && skein_gh_unnamed=1
# Then the checkout, as gh itself picks among its remotes: the one `gh repo set-default` marked
# (`remote.<name>.gh-resolved` is `base`), then `upstream`, then `origin`.
if [ -z "$skein_gh_repo" ]; then
  skein_gh_arg=$(git config --get-regexp '^remote\..*\.gh-resolved$' 2>/dev/null \
    | sed -n 's/^remote\.\(.*\)\.gh-resolved base$/\1/p' | head -n 1)
  [ -n "$skein_gh_arg" ] && skein_gh_repo=$(git remote get-url "$skein_gh_arg" 2>/dev/null)
fi
[ -z "$skein_gh_repo" ] && skein_gh_repo=$(git remote get-url upstream 2>/dev/null)
[ -z "$skein_gh_repo" ] && skein_gh_repo=$(git remote get-url origin 2>/dev/null)
[ -z "$skein_gh_repo" ] && skein_gh_repo="$skein_gh_own"
# Down to owner/name: a URL, an scp-style remote, or HOST/OWNER/REPO. Another host has no token.
case "$skein_gh_repo" in
  https://github.com/* | http://github.com/*) skein_gh_repo="${skein_gh_repo#*://github.com/}" ;;
  ssh://git@github.com/*) skein_gh_repo="${skein_gh_repo#ssh://git@github.com/}" ;;
  git@github.com:*) skein_gh_repo="${skein_gh_repo#git@github.com:}" ;;
  github.com/*) skein_gh_repo="${skein_gh_repo#github.com/}" ;;
  *://* | *@*:* | */*/*) skein_gh_repo='' ;;
esac
# A link goes on past the repository.
case "$skein_gh_repo" in
  */*)
    skein_gh_arg="${skein_gh_repo#*/}"
    skein_gh_repo="${skein_gh_repo%%/*}/${skein_gh_arg%%[/?#]*}" ;;
esac
skein_gh_repo="${skein_gh_repo%.git}"
GH_TOKEN=''
case "$skein_gh_repo" in
  */*)
    [ -x "$skein_gh_helper" ] && GH_TOKEN=$(printf 'protocol=https\nhost=github.com\npath=%s.git\n\n' \
      "$skein_gh_repo" | "$skein_gh_helper" get 2>/dev/null | sed -n 's/^password=//p') ;;
esac
# A call that named no repository, in a box whose own repository is not on GitHub (a machine-only
# one) and a directory with no GitHub remote, is about no repository, so there is nothing to look
# up by. Its token is what this box's identity reads with (SKEIN-1737): the read-only token, else
# the App's read token when it is installed for one owner only. A box given no identity holds
# neither, so it still has none.
if [ -z "$GH_TOKEN" ] && [ -n "$skein_gh_unnamed" ] && [ -z "$skein_gh_repo" ] \
  && [ -z "$skein_gh_own" ] && [ -n "${SKEIN_GIT_TOKENS-}" ]; then
  GH_TOKEN=$(cat "$SKEIN_GIT_TOKENS/read/_any" 2>/dev/null)
  if [ -z "$GH_TOKEN" ]; then
    skein_gh_one=''
    for skein_gh_arg in "$SKEIN_GIT_TOKENS"/read/*; do
      [ -f "$skein_gh_arg" ] || continue
      # A grant to read one repository, which the call is not about.
      case "$skein_gh_arg" in *%2F*) continue ;; esac
      [ -n "$skein_gh_one" ] && { skein_gh_one=''; break; }
      skein_gh_one="$skein_gh_arg"
    done
    [ -n "$skein_gh_one" ] && GH_TOKEN=$(cat "$skein_gh_one" 2>/dev/null)
  fi
fi
unset skein_gh_word skein_gh_prev skein_gh_arg skein_gh_unnamed skein_gh_one
if [ -n "$GH_TOKEN" ]; then
  export GH_TOKEN
  unset skein_gh_repo
  exec "$skein_gh" "$@"
fi
unset GH_TOKEN
# `gh auth login` asks its questions on stderr, so it is left as it is.
[ "${1-} ${2-}" = 'auth login' ] && exec "$skein_gh" "$@"
# With no token, gh refuses nearly everything, a public repository's reads included, and says to
# log in with `gh auth login` or set `GH_TOKEN`. A box does neither (SKEIN-2058), so that advice is
# replaced by why there is no token, in the credential helper's words, and what to do. Everything
# else gh says, and its exit status, is passed on.
{ skein_gh_said=$("$skein_gh" "$@" 2>&1 >&3 3>&-); skein_gh_status=$?; } 3>&1
case "$skein_gh_status:$skein_gh_said" in
  0:*) ;;
  *'gh auth login'*)
    skein_gh_said=''
    case "$skein_gh_repo" in
      */*)
        [ -x "$skein_gh_helper" ] \
          && skein_gh_said=$(printf 'protocol=https\nhost=github.com\npath=%s.git\n\n' \
            "$skein_gh_repo" | "$skein_gh_helper" get 2>&1 >/dev/null) ;;
    esac
    # A write request is no use where the helper says a grant or an identity is what is missing.
    skein_gh_ask='ask the owner with skein_ask_person'
    case "$skein_gh_said" in
      '') skein_gh_said='skein: this box has no GitHub token for this.' ;;
      *'cannot sign in to it'*) skein_gh_ask='use skein_request_write as said above' ;;
    esac
    skein_gh_said="$skein_gh_said
skein: do not log gh in or set GH_TOKEN: a box uses only the tokens skein gives it. For access, $skein_gh_ask. A public repo can be read without a token, with git clone or with curl from https://api.github.com/repos/."
    ;;
esac
[ -n "$skein_gh_said" ] && printf '%s\n' "$skein_gh_said" >&2
exit "$skein_gh_status"
