#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
bin=$("${QMAKE:-qmake6}" -query QT_INSTALL_BINS)
work=$(mktemp -d)
trap 'rm -f "$work/catalog.ts" "$work/catalog.qm"; rmdir "$work"' EXIT
update_catalog() {
    if ! cmp -s "$1" "$2"; then
        cp "$1" "$2"
    fi
}
for catalog in i18n/*.ts; do
    cp "$catalog" "$work/catalog.ts"
    "$bin/lupdate" ui/app.cpp ui/dialogs.h ui/accounts.h ui/signin.h ui/layout.h ui/page.h ui/files.h ui/terminal.h \
        ui/inspection.h ui/hostkeys.h ui/recovery.h ui/search.h ui/ai.h ui/i18n.h i18n/core.h -no-obsolete -locations none -ts "$work/catalog.ts"
    update_catalog "$work/catalog.ts" "$catalog"
    "$bin/lcheck" "$catalog"
    if grep -q 'type="unfinished"' "$catalog"; then
        echo "Unfinished translations in $catalog" >&2
        exit 1
    fi
    "$bin/lrelease" "$catalog" -qm "$work/catalog.qm"
    update_catalog "$work/catalog.qm" "${catalog%.ts}.qm"
done
