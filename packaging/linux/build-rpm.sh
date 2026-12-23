#!/usr/bin/env bash
set -euo pipefail

# Build an RPM (.rpm) package for mdview using rpmbuild.
#
# Usage:
#   packaging/linux/build-rpm.sh --binary <path> [--version <ver>] \
#     [--release <rel>] [--arch <x86_64|aarch64>] [--out-dir <dir>]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

PKG_NAME="mdview"
BINARY=""
VERSION=""
RELEASE="1"
RPM_ARCH=""
OUT_DIR="${REPO_ROOT}/dist"

usage() {
  sed -n '4,8p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

read_cargo_version() {
  sed -nE 's/^version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "${REPO_ROOT}/Cargo.toml" | head -n1
}

map_rpm_arch() {
  local raw="$1"
  case "${raw}" in
    x86_64|amd64) echo "x86_64" ;;
    aarch64|arm64) echo "aarch64" ;;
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
      RPM_ARCH="$(map_rpm_arch "${2:-}")"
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
if [[ -z "${RPM_ARCH}" ]]; then
  RPM_ARCH="$(map_rpm_arch "$(uname -m)")"
fi

if ! command -v rpmbuild >/dev/null 2>&1; then
  echo "Error: rpmbuild not found (install 'rpm' on Debian/Ubuntu or 'rpm-build' on Fedora/RHEL)" >&2
  exit 1
fi

# RPM forbids '-' in Version; strip leading 'v', drop '+build', and map '-' to '~' for prerelease ordering.
RAW_VERSION="${VERSION#v}"
RPM_VERSION="${RAW_VERSION%%+*}"
RPM_VERSION="${RPM_VERSION//-/\~}"
RPM_RELEASE="${RELEASE//-/.}"
CHANGELOG_DATE="$(LC_ALL=C date '+%a %b %d %Y')"

mkdir -p "${OUT_DIR}"
TOPDIR="$(mktemp -d)"
trap 'rm -rf "${TOPDIR}"' EXIT

mkdir -p "${TOPDIR}"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}

cp "${BINARY}" "${TOPDIR}/SOURCES/mdview"
chmod 0755 "${TOPDIR}/SOURCES/mdview"
cp "${SCRIPT_DIR}/mdview.desktop" "${TOPDIR}/SOURCES/mdview.desktop"
cp "${REPO_ROOT}/assets/icon.png" "${TOPDIR}/SOURCES/icon.png"
cp "${REPO_ROOT}/assets/icon.svg" "${TOPDIR}/SOURCES/icon.svg"
cp "${REPO_ROOT}/LICENSE" "${TOPDIR}/SOURCES/LICENSE"
cp "${REPO_ROOT}/README.md" "${TOPDIR}/SOURCES/README.md"

python3 - "${SCRIPT_DIR}/mdview.spec.in" "${TOPDIR}/SPECS/${PKG_NAME}.spec" \
  "${RPM_VERSION}" "${RPM_RELEASE}" "${RPM_ARCH}" "${RAW_VERSION}" "${CHANGELOG_DATE}" <<'PY'
import pathlib, sys
spec_in, spec_out, rpm_ver, rpm_rel, rpm_arch, raw_ver, changelog_date = sys.argv[1:8]
text = pathlib.Path(spec_in).read_text(encoding="utf-8")
replacements = {
    "__RPM_VERSION__": rpm_ver,
    "__RPM_RELEASE__": rpm_rel,
    "__RPM_ARCH__": rpm_arch,
    "__RAW_VERSION__": raw_ver,
    "__CHANGELOG_DATE__": changelog_date,
}
for k, v in replacements.items():
    text = text.replace(k, v)
pathlib.Path(spec_out).write_text(text, encoding="utf-8")
PY

rpmbuild \
  --define "_topdir ${TOPDIR}" \
  --define "dist %{nil}" \
  --target "${RPM_ARCH}" \
  -bb "${TOPDIR}/SPECS/${PKG_NAME}.spec"

BUILT_RPM="$(find "${TOPDIR}/RPMS" -name '*.rpm' -type f | head -n1)"
if [[ -z "${BUILT_RPM}" ]]; then
  echo "Error: rpmbuild succeeded but no .rpm file was found under ${TOPDIR}/RPMS" >&2
  exit 1
fi

OUT_FILE="${OUT_DIR}/${PKG_NAME}-${RPM_VERSION}-${RPM_RELEASE}.${RPM_ARCH}.rpm"
rm -f "${OUT_FILE}"
cp "${BUILT_RPM}" "${OUT_FILE}"

echo "Created ${OUT_FILE}"
