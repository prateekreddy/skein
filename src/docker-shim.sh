# The body of the docker shim every box is given in place of `docker` (SKEIN-1518, slice 7):
# whose container, volume, network or image is this, and one box's Docker commands kept off
# another's. Why it exists, and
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

# One word as a shell would need it typed: bare when that is safe, single-quoted otherwise. The bare
# characters are `util::paste_word`'s, where why each one is or is not among them is said.
q() {
  case "$1" in
    '' | *[!A-Za-z0-9_./:@,+-]*) printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")" ;;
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

# What this box keeps of what it made, for what the daemon does not say: `volumes`, a line
# `<name>|<created>` for each volume that a container of this box's had when it was removed, and
# `images`, the names this box has built, pulled or tagged.
notes="${XDG_CACHE_HOME:-${HOME:-/tmp}/.cache}/skein/docker"
note() {
  grep -Fxqs -e "$2" "$notes/$1" && return 0
  mkdir -p "$notes" 2>/dev/null && printf '%s\n' "$2" 2>/dev/null >>"$notes/$1"
  return 0
}

# Each of the named containers and the box it belongs to, as `<name>|<box>`, with no box when skein
# cannot tell. `$1` is the names, quoted. A name docker does not know has no line.
container_owners() {
  eval "ask container inspect --format '{{.Name}}|{{index .Config.Labels \"skein.box\"}}|{{index .Config.Labels \"com.docker.compose.project.working_dir\"}}' $1" 2>/dev/null </dev/null |
    while IFS='|' read -r name label from; do
      [ -n "$name" ] || continue
      [ "$label" = '<no value>' ] && label=''
      owner=$label
      if [ -z "$owner" ]; then
        case "$from" in "$skein_fleet"/*) owner=${from#"$skein_fleet"/}; owner=${owner%%/*} ;; esac
        case "$owner" in .*) owner='' ;; esac
      fi
      printf '%s|%s\n' "${name#/}" "$owner"
    done
}

# Whose the containers matching the filter `$1` are, in `owner`: this box when they are all its own,
# otherwise another box that has one, or nobody when skein cannot tell. Fails when there are none.
# With `$2`, only those made from that very image: docker's `ancestor` also finds the containers of
# an image committed on it.
owner_by_containers() {
  ids=''
  for id in $(ask ps -a -q --filter "$1" 2>/dev/null </dev/null); do ids="$ids $(q "$id")"; done
  if [ -n "$ids" ] && [ -n "${2-}" ]; then
    ids=$(eval "ask container inspect --format '{{.ID}} {{.Image}}' $ids" 2>/dev/null </dev/null |
      while read -r id from; do [ "$from" = "$2" ] && printf ' %s' "$(q "$id")"; done)
  fi
  [ -n "$ids" ] || return 1
  owner=$skein_box
  while IFS='|' read -r name box; do
    [ "$box" = "$skein_box" ] && continue
    owner=$box
    [ -n "$box" ] && break
  done <<OWNERS
$(container_owners "$ids")
OWNERS
  return 0
}

# What docker says of the `$1` (volume, network, image) named `$2`, in the form `$3`: nothing when it
# has one and does not say it so. Fails only when it has none.
about() {
  ask "$1" inspect --format "$3" "$2" 2>/dev/null </dev/null || ask "$1" inspect "$2" >/dev/null 2>&1 </dev/null
}

# Whose the volume, network or image `$1` is, in `owner`: empty when skein cannot tell. Each fails
# when docker knows none of that name, which is left for docker to report.
volume_owner() {
  owner=$(about volume "$1" '{{.CreatedAt}}|{{index .Labels "skein.box"}}') || return 1
  created=${owner%%|*}
  owner=${owner#*|}
  [ "$owner" = '<no value>' ] && owner=''
  [ -n "$owner" ] && return 0
  owner_by_containers "volume=$1" && return 0
  grep -Fxqs -e "$1|$created" "$notes/volumes" && owner=$skein_box
  return 0
}
network_owner() {
  owner=$(about network "$1" '{{.ID}}|{{index .Labels "skein.box"}}') || return 1
  id=${owner%%|*}
  owner=${owner#*|}
  [ "$owner" = '<no value>' ] && owner=''
  [ -n "$owner" ] || owner_by_containers "network=${id:-$1}" || :
  return 0
}
# An image carries no label of skein's, since it can be pushed and a box's name would go with it. It
# is this box's when a name the box gave or pulled leads to it, unless another box's container is
# made from it. Of an image with more names, which two boxes that build the same thing share, only
# the name goes, so a name of this box's is enough.
image_owner() {
  image=$(about image "$1" '{{.ID}} {{len .RepoTags}}') || return 1
  owner=''
  [ -n "$image" ] || return 0
  if [ "${image#* }" -gt 1 ] && grep -Fxqs -e "$1" "$notes/images"; then
    owner=$skein_box
    return 0
  fi
  image=${image%% *}
  owner_by_containers "ancestor=$image" "$image" && [ -n "$owner" ] && return 0
  mine=''
  while IFS= read -r name; do [ -n "$name" ] && mine="$mine $(q "$name")"; done <<NAMES
$(cat "$notes/images" 2>/dev/null)
NAMES
  [ -n "$mine" ] &&
    eval "ask image inspect --format '{{.ID}}' $mine" 2>/dev/null </dev/null | grep -Fxq -e "$image" &&
    owner=$skein_box
  return 0
}

# Refuse when any of the lines `<name>|<box>` in `$2` is not this box's. `$1` is what they are, as
# the refusal calls them; the rest is the command, for the line the refusal ends with.
refuse_others() {
  kind=$1
  owners=$2
  shift 2
  others=''
  while IFS='|' read -r name owner; do
    [ -n "$name" ] || continue
    [ "$owner" = "$skein_box" ] && continue
    if [ -n "$owner" ]; then
      others="$others
  $name (box $owner)"
    else
      others="$others
  $name (no box: skein cannot tell whose it is)"
    fi
  done <<OWNERS
$owners
OWNERS
  [ -n "$others" ] || return 0
  {
    printf "skein: not run, because some of these %s are not this box's (%s):%s\n" \
      "$kind" "$skein_box" "$others"
    printf "Every box shares one Docker daemon, so this can break another box's work.\n"
    printf 'Leave them out, or ask the person first. If they agree, run:\n'
    printf '  SKEIN_DOCKER_ANY_BOX=1 %s\n' "$(typed "$@")"
  } >&2
  exit 1
}

# Refuse when any of the named containers is not this box's. `$1` is the names, quoted; the rest is
# the command.
keep_to_this_box() {
  [ "${SKEIN_DOCKER_ANY_BOX-}" = 1 ] && return 0
  owners=$(container_owners "$1")
  shift
  refuse_others containers "$owners" "$@"
}

# The same for volumes, networks or images: `$1` is which, one word, and `$2` the names, quoted.
keep_objects() {
  [ "${SKEIN_DOCKER_ANY_BOX-}" = 1 ] && return 0
  object=$1
  owners=$(eval "set -- $2"
    for one in "$@"; do "${object}_owner" "$one" && printf '%s|%s\n' "$one" "$owner"; done)
  shift 2
  refuse_others "${object}s" "$owners" "$@"
}

# Before containers go, note the volumes of theirs that are this box's and do not say so: with the
# containers goes the only sign of it. `$1` is the containers, quoted.
note_volumes() {
  for volume in $(eval "ask container inspect --format '{{range .Mounts}}{{if eq .Type \"volume\"}}{{println .Name}}{{end}}{{end}}' $1" 2>/dev/null </dev/null); do
    volume_owner "$volume" && [ "$owner" = "$skein_box" ] && note volumes "$volume|$created"
  done
  return 0
}

# Make the volume `$1` with this box's label, if there is none yet: docker labels none that it makes
# for a container. The rest is more `volume create` options.
label_volume() {
  volume=$1
  shift
  ask volume inspect "$volume" >/dev/null 2>&1 </dev/null ||
    ask volume create --label "skein.box=$skein_box" "$@" "$volume" >/dev/null 2>&1 </dev/null || :
}

# Whether anything of the compose project `$1` is this box's, in `theirs`: `mine` when a container or a
# volume of it is, `unsure` when none is and skein cannot tell whose one of them is, else empty. The
# volumes it cannot tell of are in `strays`, one a line.
whose_project() {
  theirs=''
  strays=''
  of="label=com.docker.compose.project=$1"
  ids=''
  if ! found=$(ask ps -a -q --filter "$of" 2>/dev/null </dev/null); then theirs=unsure; return; fi
  for id in $found; do ids="$ids $(q "$id")"; done
  while IFS='|' read -r name box; do
    [ -n "$name" ] || continue
    [ "$box" = "$skein_box" ] && { theirs=mine; return; }
    [ -n "$box" ] || theirs=unsure
  done <<OWNERS
$([ -z "$ids" ] || container_owners "$ids")
OWNERS
  for volume in $(ask volume ls -q --filter "$of" 2>/dev/null </dev/null); do
    volume_owner "$volume" || continue
    [ "$owner" = "$skein_box" ] && { theirs=mine; return; }
    [ -n "$owner" ] || { theirs=unsure; strays="$strays$volume
"; }
  done
}

# The name this box's compose project in the folder `$1` goes by, in `own`. No other box's is the
# same: only a box whose name is written as compose needs it, at its checkout, goes without the
# number, and there the name is the box's and `tree`.
own_project() {
  own=$(printf '%s' "$skein_box" | tr 'A-Z' 'a-z' | sed 's/[^a-z0-9]\{1,\}/-/g; s/^-//; s/-$//')
  if [ "$own" = "$skein_box" ] && [ "$1" = tree ]; then
    own=$own-tree
  else
    own=${own:-box}-$1-$(printf '%s' "$skein_box" | cksum | cut -d' ' -f1)
  fi
}

case "$verb" in
  rm | stop | kill | restart | pause | rename | update | "container rm" | "container remove" | \
    "container stop" | "container kill" | "container restart" | "container pause" | \
    "container rename" | "container update" | rmi | "image rm" | "image remove" | "volume rm" | \
    "volume remove" | "network rm" | "network remove")
    # What it is done to are the words after the verb that are not options or an option's value. The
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
        -t | --time | -s | --signal | -m | --memory | -c | --cpu-shares | --platform) skip=1 ;;
        --*) case "$verb" in *update) skip=1 ;; esac ;;
        -*) ;;
        *) names="$names $(q "$arg")" ;;
      esac
    done
    if [ -n "$names" ]; then
      case "$verb" in
        volume*) keep_objects volume "$names" "$@" ;;
        network*) keep_objects network "$names" "$@" ;;
        rmi | image*) keep_objects image "$names" "$@" ;;
        *) keep_to_this_box "$names" "$@" ;;
      esac
      case "$verb" in rm | "container rm" | "container remove") note_volumes "$names" ;; esac
    fi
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
    given=''
    envs=''
    piped=0
    dir=''
    proj=${COMPOSE_PROJECT_NAME-}
    dry=0
    skip=''
    at=0
    for arg in "$@"; do
      at=$((at + 1))
      [ "$at" -le "$verb_at" ] && continue
      if [ -n "$skip" ]; then
        case "$skip" in
          file) files=1; given="$given $(q "$arg")"; [ "$arg" = - ] && piped=1 ;;
          env) envs="$envs $(q "$arg")" ;;
          dir) dir=$arg ;;
          proj) proj=$arg ;;
        esac
        skip=''
        continue
      fi
      case "$arg" in
        -f | --file) skip=file ;;
        --file=*) files=1; given="$given $(q "${arg#*=}")"; [ "${arg#*=}" = - ] && piped=1 ;;
        -f?*) files=1; given="$given $(q "${arg#-f}")"; [ "$arg" = -f- ] && piped=1 ;;
        --env-file) skip=env ;;
        --env-file=*) envs="$envs $(q "${arg#*=}")" ;;
        --project-directory) skip=dir ;;
        --project-directory=*) dir=${arg#*=} ;;
        -p | --project-name) skip=proj ;;
        --project-name=*) proj=${arg#*=} ;;
        -p?*) proj=${arg#-p} ;;
        --dry-run) dry=1 ;;
        --profile | --ansi | --parallel | --progress) skip=other ;;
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

    # The files compose reads when none is named: `$COMPOSE_FILE`, or the names compose looks for, in
    # the project directory and then each directory above it, with the first override beside the first
    # file, in the order compose's own search uses. A `.env` that sets COMPOSE_FILE is a third way,
    # and then `list` is empty and `said` is what it says.
    sep=${COMPOSE_PATH_SEPARATOR:-:}
    list=''
    said=''
    if [ "$files" = 0 ]; then
      list=${COMPOSE_FILE-}
      start=${dir:-$PWD}
      [ -n "$list" ] || said=$(sed -n 's/^[[:space:]]*COMPOSE_FILE=//p' "$start/.env" 2>/dev/null | tr -d "\"'")
      if [ -z "$list" ] && ! grep -qs '^[[:space:]]*COMPOSE_FILE=' "$start/.env"; then
        d=$start
        while [ -n "$d" ]; do
          for n in compose.yaml compose.yml docker-compose.yml docker-compose.yaml; do
            if [ -f "$d/$n" ]; then list="$d/$n"; break 2; fi
          done
          case "$d" in / | .) break ;; esac
          d=$(dirname "$d")
        done
        if [ -n "$list" ]; then
          for n in compose.override.yml compose.override.yaml docker-compose.override.yml \
            docker-compose.override.yaml; do
            if [ -f "$d/$n" ]; then list="$list$sep$d/$n"; break; fi
          done
        fi
      fi
    fi

    # The folder compose would name the project after, as compose writes it. Fails when somebody chose
    # a name (`-p`, the environment, an env file, `name:` in a file), and when a file cannot be read
    # here to see whether it has one: that is left to compose.
    named_for_folder() {
      [ -z "$proj" ] && [ -z "${COMPOSE_PROJECT_NAME-}" ] || return 1
      if [ "$files" = 1 ]; then
        eval "set -- $given"
      else
        old_ifs=$IFS
        IFS=$sep
        set -f
        # shellcheck disable=SC2086 # split on the separator
        set -- ${list:-$said}
        set +f
        IFS=$old_ifs
      fi
      [ $# -gt 0 ] || return 1
      for file in "$@"; do
        [ -f "$file" ] && [ -r "$file" ] || return 1
        grep -Eq "^[\"']?name[\"']?[[:space:]]*:" "$file" && return 1
        # One written as JSON has its name anywhere.
        grep -q '^[[:space:]]*{' "$file" && grep -q '"name"' "$file" && return 1
      done
      folder=$(CDPATH='' cd -- "${dir:-$(dirname -- "$1")}" 2>/dev/null && pwd) || return 1
      # With no file named, compose reads the `.env` where it was typed as well.
      from=$folder
      [ "$files" = 1 ] || from=${dir:-$PWD}
      if [ -z "$envs" ] && [ -n "${COMPOSE_ENV_FILES-}" ]; then
        old_ifs=$IFS
        IFS=,
        for file in $COMPOSE_ENV_FILES; do envs="$envs $(q "$file")"; done
        IFS=$old_ifs
      fi
      eval "set -- ${envs:-$(q "$from/.env") $(q "$folder/.env")}"
      for file in "$@"; do
        grep -Eqs '^[[:space:]]*(export[[:space:]]+)?COMPOSE_PROJECT_NAME[[:space:]]*[=:]' "$file" && return 1
      done
      folder=$(basename "$folder" | tr 'A-Z' 'a-z' | tr -cd 'a-z0-9_-' | sed 's/^[_-]*//')
      [ -n "$folder" ]
    }

    # Every box's checkout is a folder called `tree`, and compose names a project, and so its volumes,
    # after the folder: two boxes' would be one project, with one's data given to the other. So a
    # project nobody named goes by a name of this box's own, for every subcommand, so that each finds
    # what `up` made. A stack this box already has under the folder's name keeps it for as long as a
    # container or a volume of it is there, since its data would seem gone. Where skein cannot tell
    # whose what is there is, the name is left as compose has it, and `empty` is the one that would
    # start with nothing.
    empty=''
    case "$sub" in
      '' | ls | version | help) ;;
      *)
        if named_for_folder; then
          own_project "$folder"
          whose_project "$own"
          if [ "$theirs" != mine ]; then
            whose_project "$folder"
            [ "$theirs" != unsure ] || empty=$own
            [ -z "$theirs" ] || own=''
          fi
          if [ -n "$own" ]; then
            proj=$own
            # Not `-p`: with that compose does not read the file for some subcommands.
            COMPOSE_PROJECT_NAME=$own
            export COMPOSE_PROJECT_NAME
          fi
        fi
        ;;
    esac

    # What follows the subcommand: whether the volumes and the images go too, and whether anything
    # is done at all.
    volumes=0
    images=''
    prev=''
    at=0
    for arg in "$@"; do
      at=$((at + 1))
      [ "$at" -gt "$sub_at" ] || continue
      [ "$prev" = --rmi ] && images=$arg
      prev=$arg
      case "$arg" in
        -v* | --volumes | --volumes=*) volumes=1 ;;
        --rmi=*) images=${arg#*=} ;;
        --dry-run | --help | -h) dry=1 ;;
      esac
    done

    # The project as compose reads it, every profile included: `up svc` starts a service whose
    # profile is off. Not of a file on stdin, which can be read once.
    config=''
    case "$sub" in
      up | create | run | scale | watch | down)
        [ "$piped" = 1 ] || config=$(project --profile '*' config 2>/dev/null </dev/null) || config=''
        ;;
    esac
    # Its volumes, as `<key> <name>`; with `$1`, which is services, only those that one of them mounts
    # and that are a name and nothing else. An external one is not the project's.
    project_volumes() {
      printf '%s\n' "$config" | services="$1" awk '
        BEGIN { some = split(ENVIRON["services"], list); for (i in list) on[list[i]] = 1 }
        function said() {
          if (key != "" && name != "" && !external && (!some || (!more && used[key]))) print key, name
        }
        /^services:/ { in_services = 1; next }
        /^[^ ]/ { in_services = 0 }
        in_services && /^  [^ ]/ { service = $1; sub(/:$/, "", service); gsub(/"/, "", service); next }
        in_services && /^      - type: / { volume = ($3 == "volume"); next }
        in_services && volume && /^        source: / {
          gsub(/"/, "", $2)
          if (on[service]) used[$2] = 1
          volume = 0
          next
        }
        in_services { next }
        /^[^ ]/ { said(); key = ""; in_volumes = ($0 == "volumes:"); next }
        in_volumes && /^  [^ ]/ { said(); key = $1; sub(/:$/, "", key); gsub(/"/, "", key); name = ""; more = 0; external = 0; next }
        in_volumes && /^    name: / { name = $2; gsub(/"/, "", name); next }
        in_volumes && /^    external: true/ { external = 1 }
        in_volumes { more = 1 }
        END { said() }'
    }

    # A command that changes a project changes every container in it, so every one of them has to
    # be this box's. compose itself says which they are.
    case "$sub" in
      up | create | scale | watch | down | rm | stop | kill | restart | pause)
        names=''
        for id in $(project ps -a -q 2>/dev/null </dev/null); do names="$names $(q "$id")"; done
        [ -n "$names" ] && keep_to_this_box "$names" "$@"
        # And the volumes and images it is asked to remove, whether or not a container is left.
        if [ "$sub $volumes" = 'down 1' ] && [ "${SKEIN_DOCKER_ANY_BOX-}" != 1 ]; then
          [ -n "$config" ] && proj=$(printf '%s\n' "$config" | sed -n 's/^name: *//p' | tr -d '"')
          gone=''
          for volume in $(
            {
              project_volumes '' | cut -d' ' -f2
              [ -z "$proj" ] ||
                ask volume ls -q --filter "label=com.docker.compose.project=$proj" 2>/dev/null </dev/null
            } | sort -u
          ); do gone="$gone $(q "$volume")"; done
          [ -n "$gone" ] && keep_objects volume "$gone" "$@"
        fi
        if [ "$sub" = down ] && [ -n "$images" ] && [ "${SKEIN_DOCKER_ANY_BOX-}" != 1 ]; then
          gone=''
          for image in $(project config --images 2>/dev/null </dev/null); do
            # `--rmi local` leaves an image the file names.
            [ "$images" = local ] && printf '%s\n' "$config" | grep -Fxq "    image: $image" && continue
            gone="$gone $(q "$image")"
          done
          [ -n "$gone" ] && keep_objects image "$gone" "$@"
        fi
        case "$sub" in down | rm) [ -n "$names" ] && [ "$dry" = 0 ] && note_volumes "$names" ;; esac
        ;;
    esac

    # A volume under the folder's name that nobody can place may hold this box's data or another
    # box's, so which it is to be is asked before anything is started on it (SKEIN-2198). Both answers
    # name the project, which is a name somebody chose, and leave the box with a stack of its own there,
    # so the question is not asked again. One with a name of its own in the file has that name under
    # either answer, and is not asked about. `-h` after `run` may be the container's own.
    case "$sub" in
      up | create | run | scale | watch)
        if [ -n "$empty" ] && { [ "$dry" = 0 ] || [ "$sub" = run ]; } && [ "${SKEIN_DOCKER_ANY_BOX-}" != 1 ]; then
          found=''
          for volume in $(project_volumes '' | cut -d' ' -f2); do
            case "$volume" in "$folder"_*) ;; *) continue ;; esac
            printf '%s' "$strays" | grep -Fxq -e "$volume" && found="$found
  $volume"
          done
          if [ -n "$found" ]; then
            {
              printf 'skein: not run, because skein cannot tell whose these old volumes are, and this would use them:%s\n' "$found"
              printf "They may hold this box's (%s) data or another box's. Nothing was changed.\n" "$skein_box"
              printf 'Ask the person which they want.\n'
              printf 'To use the old data, run:\n'
              printf '  COMPOSE_PROJECT_NAME=%s %s\n' "$folder" "$(typed "$@")"
              printf 'To start empty and leave the old data where it is, run:\n'
              printf '  COMPOSE_PROJECT_NAME=%s %s\n' "$empty" "$(typed "$@")"
            } >&2
            exit 1
          fi
        fi
        ;;
    esac

    # The images it builds or pulls are this box's, and so are the volumes it makes. A volume is
    # made here, as compose makes it, since one more compose file with a label on it would have
    # compose offer to make a volume that is already there again, without its data. One with
    # settings of its own is left to compose.
    if [ "$dry" = 0 ] && [ "$piped" = 0 ]; then
      case "$sub" in
        up | create | run | scale | watch | build | pull)
          for image in $(project config --images 2>/dev/null </dev/null); do note images "$image"; done
          ;;
      esac
      case "$sub" in
        up | create | run | scale | watch)
          proj=$(printf '%s\n' "$config" | sed -n 's/^name: *//p' | tr -d '"')
          # Compose makes only what the services it runs mount: those of the profiles that are on,
          # and one named in the command whatever its profile. A word there that names none is no loss.
          services=$(project config --services 2>/dev/null </dev/null)
          at=0
          for arg in "$@"; do
            at=$((at + 1))
            [ "$at" -gt "$sub_at" ] && services="$services $arg"
          done
          while read -r key volume; do
            [ -n "$volume" ] && [ -n "$proj" ] || continue
            label_volume "$volume" --label "com.docker.compose.project=$proj" \
              --label "com.docker.compose.volume=$key"
          done <<VOLUMES
$(project_volumes "- $services")
VOLUMES
          ;;
      esac
    fi

    case "$sub" in up | create | run | scale | watch) ;; *) exec "$skein_docker" "$@" ;; esac

    # The label, as one more compose file. It names each service, since compose has no setting
    # that reaches every service at once, so the services come from compose itself. A service that
    # sets its own cgroup_parent keeps it.
    labelled=''
    if [ "$piped" = 0 ]; then
      # The parent through the environment, not `-v`: awk reads escapes in a `-v` value, and a
      # rootless box's slice has one (`skein-containers-web\x2dmain.slice`).
      body=$(printf '%s\n' "$config" | parent="$skein_cgroup_parent" awk -v box="$skein_box" '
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
        # Found by compose: naming any file turns its search off, so the search's answer, `list`, is
        # named. What a `.env` says is left unlabelled rather than guessed at.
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
  run | create | "container run" | "container create")
    # A volume named in `-v` or `--mount` is made with this box's label. The options end at the
    # image, so each one is read as taking a value unless it is known to take none.
    named=''
    plain=1
    skip=''
    at=0
    for arg in "$@"; do
      at=$((at + 1))
      [ "$at" -gt "$verb_at" ] || continue
      opt=''
      if [ -n "$skip" ]; then
        opt=$skip
        value=$arg
        skip=''
      else
        case "$arg" in
          --*=*) opt=${arg%%=*}; value=${arg#*=} ;;
          --help) plain=0 ;;
          --detach | --disable-content-trust | --init | --interactive | --no-healthcheck | \
            --oom-kill-disable | --privileged | --publish-all | --quiet | --read-only | --rm | \
            --sig-proxy | --tty | --use-api-socket) ;;
          --?*) skip=$arg ;;
          --) break ;;
          -?*)
            # Letters that take no value, then perhaps one that does, with its value or before it.
            opt=${arg#-}
            while :; do case "$opt" in [ditPq]*) opt=${opt#?} ;; *) break ;; esac; done
            value=${opt#?}
            opt=${opt%"$value"}
            [ -z "$opt" ] || opt=-$opt
            [ -n "$value" ] || { skip=$opt; opt=''; }
            ;;
          *) break ;;
        esac
      fi
      volume=''
      case "$opt" in
        -v | --volume) case "$value" in *:*) volume=${value%%:*} ;; esac ;;
        --mount)
          case ",$value," in
            *,type=volume,*) ;;
            *,type=*) value='' ;;
          esac
          case "$value" in *volume-driver=* | *volume-opt=*) value='' ;; esac
          case ",$value" in
            *,source=*) volume=${value#*source=} ;;
            *,src=*) volume=${value#*src=} ;;
          esac
          volume=${volume%%,*}
          ;;
        --volume-driver) plain=0 ;;
      esac
      case "$volume" in '' | [!a-zA-Z0-9]* | *[!a-zA-Z0-9_.-]*) ;; *) named="$named $volume" ;; esac
    done
    [ "$plain" = 0 ] || for volume in $named; do label_volume "$volume"; done
    ;;
  "volume create" | "network create") ;;
  build | "image build" | "buildx build" | "builder build")
    prev=''
    for arg in "$@"; do
      case "$prev" in -t | --tag) note images "$arg" ;; esac
      case "$arg" in --tag=*) note images "${arg#*=}" ;; -t?*) note images "${arg#-t}" ;; esac
      prev=$arg
    done
    exec "$skein_docker" "$@"
    ;;
  pull | tag | "image pull" | "image tag")
    # The name is the last word.
    for arg in "$@"; do :; done
    note images "$arg"
    exec "$skein_docker" "$@"
    ;;
  *) exec "$skein_docker" "$@" ;;
esac

# The caller's own --cgroup-parent wins. Anything else would be skein quietly overruling a request
# somebody made on purpose, on a flag whose whole point is placement. The label still goes on: it
# says whose the container is, which the caller's placement does not change.
cgroup=1
case "$verb" in volume* | network*) cgroup=0 ;; esac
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
