#!/usr/bin/env bash
# Copyright (C) 2026 Ilton Salvador
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Monta o pacote Debian (.deb) do Nestor usando apenas `dpkg-deb`.
# Uso:
#   ./packaging/debian/build-deb.sh <binario> <versao> <dir_saida> [arch] [--stage-only]

set -euo pipefail

if [ "$#" -lt 3 ]; then
    echo "Uso: $0 <binario> <versao> <dir_saida> [arch] [--stage-only]" >&2
    exit 2
fi

BIN_PATH="$1"
VERSION="$2"
OUT_DIR="$3"
ARCH="${4:-amd64}"
STAGE_ONLY="false"
if [ "${5:-}" = "--stage-only" ] || [ "${4:-}" = "--stage-only" ]; then
    STAGE_ONLY="true"
    if [ "${4:-}" = "--stage-only" ]; then
        ARCH="amd64"
    fi
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

if [ ! -x "$BIN_PATH" ]; then
    echo "Erro: binário executável não encontrado em '$BIN_PATH'" >&2
    exit 1
fi

DEB_NAME="nestor_${VERSION}_${ARCH}.deb"
STAGE_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/nestor-deb.XXXXXX")"
PKG_DIR="${STAGE_ROOT}/pkg"
ICON_DIR="${STAGE_ROOT}/icons"
trap 'rm -rf "$STAGE_ROOT"' EXIT

mkdir -p \
    "${PKG_DIR}/DEBIAN" \
    "${PKG_DIR}/usr/bin" \
    "${PKG_DIR}/usr/share/applications" \
    "${PKG_DIR}/usr/share/mime/packages" \
    "${PKG_DIR}/usr/share/doc/nestor" \
    "${PKG_DIR}/usr/share/icons/hicolor/48x48/apps" \
    "${PKG_DIR}/usr/share/icons/hicolor/128x128/apps" \
    "${PKG_DIR}/usr/share/icons/hicolor/256x256/apps" \
    "${OUT_DIR}"

# Exporta ícones oficiais diretamente do binário (app_icon.rs)
"${BIN_PATH}" --export-icons "${ICON_DIR}"

install -m 0755 "${BIN_PATH}" "${PKG_DIR}/usr/bin/nestor"
install -m 0644 "${SCRIPT_DIR}/nestor.desktop" "${PKG_DIR}/usr/share/applications/nestor.desktop"
install -m 0644 "${SCRIPT_DIR}/nestor-eda.xml" "${PKG_DIR}/usr/share/mime/packages/nestor-eda.xml"
install -m 0644 "${ICON_DIR}/nestor-48.png" "${PKG_DIR}/usr/share/icons/hicolor/48x48/apps/nestor.png"
install -m 0644 "${ICON_DIR}/nestor-128.png" "${PKG_DIR}/usr/share/icons/hicolor/128x128/apps/nestor.png"
install -m 0644 "${ICON_DIR}/nestor-256.png" "${PKG_DIR}/usr/share/icons/hicolor/256x256/apps/nestor.png"
install -m 0644 "${REPO_ROOT}/LICENSE" "${PKG_DIR}/usr/share/doc/nestor/copyright"
install -m 0644 "${REPO_ROOT}/README.md" "${PKG_DIR}/usr/share/doc/nestor/README.md"

INSTALLED_SIZE="$(du -sk "${PKG_DIR}/usr" | cut -f1)"

cat > "${PKG_DIR}/DEBIAN/control" <<EOF
Package: nestor
Version: ${VERSION}
Section: editors
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_SIZE}
Maintainer: Ilton Salvador <iltonsalvador@users.noreply.github.com>
Depends: libc6, libx11-6, libxcb1, libxkbcommon0, libwayland-client0, libgl1 | libvulkan1
Recommends: fontconfig, xdg-desktop-portal
Homepage: https://github.com/iltonsalvador/nestor
Description: Nested Data Editor (spreadsheet-like editor for hierarchical data)
 Nestor is a local, self-contained desktop application for creating, viewing,
 editing, filtering, and summarizing hierarchical nested data (.eda) in a
 single master-detail grid with formulas, conditional formatting, and charts.
EOF

cat > "${PKG_DIR}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = "configure" ]; then
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q /usr/share/applications || true
    command -v update-mime-database >/dev/null 2>&1 && update-mime-database /usr/share/mime || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
exit 0
EOF
chmod 0755 "${PKG_DIR}/DEBIAN/postinst"

cat > "${PKG_DIR}/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = "remove" ] || [ "$1" = "purge" ]; then
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q /usr/share/applications || true
    command -v update-mime-database >/dev/null 2>&1 && update-mime-database /usr/share/mime || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
exit 0
EOF
chmod 0755 "${PKG_DIR}/DEBIAN/postrm"

if [ "${STAGE_ONLY}" = "true" ]; then
    echo "Staging Debian validado com sucesso (Installed-Size=${INSTALLED_SIZE} KiB, pacote=${DEB_NAME})."
    exit 0
fi

if ! command -v dpkg-deb >/dev/null 2>&1; then
    echo "Erro: 'dpkg-deb' não encontrado neste ambiente. Execute em Debian/Ubuntu ou via GitHub Actions release.yml." >&2
    exit 1
fi

dpkg-deb --build --root-owner-group "${PKG_DIR}" "${OUT_DIR}/${DEB_NAME}"
(cd "${OUT_DIR}" && sha256sum "${DEB_NAME}" > "${DEB_NAME}.sha256")
echo "Pacote gerado: ${OUT_DIR}/${DEB_NAME}"
