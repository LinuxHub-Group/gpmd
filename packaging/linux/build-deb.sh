#!/usr/bin/env bash
set -euo pipefail

# Build a Debian (.deb) package for mdview using dpkg-deb.
#
# Usage:
#   packaging/linux/build-deb.sh --binary <path> [--version <ver>] \
#     [--release <rel>] [--arch <amd64|arm64>] [--out-dir <dir>]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

PKG_NAME="mdview"
BINARY=""
VERSION=""
RELEASE="1"
DEB_ARCH=""
OUT_DIR="${REPO_ROOT}/dist"

usage() {
  sed -n '4,8p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

read_cargo_version() {
  sed -nE 's/^version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "${REPO_ROOT}/Cargo.toml" | head -n1
}

map_deb_arch() {
  local raw="$1"
  case "${raw}" in
    x86_64|amd64) echo "amd64" ;;
    aarch64|arm64) echo "arm64" ;;
    *) echo "${raw}" ;;
  esac
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary)
      BINARY="${2:-}"
      shift 2
      ;;
    --version)
      VERSION="${2:-}"
      shift 2
      ;;
    --release)
      RELEASE="${2:-}"
      shift 2
      ;;
    --arch)
      DEB_ARCH="$(map_deb_arch "${2:-}")"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="${2:-}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Error: unknown argument: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

if [[ -z "${BINARY}" ]]; then
  echo "Error: --binary is required" >&2
  exit 1
fi
if [[ ! -f "${BINARY}" ]]; then
  echo "Error: binary not found: ${BINARY}" >&2
  exit 1
fi
if [[ -z "${VERSION}" ]]; then
  VERSION="$(read_cargo_version)"
fi
if [[ -z "${VERSION}" ]]; then
  echo "Error: could not determine version; pass --version" >&2
  exit 1
fi
if [[ -z "${DEB_ARCH}" ]]; then
  DEB_ARCH="$(map_deb_arch "$(uname -m)")"
fi

if ! command -v dpkg-deb >/dev/null 2>&1; then
  echo "Error: dpkg-deb not found (install the 'dpkg' package)" >&2
  exit 1
fi

# Strip leading 'v' and convert semver prerelease '-' to '~' for Debian sorting.
DEB_VERSION="${VERSION#v}"
DEB_VERSION="${DEB_VERSION%%+*}"
DEB_VERSION="${DEB_VERSION//-/\~}"

mkdir -p "${OUT_DIR}"
STAGE="$(mktemp -d)"
trap 'rm -rf "${STAGE}"' EXIT
chmod 0755 "${STAGE}"

install -d -m 0755 \
  "${STAGE}/DEBIAN" \
  "${STAGE}/usr/bin" \
  "${STAGE}/usr/share/applications" \
  "${STAGE}/usr/share/icons/hicolor/512x512/apps" \
  "${STAGE}/usr/share/icons/hicolor/scalable/apps" \
  "${STAGE}/usr/share/doc/${PKG_NAME}"

install -m 0755 "${BINARY}" "${STAGE}/usr/bin/${PKG_NAME}"
install -m 0644 "${SCRIPT_DIR}/mdview.desktop" "${STAGE}/usr/share/applications/${PKG_NAME}.desktop"
install -m 0644 "${REPO_ROOT}/assets/icon.png" "${STAGE}/usr/share/icons/hicolor/512x512/apps/${PKG_NAME}.png"
install -m 0644 "${REPO_ROOT}/assets/icon.svg" "${STAGE}/usr/share/icons/hicolor/scalable/apps/${PKG_NAME}.svg"
install -m 0644 "${REPO_ROOT}/LICENSE" "${STAGE}/usr/share/doc/${PKG_NAME}/copyright"
install -m 0644 "${REPO_ROOT}/README.md" "${STAGE}/usr/share/doc/${PKG_NAME}/README.md"

INSTALLED_KB="$(du -sk "${STAGE}/usr" | awk '{print $1}')"

cat > "${STAGE}/DEBIAN/control" <<EOF
Package: ${PKG_NAME}
Version: ${DEB_VERSION}-${RELEASE}
Section: utils
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Maintainer: Xakura <https://github.com/LinuxHub-Group/gpmd>
Homepage: https://github.com/LinuxHub-Group/gpmd
Depends: libc6, libfontconfig1, libxkbcommon0, libxkbcommon-x11-0, libxcb1, libwayland-client0, libvulkan1
Description: Lightweight, read-only, Zed-styled Markdown viewer
 mdview is a fast, read-only Markdown viewer built with Rust and GPUI.
 It supports Light/Dark themes, heading outline navigation, lazy syntax
 highlighting, real text selection, and custom scrollbars with 0% idle usage.
EOF
chmod 0644 "${STAGE}/DEBIAN/control"

cat > "${STAGE}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = "configure" ]; then
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
  fi
  touch --no-create /usr/share/icons/hicolor >/dev/null 2>&1 || true
  if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
  fi
fi
EOF
chmod 0755 "${STAGE}/DEBIAN/postinst"

cat > "${STAGE}/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications || true
fi
touch --no-create /usr/share/icons/hicolor >/dev/null 2>&1 || true
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
EOF
chmod 0755 "${STAGE}/DEBIAN/postrm"

OUT_FILE="${OUT_DIR}/${PKG_NAME}_${DEB_VERSION}-${RELEASE}_${DEB_ARCH}.deb"
rm -f "${OUT_FILE}"

dpkg_help="$(dpkg-deb --help 2>&1 || true)"
if [[ "${dpkg_help}" == *"--root-owner-group"* ]]; then
  dpkg-deb --root-owner-group --build "${STAGE}" "${OUT_FILE}" >/dev/null
else
  dpkg-deb --build "${STAGE}" "${OUT_FILE}" >/dev/null
fi

echo "Created ${OUT_FILE}"
