#!/usr/bin/env bash
set -euo pipefail

# Build a macOS mdview.app bundle, ad-hoc sign it, and package it as a .dmg and/or .zip.
#
# Usage:
#   packaging/macos/package.sh --binary <path> --arch <x86_64|aarch64|universal> \
#     [--version <ver>] [--out-dir <dir>] [--icon <path>] [--format <both|dmg|zip>]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

APP_NAME="mdview"
BINARY=""
ARCH=""
VERSION=""
OUT_DIR="${REPO_ROOT}/dist"
ICON_SRC="${REPO_ROOT}/assets/icon.png"
FORMAT="both"

usage() {
  sed -n '4,8p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

read_cargo_version() {
  sed -nE 's/^version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "${REPO_ROOT}/Cargo.toml" | head -n1
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary)
      BINARY="${2:-}"
      shift 2
      ;;
    --arch)
      ARCH="${2:-}"
      shift 2
      ;;
    --version)
      VERSION="${2:-}"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="${2:-}"
      shift 2
      ;;
    --icon)
      ICON_SRC="${2:-}"
      shift 2
      ;;
    --format)
      FORMAT="${2:-}"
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
if [[ -z "${ARCH}" ]]; then
  echo "Error: --arch is required (e.g. x86_64, aarch64, universal)" >&2
  exit 1
fi
if [[ -z "${VERSION}" ]]; then
  VERSION="$(read_cargo_version)"
fi
if [[ -z "${VERSION}" ]]; then
  echo "Error: could not determine version; pass --version" >&2
  exit 1
fi
if [[ ! -f "${ICON_SRC}" ]]; then
  echo "Error: icon not found: ${ICON_SRC}" >&2
  exit 1
fi
case "${FORMAT}" in
  both|dmg|zip) ;;
  *)
    echo "Error: invalid --format '${FORMAT}' (expected both, dmg, or zip)" >&2
    exit 1
    ;;
esac

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "Error: packaging/macos/package.sh must be run on macOS (requires sips, iconutil, codesign, hdiutil, ditto)." >&2
  exit 1
fi

for tool in sips iconutil codesign python3; do
  if ! command -v "${tool}" >/dev/null 2>&1; then
    echo "Error: required tool not found: ${tool}" >&2
    exit 1
  fi
done
if [[ "${FORMAT}" == "both" || "${FORMAT}" == "dmg" ]]; then
  command -v hdiutil >/dev/null 2>&1 || { echo "Error: required tool not found: hdiutil" >&2; exit 1; }
fi
if [[ "${FORMAT}" == "both" || "${FORMAT}" == "zip" ]]; then
  command -v ditto >/dev/null 2>&1 || { echo "Error: required tool not found: ditto" >&2; exit 1; }
fi

# Apple CFBundleVersion prefers dot-separated numeric components.
SHORT_VERSION="${VERSION#v}"
BUNDLE_VERSION="$(printf '%s' "${SHORT_VERSION}" | sed -E 's/[-+].*$//')"
if [[ -z "${BUNDLE_VERSION}" ]]; then
  BUNDLE_VERSION="0.0.0"
fi

mkdir -p "${OUT_DIR}"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${WORK_DIR}"' EXIT

APP_DIR="${WORK_DIR}/${APP_NAME}.app"
CONTENTS_DIR="${APP_DIR}/Contents"
MACOS_DIR="${CONTENTS_DIR}/MacOS"
RESOURCES_DIR="${CONTENTS_DIR}/Resources"
ICONSET_DIR="${WORK_DIR}/${APP_NAME}.iconset"

mkdir -p "${MACOS_DIR}" "${RESOURCES_DIR}" "${ICONSET_DIR}"

# Copy executable
cp "${BINARY}" "${MACOS_DIR}/${APP_NAME}"
chmod 755 "${MACOS_DIR}/${APP_NAME}"

# Copy documentation assets into bundle Resources
cp "${REPO_ROOT}/LICENSE" "${RESOURCES_DIR}/LICENSE"
cp "${REPO_ROOT}/README.md" "${RESOURCES_DIR}/README.md"

# Generate .icns icon set from PNG source
generate_icon() {
  local size="$1"
  local filename="$2"
  sips -z "${size}" "${size}" "${ICON_SRC}" --out "${ICONSET_DIR}/${filename}" >/dev/null
}

generate_icon 16   "icon_16x16.png"
generate_icon 32   "icon_16x16@2x.png"
generate_icon 32   "icon_32x32.png"
generate_icon 64   "icon_32x32@2x.png"
generate_icon 128  "icon_128x128.png"
generate_icon 256  "icon_128x128@2x.png"
generate_icon 256  "icon_256x256.png"
generate_icon 512  "icon_256x256@2x.png"
generate_icon 512  "icon_512x512.png"
generate_icon 1024 "icon_512x512@2x.png"

iconutil -c icns "${ICONSET_DIR}" -o "${RESOURCES_DIR}/${APP_NAME}.icns"

# Render Info.plist cleanly (escaping any XML special characters)
python3 - "${SCRIPT_DIR}/Info.plist.template" "${CONTENTS_DIR}/Info.plist" "${SHORT_VERSION}" "${BUNDLE_VERSION}" <<'PY'
import html, pathlib, sys
template_path, out_path, short_ver, bundle_ver = sys.argv[1:5]
content = pathlib.Path(template_path).read_text(encoding="utf-8")
content = content.replace("__SHORT_VERSION__", html.escape(short_ver, quote=False))
content = content.replace("__BUNDLE_VERSION__", html.escape(bundle_ver, quote=False))
pathlib.Path(out_path).write_text(content, encoding="utf-8")
PY

if command -v plutil >/dev/null 2>&1; then
  plutil -lint "${CONTENTS_DIR}/Info.plist" >/dev/null
fi

# Ad-hoc sign the app bundle
codesign --force --deep --sign - "${APP_DIR}"
codesign --verify --deep --strict "${APP_DIR}"

if [[ "${FORMAT}" == "both" || "${FORMAT}" == "dmg" ]]; then
  DMG_STAGE="${WORK_DIR}/dmg-stage"
  DMG_OUT="${OUT_DIR}/${APP_NAME}-macos-${ARCH}.dmg"
  mkdir -p "${DMG_STAGE}"
  cp -R "${APP_DIR}" "${DMG_STAGE}/${APP_NAME}.app"
  ln -s /Applications "${DMG_STAGE}/Applications"
  rm -f "${DMG_OUT}"

  # Retry briefly in case macOS Finder/Spotlight holds the image busy on CI runners.
  attempt=1
  until hdiutil create \
    -volname "${APP_NAME}" \
    -srcfolder "${DMG_STAGE}" \
    -ov \
    -format UDZO \
    "${DMG_OUT}"; do
    if [[ "${attempt}" -ge 3 ]]; then
      echo "Error: hdiutil create failed after ${attempt} attempts" >&2
      exit 1
    fi
    attempt=$((attempt + 1))
    echo "Retrying hdiutil create (attempt ${attempt}/3)..." >&2
    sleep 2
  done
  echo "Created ${DMG_OUT}"
fi

if [[ "${FORMAT}" == "both" || "${FORMAT}" == "zip" ]]; then
  ZIP_OUT="${OUT_DIR}/${APP_NAME}-macos-${ARCH}.zip"
  rm -f "${ZIP_OUT}"
  ditto -c -k --keepParent "${APP_DIR}" "${ZIP_OUT}"
  echo "Created ${ZIP_OUT}"
fi
