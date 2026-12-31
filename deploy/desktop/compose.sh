prepare_image() {
  if [ "$cached" = 0 ]; then
    docker pull "$image" </dev/null >/dev/null 2>&1 || fail nas_pull
  fi
  platform=$(docker image inspect --format '{{.Os}}/{{.Architecture}}' "$image" 2>/dev/null) || fail nas_pull
  [ "$platform" = "linux/$arch" ] || fail nas_arch
}
run_compose() { compose -f compose.yml -p "$project" "$@" </dev/null; }
