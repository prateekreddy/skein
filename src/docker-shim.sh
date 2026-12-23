# The body of the docker shim every box is given in place of `docker` (SKEIN-1518, slice 7):
# whose container is this, and one box's Docker commands kept off another's. Why it exists, and
# what it is not, is said where the start builds it (`fleet::binds`).
#
# Not a script on its own. `skein box-start` writes each box's shim as `#!/bin/sh`, then the
# four values that are the box's own, then this file, which it carries (`DOCKER_SHIM_SH`):
#
#   skein_box            the box whose containers they are: this one, or, for a box started inside
#                        a box, the outer one, whose fleet's daemon this is (`binds::containers_of`)
#   skein_docker         the real `docker`, bound into the box at `<box root>/bin/docker.real`
#   skein_fleet          the fleet root, for telling whose a compose project is by where it started
#   skein_cgroup_parent  where the box's containers go (`fleet::container_cgroup_parent`): a path
#                        under /skein/containers for a rootful daemon, the box's slice under
#                        skein.slice for a rootless one
#
# Static, so the same bytes serve every box; `fleet::launcher_revision` hashes it with the launcher,
# since what a box's `docker` does is part of what the box was started with.

# One word as a shell would need it typed: bare when that is safe, single-quoted otherwise.
q() {
  case "$1" in
    '' | *[!A-Za-z0-9_./:=@,+%-]*) printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")" ;;
    *) printf '%s' "$1" ;;
  esac
}

# Find the verb. It is not always $1: `docker -H unix:///…  run` and `docker --context foo run` are
# ordinary, and both of those options take a separate argument that must not be read as the verb.
#
# `docker container run`, `docker system prune` and the rest are spelled through a management
# group, and then the verb is the group and the word after it (SKEIN-1285: missing that let a box's
# `docker container run` go unlabelled and survive its stop). `verb_at` is the position of the word
# that says what is done, which is where flags go; `group_at` is the first word after docker's own
# options, which is where they end.
verb=''
verb_at=0
group_at=0
skip=0
at=0
for arg in "$@"; do
  at=$((at + 1))
  if [ "$skip" = 1 ]; then skip=0; continue; fi
  if [ -n "$verb" ]; then
    case "$arg" in -*) ;; *) verb="$verb $arg"; verb_at=$at; break ;; esac
    continue
  fi
  case "$arg" in
    -H | --host | -c | --context | --config | -l | --log-level) skip=1 ;;
    -*) ;;
    container | image | volume | network | system | builder | buildx) verb=$arg; group_at=$at ;;
    *) verb="$arg"; verb_at=$at; group_at=$at; break ;;
  esac
done

# docker's own options, quoted, so a question asked of the daemon goes to the one the command was
# going to.
globals=''
at=0
for arg in "$@"; do
  at=$((at + 1))
  [ "$at" -lt "$group_at" ] || break
  globals="$globals $(q "$arg")"
done
ask() { eval "\"\$skein_docker\"$globals"' "$@"'; }

# The command as the person typed it, to copy.
typed() {
  printf 'docker'
  for arg in "$@"; do printf ' %s' "$(q "$arg")"; done
}

# Refuse when any of the named containers is not this box's. `$1` is the names, quoted; the rest is
# the command, for the line the refusal ends with. A name docker does not know is left for docker
# to report: it is not a container, so it is nobody's.
keep_to_this_box() {
  [ "${SKEIN_DOCKER_ANY_BOX-}" = 1 ] && return 0
  names=$1
  shift
  owners=$(eval "ask container inspect --format '{{.Name}}|{{index .Config.Labels \"skein.box\"}}|{{index .Config.Labels \"com.docker.compose.project.working_dir\"}}' $names" 2>/dev/null </dev/null)
  others=''
  while IFS='|' read -r name label from; do
    [ -n "$name" ] || continue
    [ "$label" = '<no value>' ] && label=''
    owner=$label
    if [ -z "$owner" ]; then
      case "$from" in "$skein_fleet"/*) owner=${from#"$skein_fleet"/}; owner=${owner%%/*} ;; esac
      case "$owner" in .*) owner='' ;; esac
    fi
    [ "$owner" = "$skein_box" ] && continue
    if [ -n "$owner" ]; then
      others="$others
  ${name#/} (box $owner)"
    else
      others="$others
  ${name#/} (no box: skein cannot tell whose it is)"
    fi
  done <<OWNERS
$owners
OWNERS
  [ -n "$others" ] || return 0
  {
    printf "skein: not run, because some of these containers are not this box's (%s):%s\n" \
      "$skein_box" "$others"
    printf "Every box shares one Docker daemon, so this can break another box's work.\n"
    printf 'Leave them out, or ask the person first. If they agree, run:\n'
    printf '  SKEIN_DOCKER_ANY_BOX=1 %s\n' "$(typed "$@")"
  } >&2
  exit 1
}

case "$verb" in
  rm | stop | kill | restart | pause | rename | update | "container rm" | "container remove" | \
    "container stop" | "container kill" | "container restart" | "container pause" | \
    "container rename" | "container update")
    # The containers are the words after the verb that are not options or an option's value. The
    # options that take a value are few here, except on `update`, where every long one does.
    names=''
    skip=0
    at=0
    for arg in "$@"; do
      at=$((at + 1))
      [ "$at" -le "$verb_at" ] && continue
      if [ "$skip" = 1 ]; then skip=0; continue; fi
      case "$arg" in
        --*=*) ;;
        -t | --time | -s | --signal | -m | --memory | -c | --cpu-shares) skip=1 ;;
        --*) case "$verb" in *update) skip=1 ;; esac ;;
        -*) ;;
        *) names="$names $(q "$arg")" ;;
      esac
    done
    [ -n "$names" ] && keep_to_this_box "$names" "$@"
    exec "$skein_docker" "$@"
    ;;
  *" prune")
    # A prune is filtered to this box only when the caller filtered it so; anything else reaches
    # every box's containers, volumes or images.
    mine="label=skein.box=$skein_box"
    prev=''
    for arg in "$@"; do
      case "$prev|$arg" in --filter\|"$mine" | *\|--filter="$mine") exec "$skein_docker" "$@" ;; esac
      prev=$arg
    done
    [ "${SKEIN_DOCKER_ANY_BOX-}" = 1 ] && exec "$skein_docker" "$@"
    {
      printf "skein: not run, because \`docker %s\` reaches every box's Docker, not only this box's (%s).\n" \
        "$verb" "$skein_box"
      printf "Every box shares one Docker daemon, so this can delete another box's containers, volumes or images.\n"
      printf "To remove only this box's stopped containers, run:\n"
      printf '  docker container prune --filter label=skein.box=%s\n' "$skein_box"
      printf 'Or ask the person first. If they agree, run:\n'
      printf '  SKEIN_DOCKER_ANY_BOX=1 %s\n' "$(typed "$@")"
    } >&2
    exit 1
    ;;
  compose)
    # compose's own options come before its subcommand, and some take a value. `-f` and
    # `--project-directory` are kept: they decide which files compose reads, and the label has to
    # go into the same project.
    sub=''
    sub_at=0
    files=0
    piped=0
    dir=''
    skip=''
    at=0
    for arg in "$@"; do
      at=$((at + 1))
      [ "$at" -le "$verb_at" ] && continue
      if [ -n "$skip" ]; then
        case "$skip" in
          file) files=1; [ "$arg" = - ] && piped=1 ;;
          dir) dir=$arg ;;
        esac
        skip=''
        continue
      fi
      case "$arg" in
        -f | --file) skip=file ;;
        --file=*) files=1; [ "${arg#*=}" = - ] && piped=1 ;;
        -f?*) files=1 ;;
        --project-directory) skip=dir ;;
        --project-directory=*) dir=${arg#*=} ;;
        -p | --project-name | --profile | --env-file | --ansi | --parallel | --progress) skip=other ;;
        -*) ;;
        *) sub=$arg; sub_at=$at; break ;;
      esac
    done
    # Everything before the subcommand, quoted: docker's options, `compose` and compose's.
    prefix=''
    at=0
    for arg in "$@"; do
      at=$((at + 1))
      [ "$at" -lt "$sub_at" ] || break
      prefix="$prefix $(q "$arg")"
    done
    project() { eval "\"\$skein_docker\"$prefix"' "$@"'; }

    # A command that changes a project changes every container in it, so every one of them has to
    # be this box's. compose itself says which they are.
    case "$sub" in
      up | create | scale | watch | down | rm | stop | kill | restart | pause)
        if [ "${SKEIN_DOCKER_ANY_BOX-}" != 1 ]; then
          names=''
          for id in $(project ps -a -q 2>/dev/null </dev/null); do names="$names $(q "$id")"; done
          [ -n "$names" ] && keep_to_this_box "$names" "$@"
        fi
        ;;
    esac

    case "$sub" in up | create | run | scale | watch) ;; *) exec "$skein_docker" "$@" ;; esac

    # The label, as one more compose file. It names each service, since compose has no setting
    # that reaches every service at once, so the services come from compose itself, every profile
    # included: `up svc` starts a service whose profile is off. A service that sets its own
    # cgroup_parent keeps it.
    labelled=''
    if [ "$piped" = 0 ]; then
      # The parent through the environment, not `-v`: awk reads escapes in a `-v` value, and a
      # rootless box's slice has one (`skein-containers-web\x2dmain.slice`).
      body=$(project --profile '*' config 2>/dev/null </dev/null | parent="$skein_cgroup_parent" awk -v box="$skein_box" '
        /^services:/ { in_services = 1; next }
        /^[^ ]/ { in_services = 0 }
        in_services && /^  [^ ]/ { n++; name[n] = substr($0, 3); sub(/:$/, "", name[n]); next }
        in_services && /^    cgroup_parent:/ { own[n] = 1 }
        END {
          if (!n) exit 1
          print "services:"
          for (i = 1; i <= n; i++) {
            printf "  %s:\n    labels:\n      skein.box: \"%s\"\n", name[i], box
            if (!own[i]) printf "    cgroup_parent: %s\n", ENVIRON["parent"]
          }
        }') || body=''
      keep="${XDG_CACHE_HOME:-${HOME:-/tmp}/.cache}/skein/compose"
      if [ -n "$body" ] && mkdir -p "$keep" 2>/dev/null; then
        # Named for its content, so the same project gets the same file every time and compose's
        # record of which files it read does not change from one `up` to the next.
        extra="$keep/labels-$(printf '%s\n' "$body" | cksum | cut -d' ' -f1).yml"
        [ -f "$extra" ] || { printf '%s\n' "$body" >"$extra.$$" && mv -f "$extra.$$" "$extra"; }
      else
        extra=''
      fi
      if [ -z "$extra" ] || [ ! -f "$extra" ]; then
        :
      elif [ "$files" = 1 ]; then
        # Named on the command line: one more `-f`, after the caller's, before the subcommand.
        if project -f "$extra" config -q >/dev/null 2>&1 </dev/null; then
          placed=0
          seen=0
          count=$#
          while [ "$seen" -lt "$count" ]; do
            arg="$1"
            shift
            seen=$((seen + 1))
            if [ "$placed" = 0 ] && [ "$seen" = "$sub_at" ]; then
              set -- "$@" -f "$extra"
              placed=1
            fi
            set -- "$@" "$arg"
          done
          labelled=1
        fi
      else
        # Found by compose: by `$COMPOSE_FILE`, or by the names compose looks for, in the project
        # directory and then each directory above it, with the first override beside the first
        # file. Naming any file turns that search off, so the search is done here and its answer
        # named, in the order compose's own search uses. A `.env` that sets COMPOSE_FILE is a third
        # way, read by compose alone; it is left unlabelled rather than guessed at.
        sep=${COMPOSE_PATH_SEPARATOR:-:}
        list=${COMPOSE_FILE-}
        start=${dir:-$PWD}
        if [ -z "$list" ] && ! grep -qs '^[[:space:]]*COMPOSE_FILE=' "$start/.env"; then
          d=$start
          while [ -n "$d" ]; do
            for n in compose.yaml compose.yml docker-compose.yml docker-compose.yaml; do
              if [ -f "$d/$n" ]; then list="$d/$n"; break 2; fi
            done
            [ "$d" = / ] && break
            d=$(dirname "$d")
          done
          if [ -n "$list" ]; then
            for n in compose.override.yml compose.override.yaml docker-compose.override.yml \
              docker-compose.override.yaml; do
              if [ -f "$d/$n" ]; then list="$list$sep$d/$n"; break; fi
            done
          fi
        fi
        if [ -n "$list" ] &&
          COMPOSE_FILE="$list$sep$extra" project config -q >/dev/null 2>&1 </dev/null; then
          COMPOSE_FILE="$list$sep$extra"
          export COMPOSE_FILE
          labelled=1
        fi
      fi
    fi
    if [ -z "$labelled" ]; then
      printf "skein: could not label this compose project as this box's (skein.box=%s), so stopping the box will not stop its containers. Running it anyway.\n" \
        "$skein_box" >&2
    fi
    exec "$skein_docker" "$@"
    ;;
  run | create | "container run" | "container create") ;;
  *) exec "$skein_docker" "$@" ;;
esac

# The caller's own --cgroup-parent wins. Anything else would be skein quietly overruling a request
# somebody made on purpose, on a flag whose whole point is placement. The label still goes on: it
# says whose the container is, which the caller's placement does not change.
cgroup=1
for arg in "$@"; do
  case "$arg" in --cgroup-parent | --cgroup-parent=*) cgroup=0 ;; esac
done

# Rebuilt rather than prepended to: the stamps have to land AFTER the verb, since docker refuses
# them as global options, and the verb is not always $1.
#
# Rotated rather than accumulated in a variable, because an argument list is not a string: a
# container command with spaces, quotes or newlines in it is ordinary — `docker run img sh -c "a b"`
# — and rebuilding through `$(...)` would split it. Take the first off the front, put it on the
# back, exactly $# times: the order comes back unchanged, with the stamps inserted where the verb
# passed by.
placed=0
seen=0
count=$#
while [ "$seen" -lt "$count" ]; do
  arg="$1"
  shift
  set -- "$@" "$arg"
  seen=$((seen + 1))
  if [ "$placed" = 0 ] && [ "$seen" = "$verb_at" ]; then
    set -- "$@" --label "skein.box=$skein_box"
    [ "$cgroup" = 1 ] && set -- "$@" --cgroup-parent "$skein_cgroup_parent"
    placed=1
  fi
done
exec "$skein_docker" "$@"
