# The probe runs again on this SSH connection. Match the selected container
# and version before touching its original Compose project.
[ "${kind:-}" = managed ] && [ "$existing" = '@PROJECT@' ] &&
  [ "$port" = '@PORT@' ] && [ "$id" = '@ID@' ] &&
  [ "$version" = '@VERSION@' ] || fail nas_plan_changed
project="$existing"
cd "$folder" || fail nas_directory
prepare_image
original=$(inspect '{{.Image}}') || fail nas_plan_changed
[ "$(docker image inspect --format '{{.Id}}' "$current" 2>/dev/null)" = "$original" ] || fail nas_plan_changed
# The image may have taken a while to download. Recheck both file and
# container before replacing anything, including after another SSH install.
managed_project || fail nas_plan_changed
[ "$(run_compose ps -aq "$project" 2>/dev/null | cut -c1-12)" = "$id" ] || fail nas_plan_changed
set_image() {
  tmp=$(mktemp ./compose.yml.XXXXXX) || return 1
  if sed "s|^    image: .*|    image: $1|" "$config" > "$tmp" &&
     compose -f "$tmp" -p "$project" config -q </dev/null >/dev/null 2>&1 &&
     mv -f "$tmp" "$config"; then
    return 0
  fi
  rm -f "$tmp"
  return 1
}
recreate() {
  run_compose up -d --no-build --no-deps --force-recreate "$project" >/dev/null 2>&1 || return 1
  id=$(run_compose ps -q "$project" 2>/dev/null) || return 1
  [ -n "$id" ] && [ "$(inspect '{{.Config.Image}}')" = "$1" ] && wait_healthy
}
# Complete the health check even if the client loses its SSH connection.
trap '' HUP
if [ "$current" != "$image" ]; then
  set_image "$image" || fail nas_maintenance
fi
if recreate "$image"; then
  printf 'SAGE_MAINTAINED %s %s\n' "$project" "$port"
  exit 0
fi
if [ "$current" != "$image" ]; then
  set_image "$current" || fail nas_recovery
fi
recreate "$current" || fail nas_recovery
fail nas_rollback
