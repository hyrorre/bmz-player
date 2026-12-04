#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work_dir="$(mktemp -d "${TMPDIR:-/tmp}/bmz-test-macho.XXXXXX")"
trap 'rm -rf -- "${work_dir}"' EXIT
app="${work_dir}/Test.app"
binary="${app}/Contents/MacOS/bmz-player"
mkdir -p "${app}/Contents/MacOS"
cat > "${app}/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>LSMinimumSystemVersion</key><string>11.0</string></dict></plist>
PLIST
echo 'int main(void) { return 0; }' > "${work_dir}/main.c"

xcrun clang -arch x86_64 -mmacosx-version-min=10.13 "${work_dir}/main.c" -o "${work_dir}/intel"
xcrun clang -arch arm64 -mmacosx-version-min=11.0 "${work_dir}/main.c" -o "${work_dir}/arm"
xcrun clang -arch arm64 -mmacosx-version-min=12.0 "${work_dir}/main.c" -o "${work_dir}/arm-newer"

verify() {
  bash "${script_dir}/package-macos-app.sh" --verify-app "${app}" "$1" 11.0
}

cp "${work_dir}/arm" "${binary}"
verify arm64
if verify x86_64 > "${work_dir}/rejected.log" 2>&1; then
  echo "Accepted a binary without the required slice" >&2
  exit 1
fi
grep -F 'missing x86_64' "${work_dir}/rejected.log"

lipo -create "${work_dir}/intel" "${work_dir}/arm" -output "${binary}"
verify x86_64
lipo -create "${work_dir}/intel" "${work_dir}/arm-newer" -output "${binary}"
if verify x86_64 > "${work_dir}/rejected.log" 2>&1; then
  echo "Accepted a universal binary with a newer arm64 slice" >&2
  exit 1
fi
grep -F '(arm64) requires macOS 12.0' "${work_dir}/rejected.log"
