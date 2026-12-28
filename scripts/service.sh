#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
test "$#" = 2 || exit 2
case "$2" in
  server) app=aster-server; account=aster; port=8787 ;;
  relay) app=aster-relay-server; account=aster-relay; port=9445 ;;
  *) exit 2 ;;
esac
bin=/usr/local/bin/$app
unit=/etc/systemd/system/$app.service
source_file="target/release/$app"
if [ -f "./$app" ] && [ ! -f Cargo.toml ]; then source_file="./$app"; fi
healthy() {
    tries=0
    consecutive=0
    while [ "$tries" -lt 15 ]; do
        if systemctl is-active --quiet "$app" &&
            [ "$(curl -q --noproxy '*' --max-time 2 -fsS "http://127.0.0.1:$port/healthz")" = ok ]; then
            consecutive=$((consecutive + 1))
            if [ "$consecutive" -ge 2 ]; then return 0; fi
        else
            consecutive=0
        fi
        tries=$((tries + 1))
        sleep 1
    done
    return 1
}
case "$1" in
  install)
    test -x "$source_file"
    test ! -e "$bin" && test ! -e "$unit" || exit 1
    id "$account" >/dev/null 2>&1 || useradd --system --user-group --home-dir /var/lib/aster --no-create-home "$account"
    install -d /etc/aster
    if [ ! -e "/etc/aster/$2.toml" ]; then
      install -m 640 -g "$account" "deploy/$2.toml" "/etc/aster/$2.toml"
    fi
    if [ "$2" = server ] && [ ! -e /etc/aster/server.env ]; then
      umask 077
      token=$(openssl rand -hex 32)
      printf 'ASTER_TOKEN=%s\n' "$token" > /etc/aster/server.env
    fi
    install -m 755 "$source_file" "$bin"
    install -m 644 "deploy/$app.service" "$unit"
    systemctl daemon-reload
    ;;
  upgrade)
    test -f "$unit"
    test -x "$bin"
    command -v curl >/dev/null
    port=${ASTER_HEALTH_PORT:-$port}
    case "$port" in ''|*[!0-9]*) exit 2 ;; esac
    test "$port" -gt 0 && test "$port" -le 65535 || exit 2
    exec 9< "$unit"
    flock -n 9
    if systemctl is-active --quiet "$app"; then
      healthy || { echo "Current service failed health check, upgrade cancelled" >&2; exit 1; }
    fi
    install -m 755 "$source_file" "$bin.next"
    cp -p "$bin" "$bin.previous"
    mv "$bin.next" "$bin"
    if ! systemctl restart "$app" || ! healthy; then
      echo "Upgrade failed, restoring previous binary" >&2
      mv "$bin.previous" "$bin"
      systemctl reset-failed "$app" || true
      if ! systemctl restart "$app" || ! healthy; then
        echo "Restored service unhealthy, inspect logs and database" >&2
      fi
      exit 1
    fi
    ;;
  uninstall)
    test -f "$unit"
    systemctl disable --now "$app"
    rm -f "$unit" "$bin" "$bin.previous"
    systemctl daemon-reload
    ;;
  *) exit 2 ;;
esac
