#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
case "$2" in
  server) app=aster-server; account=aster ;;
  relay) app=aster-relay-server; account=aster-relay ;;
  *) exit 2 ;;
esac
bin=/usr/local/bin/$app
unit=/etc/systemd/system/$app.service
case "$1" in
  install)
    test -x "target/release/$app"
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
    install -m 755 "target/release/$app" "$bin"
    install -m 644 "deploy/$app.service" "$unit"
    systemctl daemon-reload
    ;;
  upgrade)
    test -f "$unit"
    test -x "$bin"
    install -m 755 "target/release/$app" "$bin.next"
    cp -p "$bin" "$bin.previous"
    mv "$bin.next" "$bin"
    if ! systemctl restart "$app"; then
      mv "$bin.previous" "$bin"
      systemctl restart "$app"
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
