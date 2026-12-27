# Append after probe.sh. Only create a new, isolated Compose project.
project='@PROJECT@'
case "$project" in oms-????????????????) ;; *) fail nas_project ;; esac
cd "$HOME" || fail nas_directory
[ ! -e "$project" ] && [ ! -L "$project" ] || fail nas_conflict
label="label=com.docker.compose.project=$project"
old=$(docker ps -aq --filter "$label" 2>/dev/null) || fail nas_docker_denied
[ -z "$old" ] || fail nas_conflict
old=$(docker network ls -q --filter "$label" 2>/dev/null) || fail nas_docker_denied
[ -z "$old" ] || fail nas_conflict
old=$(docker volume ls -q --filter "$label" 2>/dev/null) || fail nas_docker_denied
[ -z "$old" ] || fail nas_conflict
if docker network inspect "${project}_default" >/dev/null 2>&1; then fail nas_conflict; fi
for suffix in state account; do
  if docker volume inspect "${project}_${project}-$suffix" >/dev/null 2>&1; then fail nas_conflict; fi
done
if [ "$cached" = 0 ]; then
  docker pull "$image" >/dev/null 2>&1 || fail nas_pull
fi
platform=$(docker image inspect --format '{{.Os}}/{{.Architecture}}' "$image" 2>/dev/null) || fail nas_pull
[ "$platform" = "linux/$arch" ] || fail nas_arch
mkdir -m 700 "$project" || fail nas_directory
cd "$project" || fail nas_directory
# The only variable expanded in this heredoc is the numeric port from probe.sh.
set -C
cat > compose.yml <<SAGE_YAML
@YAML@
SAGE_YAML
run_compose() { compose -f compose.yml -p "$project" "$@"; }
run_compose config -q >/dev/null 2>&1 || fail nas_compose
run_compose up -d --no-build --no-recreate >/dev/null 2>&1 || fail nas_start
id=$(run_compose ps -q "$project" 2>/dev/null) || fail nas_start
[ -n "$id" ] || fail nas_start
# Check the health of this container, not an unrelated service on the host.
n=0
while [ "$n" -lt 60 ]; do
  status=$(docker inspect --format '{{.State.Health.Status}}' "$id" 2>/dev/null) || fail nas_start
  case "$status" in
    healthy) printf 'SAGE_READY %s %s\n' "$project" "$port"; exit 0 ;;
    unhealthy) fail nas_health ;;
  esac
  sleep 1
  n=$((n + 1))
done
fail nas_health
