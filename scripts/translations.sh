#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
bin=$("${QMAKE:-qmake6}" -query QT_INSTALL_BINS)
for catalog in i18n/*.ts; do
    "$bin/lupdate" ui/app.cpp ui/dialogs.h ui/signin.h ui/layout.h ui/page.h ui/files.h ui/terminal.h \
        ui/inspection.h ui/search.h ui/i18n.h i18n/core.h -no-obsolete -locations none -ts "$catalog"
    "$bin/lcheck" "$catalog"
    if grep -q 'type="unfinished"' "$catalog"; then
        echo "Unfinished translations in $catalog" >&2
        exit 1
    fi
    "$bin/lrelease" "$catalog" -qm "${catalog%.ts}.qm"
done
