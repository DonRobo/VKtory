#!/usr/bin/env bash
# save.sh <backup|restore|list|use> [name] [source]: keep and switch the title's save folder.
#
# The title's saves live in the Proton prefix, outside the repo; a measurement run
# must start from the same point every time. `backup` copies the current saves under
# VKTORY_DATA/saves-backup/<name>, `restore` copies one back, and `use` backs up the
# current saves and installs a zip or directory as the new saves (docs/SCENES.md).
set -euo pipefail
. "$(dirname "$0")/lib.sh"
TITLE_ID=${VKTORY_TITLE_ID:-7952987A}
SAVES="$VKTORY_PREFIX/pfx/drive_c/users/steamuser/AppData/Local/victory/data/$TITLE_ID/saves"
BACKUPS="$VKTORY_DATA/saves-backup"
OP=${1:?backup|restore|list|use}
NAME=${2:-}

case "$OP" in
    backup)
        need "$SAVES" "the title's save folder ($SAVES)"
        [ -n "$NAME" ] || { echo "save.sh backup <name>" >&2; exit 2; }
        mkdir -p "$BACKUPS"
        D="$BACKUPS/$NAME"
        rm -rf "$D"
        cp -a "$SAVES" "$D"
        echo "saved $SAVES -> $D"
        ;;
    restore)
        [ -n "$NAME" ] || { echo "save.sh restore <name>" >&2; exit 2; }
        D="$BACKUPS/$NAME"
        need "$D" "backup $NAME"
        mkdir -p "$(dirname "$SAVES")"
        rm -rf "$SAVES"
        cp -a "$D" "$SAVES"
        echo "restored $D -> $SAVES"
        ;;
    list)
        ls -1 "$BACKUPS" 2>/dev/null || true
        ;;
    use)
        [ -n "$NAME" ] && [ -n "${3:-}" ] || { echo "save.sh use <name> <zip-or-dir>" >&2; exit 2; }
        SRC=$3
        "$0" backup "$NAME"
        rm -rf "$SAVES"
        mkdir -p "$SAVES"
        if [ -d "$SRC" ]; then
            cp -a "$SRC"/. "$SAVES"/
        else
            need "$SRC" "the save archive"
            unzip -q "$SRC" -d "$SAVES"
        fi
        echo "installed $SRC into $SAVES (original saved as $NAME)"
        ;;
    *)
        echo "save.sh <backup|restore|list|use> [name] [source]" >&2
        exit 2
        ;;
esac
