#!/bin/sh
# Started as root (the default), hands the unprivileged `tabby` user what older root-run images left behind:
# the SQLite database and its directory, and gateway TLS files it can't read. `tabby` itself (tabby.sh) then
# drops to that user. Started as another user (`--user`, Kubernetes runAsUser), it changes nothing.
set -eu

if [ "$(id -u)" != 0 ]; then
    exec "$@"
fi

say() { echo "entrypoint: $*" >&2; }
as_tabby() { setpriv --reuid=tabby --regid=tabby --init-groups "$@"; }

# sqlite:////abs/path.db or sqlite:///relative.db (relative to the working directory), as the server reads it
case "${DATABASE_URL:-}" in
    sqlite:////*) db="/${DATABASE_URL#sqlite:////}" ;;
    sqlite:///*) db="$(pwd)/${DATABASE_URL#sqlite:///}" ;;
    *) db="" ;;
esac
db="${db%%\?*}"
if [ -n "$db" ] && [ "$db" != "/:memory:" ]; then
    dir="$(dirname "$db")"
    mkdir -p "$dir"
    # SQLite writes its journal next to the database, so the directory has to be writable too; never take
    # over a directory the image owns
    case "$dir" in
        / | /app | /app/* | /usr | /usr/* | /etc | /etc/* | /bin | /sbin | /lib | /lib/*)
            say "$dir is not a data directory; put the database on a volume such as /data" ;;
        *)
            if [ "$(stat -c %U "$dir")" != tabby ]; then
                say "giving $dir to the tabby user"
                chown tabby:tabby "$dir"
            fi ;;
    esac
    for f in "$db" "$db-wal" "$db-shm" "$db-journal"; do
        if [ -e "$f" ] && [ "$(stat -c %U "$f")" != tabby ]; then
            say "giving $f to the tabby user"
            chown tabby:tabby "$f"
        fi
    done
fi

# Mounted keys are often root-only (0600): copy them where tabby can read them rather than loosen the mount
for var in CONNECTION_GATEWAY_AUTH_CA CONNECTION_GATEWAY_AUTH_CERTIFICATE CONNECTION_GATEWAY_AUTH_KEY; do
    eval "path=\${$var:-}"
    if [ -n "$path" ] && [ -e "$path" ] && ! as_tabby test -r "$path"; then
        mkdir -p /run/tabby && chown tabby:tabby /run/tabby && chmod 0700 /run/tabby
        copy="/run/tabby/$(basename "$path")"
        install -o tabby -g tabby -m 0400 "$path" "$copy"
        say "$var: $path isn't readable by tabby; using a copy at $copy"
        export "$var=$copy"
    fi
done

exec "$@"
