# Append after probe.sh. Only create a new, isolated Compose project.
project='@PROJECT@'
case "$project" in oms-????????????????) ;; *) fail nas_project ;; esac
[ -z "$existing" ] || fail nas_existing
[ "$port" = '@PORT@' ] || fail nas_plan_changed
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
prepare_image
mkdir -m 700 "$project" || fail nas_directory
cd "$project" || fail nas_directory
set -C
cat > compose.yml <<'SAGE_YAML'
@YAML@
SAGE_YAML
run_compose config -q >/dev/null 2>&1 || fail nas_compose
run_compose up -d --no-build --no-recreate >/dev/null 2>&1 || fail nas_start
id=$(run_compose ps -q "$project" 2>/dev/null) || fail nas_start
[ -n "$id" ] || fail nas_start
check_health
