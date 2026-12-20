#!/usr/bin/env bash
# Reproducible English + UI symbol font subsetter for c989m-gui embedded TTFs.
# Requires: python-fonttools (pyftsubset)
# Preserves full copyright/license `name` tables (--name-IDs='*') and kerning/ligatures
# in compliance with SIL OFL-1.1 (Fira Sans) and Bitstream Vera / Arev (DejaVu Sans Mono).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FONTS_DIR="${1:-${SCRIPT_DIR}}"

if ! command -v pyftsubset >/dev/null 2>&1; then
    echo "error: pyftsubset not found (install python-fonttools)" >&2
    exit 1
fi

UNICODES="U+0020-007E,U+00A0-00FF,U+2000-206F,U+2122,U+2190-21FF,U+2200-22FF,U+2300-23FF,U+25A0-25FF,U+2600-26FF,U+2700-27BF,U+FFFD"

for ttf in FiraSans-Regular.ttf FiraSans-SemiBold.ttf DejaVuSansMono.ttf; do
    src="${FONTS_DIR}/${ttf}"
    tmp="${FONTS_DIR}/.${ttf}.subset.tmp"
    before_bytes="$(stat -c '%s' "${src}")"

    pyftsubset "${src}" \
        --output-file="${tmp}" \
        --unicodes="${UNICODES}" \
        --layout-features='kern,liga,calt' \
        --name-IDs='*' \
        --glyph-names \
        --notdef-glyph \
        --notdef-outline \
        --recommended-glyphs

    mv -f "${tmp}" "${src}"
    after_bytes="$(stat -c '%s' "${src}")"
    printf '%-24s %7d B -> %7d B\n' "${ttf}" "${before_bytes}" "${after_bytes}"
done
