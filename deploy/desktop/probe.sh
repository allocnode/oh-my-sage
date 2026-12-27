#!/bin/sh
# Read-only checks. This script is also the preamble to install.sh.
set -eu
umask 077
export LC_ALL=C
PATH="${PATH:-/usr/bin:/bin}:/usr/local/bin:/usr/sbin:/usr/local/sbin:/var/packages/ContainerManager/target/usr/bin"
export PATH
fail() { printf 'SAGE_ERROR %s\n' "$1"; exit 1; }
image='ghcr.io/allocnode/oh-my-sage:0.8.0-preview.5'
command -v docker >/dev/null 2>&1 || fail nas_no_docker
unset DOCKER_HOST DOCKER_CONTEXT COMPOSE_FILE COMPOSE_PROJECT_NAME
# Do not act on a remote Docker context configured on the SSH host.
if docker context show >/dev/null 2>&1; then
  socket=$(docker context inspect --format '{{.Endpoints.docker.Host}}' 2>/dev/null) || fail nas_remote_context
  case "$socket" in
    unix://*) export DOCKER_HOST="$socket" ;;
    *) fail nas_remote_context ;;
  esac
fi
docker_version=$(docker version --format '{{.Server.Version}}' 2>/dev/null) || fail nas_docker_denied
case "$(docker version --format '{{.Server.Os}}/{{.Server.Arch}}' 2>/dev/null)" in
  linux/amd64|linux/x86_64) arch=amd64 ;;
  linux/arm64|linux/aarch64) arch=arm64 ;;
  *) fail nas_arch ;;
esac
if docker compose version >/dev/null 2>&1; then
  compose() { docker compose "$@"; }
  flavor=plugin
elif docker-compose version >/dev/null 2>&1; then
  compose() { docker-compose "$@"; }
  flavor=standalone
else
  fail nas_no_compose
fi
[ -n "$HOME" ] && [ -d "$HOME" ] && [ -w "$HOME" ] || fail nas_directory
cached=0
if docker image inspect "$image" >/dev/null 2>&1; then cached=1; fi
# Account for both host listeners and published ports with no userland proxy.
[ -r /proc/net/tcp ] || fail nas_ports
listeners=$(cat /proc/net/tcp /proc/net/tcp6 2>/dev/null || cat /proc/net/tcp)
published=$(docker ps --format '{{.Ports}}' 2>/dev/null) || fail nas_docker_denied
port=3790
while :; do
  hex=$(printf '%04X' "$port")
  case "$published" in
    *":$port->"*) ;;
    *) case "$listeners" in
         *":$hex "*) ;;
         *) break ;;
       esac ;;
  esac
  if [ "$port" = 3790 ]; then port=13790; else port=$((port + 1)); fi
  [ "$port" -lt 13854 ] || fail nas_ports
done
# Only send a display label for known NAS systems. Do not expose the hostname.
if [ -d /etc/trim ] && [ -d /usr/trim ]; then
  printf 'SAGE_HOST fnos\n'
elif [ -f /etc/synoinfo.conf ]; then
  printf 'SAGE_HOST synology\n'
fi
printf 'SAGE_PROBE %s %s %s %s %s\n' "$arch" "$flavor" "$docker_version" "$cached" "$port"
