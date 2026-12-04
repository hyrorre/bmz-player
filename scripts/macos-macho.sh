# Shared by the macOS FFmpeg build and app packaging scripts.

version_lte() {
  awk -v actual="$1" -v limit="$2" '
    BEGIN {
      actual_count = split(actual, actual_parts, ".")
      limit_count = split(limit, limit_parts, ".")
      count = actual_count > limit_count ? actual_count : limit_count
      for (i = 1; i <= count; i++) {
        actual_part = i <= actual_count ? actual_parts[i] + 0 : 0
        limit_part = i <= limit_count ? limit_parts[i] + 0 : 0
        if (actual_part < limit_part) exit 0
        if (actual_part > limit_part) exit 1
      }
      exit 0
    }
  '
}

macho_minimum_version() {
  vtool -arch "$2" -show-build "$1" | awk '
    $1 == "cmd" { command = $2; platform = "" }
    $1 == "platform" { platform = $2 }
    command == "LC_BUILD_VERSION" && platform == "MACOS" && $1 == "minos" { print $2 }
    command == "LC_VERSION_MIN_MACOSX" && $1 == "version" { print $2 }
  '
}

macho_architectures() {
  local archs
  archs="$(lipo -archs "$1")" || return
  [[ " ${archs} " == *" $2 "* ]] || die "$1 is missing $2 (found: ${archs})"
  printf '%s\n' "${archs}"
}

verify_macho_minimum() {
  local binary="$1" arch="$2" expected="$3" minos
  minos="$(macho_minimum_version "${binary}" "${arch}")" || die "cannot read Mach-O version: ${binary} (${arch})"
  [[ "${minos}" =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]] || die "invalid macOS deployment target: ${binary} (${arch})"
  version_lte "${minos}" "${expected}" || die "${binary} (${arch}) requires macOS ${minos}, expected ${expected} or older"
  echo "==> Verified ${binary} (${arch}): macOS ${minos}+"
}
