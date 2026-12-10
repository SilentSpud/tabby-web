#!/bin/sh
# `tabby` in the image. As root (the entrypoint, `docker exec`'s default) it runs the server binary as the
# `tabby` user, so nothing it creates, such as SQLite's journal, ends up owned by root.
set -eu
bin=/usr/local/lib/tabby/tabby
if [ "$(id -u)" != 0 ]; then
    exec "$bin" "$@"
fi
# A port below 1024 (the old PORT=80) still binds where the runtime doesn't allow it to every user
caps=-all bounding=-all
if [ "${PORT:-8080}" -lt 1024 ] 2>/dev/null; then
    caps=+net_bind_service bounding=-all,+net_bind_service
fi
exec setpriv --reuid=tabby --regid=tabby --init-groups --no-new-privs \
    --inh-caps="$caps" --ambient-caps="$caps" --bounding-set="$bounding" "$bin" "$@"
