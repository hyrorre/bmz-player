#!/usr/bin/env bash
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/macos-macho.sh"

usage() {
  cat <<'USAGE'
Usage: scripts/package-macos-app.sh [OPTIONS]
       scripts/package-macos-app.sh --verify-app APP MACH_ARCH MINIMUM_VERSION

Build a macOS .app bundle for BMZ Player.

Options:
  --debug                 Use target/debug/bmz-player instead of release.
  --release               Use target/release/bmz-player (default).
  --target TRIPLE         Pass --target TRIPLE to cargo and read the binary from target/TRIPLE.
  --skip-build            Do not run cargo build; use an existing binary.
  --out-dir DIR           Output directory (default: dist/macos).
  --app-name NAME         App bundle name (default: BMZ Player).
  --bundle-id ID          CFBundleIdentifier (default: net.hyrorre.bmz-player).
  --minimum-system-version VERSION
                          Set the macOS deployment target (x64 default: 10.13;
                          Apple Silicon default: 11.0).
  --bundle-dylibs         Copy non-system dylib dependencies into Contents/Frameworks.
                          Automatically ad-hoc signs unless --sign/--ad-hoc-sign is set.
  --skip-rust-license-report
                          Do not run cargo-about for rust-dependency-licenses.txt.
  --sign IDENTITY         codesign with the given identity.
  --ad-hoc-sign           codesign with ad-hoc identity (-).
  --smoke                 Run a short packaged smoke launch after bundling.
  -h, --help              Show this help.

Environment:
  BMZ_MACOS_APP_NAME      Default app name override.
  BMZ_MACOS_BUNDLE_ID     Default bundle id override.
  BMZ_MACOS_OUT_DIR       Default output directory override.
  BMZ_MACOS_DEPLOYMENT_TARGET
                          Default minimum macOS version override.
  BMZ_CODESIGN_IDENTITY   Default signing identity override.
  BMZ_BUNDLE_DYLIBS=1     Same as --bundle-dylibs.
  BMZ_PACKAGE_SMOKE=1     Same as --smoke.
  BMZ_SKIP_RUST_LICENSE_REPORT=1
                          Same as --skip-rust-license-report.

Notes:
  --bundle-dylibs can copy FFmpeg and codec libraries. Check docs/licenses.md
  before publishing any redistributable artifact created with that option.
  cargo-about is required to generate rust-dependency-licenses.txt unless
  --skip-rust-license-report is passed.
  Bundling dylibs rewrites Mach-O load commands, so the bundle must be re-signed
  before Finder/Dock launch on macOS.
USAGE
}

die() {
  echo "error: $*" >&2
  exit 1
}

need_command() {
  command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
}

repo_root() {
  local script_dir
  script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
  cd "${script_dir}/.." && pwd
}

cargo_version() {
  sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1
}

copy_dir() {
  local src="$1"
  local dst="$2"
  [[ -d "${src}" ]] || die "missing directory: ${src}"
  mkdir -p "${dst}"
  rsync -a --delete \
    --exclude '.git' \
    --exclude '.DS_Store' \
    "${src}/" "${dst}/"
}

copy_file() {
  local src="$1"
  local dst="$2"
  [[ -f "${src}" ]] || die "missing file: ${src}"
  mkdir -p "$(dirname "${dst}")"
  cp -p "${src}" "${dst}"
}

generate_rust_license_report() {
  local output="$1"
  local target_triple="$2"

  need_command cargo-about

  local args=(
    generate
    --workspace
    --locked
    --fail
    --output-file "${output}"
  )
  if [[ -n "${target_triple}" ]]; then
    args+=(--target "${target_triple}")
  fi
  args+=(about.hbs)

  cargo-about "${args[@]}"
}

prune_macos_resource_markers() {
  local resources_dir="$1"
  local marker_root="${resources_dir}/skins/mz-select/customize/advanced"
  [[ -d "${marker_root}" ]] || return 0

  # These empty mz-select marker files are only human-readable descriptions.
  # GitHub artifact zip extraction can change Unicode normalization of their
  # Japanese filenames after signing, which breaks the bundle resource seal.
  find "${marker_root}" -type f -size 0 ! -name '*.*' -delete
}

is_system_dylib() {
  local dep="$1"
  [[ "${dep}" == /usr/lib/* || "${dep}" == /System/Library/* ]]
}

is_rewriteable_dylib_ref() {
  local dep="$1"
  [[ "${dep}" == /* && -f "${dep}" ]] && ! is_system_dylib "${dep}"
}

dylib_deps() {
  local binary="$1"
  otool -L "${binary}" | awk 'NR > 1 { print $1 }'
}

bundle_dylib_dependencies() {
  local executable="$1"
  local frameworks_dir="$2"
  need_command otool
  need_command install_name_tool
  mkdir -p "${frameworks_dir}"

  local queue=("${executable}")
  local processed=""
  local item dep dep_name copied

  while ((${#queue[@]} > 0)); do
    item="${queue[0]}"
    queue=("${queue[@]:1}")
    case "${processed}" in
      *"|${item}|"*) continue ;;
    esac
    processed="${processed}|${item}|"

    while IFS= read -r dep; do
      [[ -n "${dep}" ]] || continue
      is_rewriteable_dylib_ref "${dep}" || continue

      dep_name="$(basename "${dep}")"
      copied="${frameworks_dir}/${dep_name}"
      if [[ ! -f "${copied}" ]]; then
        cp -L "${dep}" "${copied}"
        chmod u+w "${copied}"
        install_name_tool -id "@executable_path/../Frameworks/${dep_name}" "${copied}"
        queue+=("${copied}")
      fi

      install_name_tool -change "${dep}" "@executable_path/../Frameworks/${dep_name}" "${item}"
    done < <(dylib_deps "${item}")
  done
}

app_relative_path() {
  local path="$1" loader_dir="$2" executable_dir="$3"
  case "${path}" in
    @loader_path/*) path="${loader_dir}/${path#@loader_path/}" ;;
    @executable_path/*) path="${executable_dir}/${path#@executable_path/}" ;;
    *) return 1 ;;
  esac
  perl -MCwd=realpath -e 'my $p = realpath($ARGV[0]); exit 1 unless defined $p; print $p' "${path}"
}

macho_rpaths() {
  awk '$1 == "cmd" { cmd = $2 } cmd == "LC_RPATH" && $1 == "path" {
    sub(/^[[:space:]]*path /, ""); sub(/ \(offset [0-9]+\)$/, ""); print
  }'
}

verify_bundled_dylib_dependencies() {
  local item="$1" arch="$2" app_dir="$3" executable="$4"
  local loader_dir="${item%/*}" executable_dir="${executable%/*}"
  local commands main_commands dep rpath candidate resolved rpaths=()
  commands="$(otool -arch "${arch}" -vhl "${item}")"
  if [[ "${commands}" == *' EXECUTE '* ]]; then
    executable_dir="${loader_dir}"
  elif [[ "${item}" != "${executable}" ]]; then
    main_commands="$(otool -arch "${arch}" -l "${executable}")"
    while IFS= read -r rpath; do
      [[ -n "${rpath}" ]] || continue
      candidate="$(app_relative_path "${rpath}" "${executable_dir}" "${executable_dir}")" || \
        die "${executable} (${arch}) has an invalid runpath: ${rpath}"
      rpaths+=("${candidate}")
    done < <(macho_rpaths <<< "${main_commands}")
  fi
  while IFS= read -r rpath; do
    [[ -n "${rpath}" ]] || continue
    candidate="$(app_relative_path "${rpath}" "${loader_dir}" "${executable_dir}")" || \
      die "${item} (${arch}) has an invalid runpath: ${rpath}"
    [[ "${candidate}" == "${app_dir}/"* ]] || die "${item} (${arch}) has an external runpath: ${rpath}"
    rpaths+=("${candidate}")
  done < <(macho_rpaths <<< "${commands}")
  while IFS= read -r dep; do
    [[ -n "${dep}" ]] || continue
    is_system_dylib "${dep}" && continue
    resolved=""
    case "${dep}" in
      @rpath/*)
        for rpath in "${rpaths[@]}"; do
          candidate="$(app_relative_path "@loader_path/${dep#@rpath/}" "${rpath}" "${executable_dir}")" || continue
          if [[ -f "${candidate}" ]]; then
            resolved="${candidate}"
            break
          fi
        done
        ;;
      *) resolved="$(app_relative_path "${dep}" "${loader_dir}" "${executable_dir}")" || true ;;
    esac
    [[ "${resolved}" == "${app_dir}/"* && -f "${resolved}" ]] || \
      die "${item} (${arch}) cannot resolve an in-bundle dependency: ${dep}"
    macho_architectures "${resolved}" "${arch}" >/dev/null
    echo "==> Resolved ${item} (${arch}): ${dep} -> ${resolved#"${app_dir}/"}"
  done < <(awk '$1 == "cmd" { cmd = $2 }
    cmd ~ /^LC_(LOAD|LOAD_WEAK|REEXPORT|LAZY_LOAD|LOAD_UPWARD)_DYLIB$/ && $1 == "name" {
      sub(/^[[:space:]]*name /, ""); sub(/ \(offset [0-9]+\)$/, ""); print
    }' <<< "${commands}")
}

verify_macos_deployment_target() {
  local app_dir="$1" expected_arch="$2" expected="$3" check_dependencies="$4"
  local executable="${app_dir}/Contents/MacOS/bmz-player"
  local item arch archs imports
  [[ -x "${executable}" ]] || die "missing executable: ${executable}"
  macho_architectures "${executable}" "${expected_arch}" >/dev/null
  [[ "$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' "${app_dir}/Contents/Info.plist")" == "${expected}" ]] || \
    die "LSMinimumSystemVersion does not match ${expected}"
  while IFS= read -r -d '' item; do
    file -b "${item}" | grep -q 'Mach-O' || continue
    archs="$(macho_architectures "${item}" "${expected_arch}")" || exit 1
    for arch in ${archs}; do
      verify_macho_minimum "${item}" "${arch}" "${expected}"
      imports="$(nm -arch "${arch}" -um "${item}")"
      if [[ -n "${BMZ_MACOS_SYMBOL_REPORT:-}" ]]; then
        printf '\n%s (%s)\n%s\n' "${item#"${app_dir}/"}" "${arch}" "${imports}" >> "${BMZ_MACOS_SYMBOL_REPORT}"
      fi
      if grep -E '_(AVCaptureDeviceTypeContinuityCamera|AudioHardware(Create|Destroy)ProcessTap|SecTrustEvaluateWithError)( |$)' <<< "${imports}"; then
        die "${item} (${arch}) imports an unsupported newer macOS API"
      fi
      if [[ "${check_dependencies}" == 1 ]]; then
        verify_bundled_dylib_dependencies "${item}" "${arch}" "${app_dir}" "${executable}"
      fi
    done
  done < <(find "${app_dir}/Contents" -type f -print0)
}

write_info_plist() {
  local plist="$1"
  local executable="$2"
  local icon_file="$3"
  local app_name="$4"
  local bundle_id="$5"
  local version="$6"
  local minimum_system_version="$7"

  cat > "${plist}" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>${app_name}</string>
  <key>CFBundleExecutable</key>
  <string>${executable}</string>
  <key>CFBundleIconFile</key>
  <string>${icon_file}</string>
  <key>CFBundleIdentifier</key>
  <string>${bundle_id}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${app_name}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${version}</string>
  <key>CFBundleVersion</key>
  <string>${version}</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.games</string>
  <key>LSMinimumSystemVersion</key>
  <string>${minimum_system_version}</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
</dict>
</plist>
EOF
}

sign_bundle() {
  local app_dir="$1"
  local identity="$2"

  need_command codesign
  need_command file

  local codesign_args=(--force --timestamp=none --sign "${identity}")
  if [[ "${identity}" != "-" ]]; then
    codesign_args=(--force --options runtime --timestamp --sign "${identity}")
  fi

  if [[ -d "${app_dir}/Contents/Frameworks" ]]; then
    while IFS= read -r -d '' file_path; do
      if file "${file_path}" | grep -q 'Mach-O'; then
        codesign "${codesign_args[@]}" --preserve-metadata=entitlements "${file_path}"
      fi
    done < <(find "${app_dir}/Contents/Frameworks" -type f -print0)
    # Sparkle contains signed XPC services and an installer app. Seal nested bundles inside out.
    while IFS= read -r -d '' nested_bundle; do
      codesign "${codesign_args[@]}" --preserve-metadata=entitlements "${nested_bundle}"
    done < <(find "${app_dir}/Contents/Frameworks" -depth -type d \( -name '*.xpc' -o -name '*.app' -o -name '*.framework' \) -print0)
  fi

  codesign "${codesign_args[@]}" "${app_dir}"
  codesign --verify --deep --strict --verbose=4 "${app_dir}"
}

main() {
  if [[ "${1:-}" == --verify-app ]]; then
    [[ $# == 4 ]] || die "--verify-app requires APP MACH_ARCH MINIMUM_VERSION"
    [[ "$3" == arm64 || "$3" == x86_64 ]] || die "unsupported Mach-O architecture: $3"
    local verify_app_dir
    verify_app_dir="$(cd "$2" && pwd -P)"
    verify_macos_deployment_target "${verify_app_dir}" "$3" "$4" 1
    return
  fi

  local root
  root="$(repo_root)"
  cd "${root}"

  need_command cargo
  need_command rsync
  need_command plutil

  local profile="release"
  local skip_build=0
  local target_triple=""
  local out_dir="${BMZ_MACOS_OUT_DIR:-${root}/dist/macos}"
  local app_name="${BMZ_MACOS_APP_NAME:-BMZ Player}"
  local bundle_id="${BMZ_MACOS_BUNDLE_ID:-net.hyrorre.bmz-player}"
  local minimum_system_version="${BMZ_MACOS_DEPLOYMENT_TARGET:-}"
  local bundle_dylibs="${BMZ_BUNDLE_DYLIBS:-0}"
  local sign_identity="${BMZ_CODESIGN_IDENTITY:-}"
  local smoke="${BMZ_PACKAGE_SMOKE:-0}"
  local skip_rust_license_report="${BMZ_SKIP_RUST_LICENSE_REPORT:-0}"

  while (($# > 0)); do
    case "$1" in
      --debug)
        profile="debug"
        ;;
      --release)
        profile="release"
        ;;
      --target)
        shift
        [[ $# -gt 0 ]] || die "--target requires a value"
        target_triple="$1"
        ;;
      --skip-build)
        skip_build=1
        ;;
      --out-dir)
        shift
        [[ $# -gt 0 ]] || die "--out-dir requires a value"
        out_dir="$1"
        ;;
      --app-name)
        shift
        [[ $# -gt 0 ]] || die "--app-name requires a value"
        app_name="$1"
        ;;
      --bundle-id)
        shift
        [[ $# -gt 0 ]] || die "--bundle-id requires a value"
        bundle_id="$1"
        ;;
      --minimum-system-version)
        shift
        [[ $# -gt 0 ]] || die "--minimum-system-version requires a value"
        minimum_system_version="$1"
        ;;
      --bundle-dylibs)
        bundle_dylibs=1
        ;;
      --skip-rust-license-report)
        skip_rust_license_report=1
        ;;
      --sign)
        shift
        [[ $# -gt 0 ]] || die "--sign requires a value"
        sign_identity="$1"
        ;;
      --ad-hoc-sign)
        sign_identity="-"
        ;;
      --smoke)
        smoke=1
        ;;
      -h|--help)
        usage
        exit 0
        ;;
      *)
        die "unknown option: $1"
        ;;
    esac
    shift
  done

  local macho_arch
  case "${target_triple}" in
    aarch64-apple-darwin) macho_arch=arm64 ;;
    x86_64-apple-darwin) macho_arch=x86_64 ;;
    "") macho_arch="$(uname -m)" ;;
    *) die "unsupported macOS target: ${target_triple}" ;;
  esac
  if [[ -z "${minimum_system_version}" ]]; then
    if [[ "${macho_arch}" == arm64 ]]; then
      minimum_system_version="11.0"
    else
      minimum_system_version="10.13"
    fi
  fi
  [[ "${minimum_system_version}" =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]] || \
    die "invalid minimum system version: ${minimum_system_version}"
  if [[ "${macho_arch}" == arm64 ]] && \
    ! version_lte "11.0" "${minimum_system_version}"; then
    die "Apple Silicon requires a minimum system version of 11.0 or newer"
  fi
  export MACOSX_DEPLOYMENT_TARGET="${minimum_system_version}"

  if [[ "${bundle_dylibs}" == "1" && -z "${sign_identity}" ]]; then
    sign_identity="-"
    echo "==> --bundle-dylibs rewrites Mach-O signatures; enabling ad-hoc signing"
  fi

  local cargo_args=(-p bmz-player)
  if [[ "${profile}" == "release" ]]; then
    cargo_args+=(--release)
  fi
  if [[ -n "${target_triple}" ]]; then
    cargo_args+=(--target "${target_triple}")
  fi

  if [[ "${skip_build}" -eq 0 ]]; then
    echo "==> Building bmz-player (${profile})"
    cargo build "${cargo_args[@]}"
  fi

  local target_base="${root}/target"
  if [[ -n "${target_triple}" ]]; then
    target_base="${target_base}/${target_triple}"
  fi
  local binary="${target_base}/${profile}/bmz-player"
  [[ -x "${binary}" ]] || die "missing executable: ${binary}"

  local version
  version="$(cargo_version)"
  [[ -n "${version}" ]] || die "failed to read workspace version"
  [[ -f "${root}/data/skins/default/select.json" ]] || die "missing bundled default skin"
  [[ -f "${root}/data/skins/Rmz-skin/play7main.luaskin" ]] || \
    die "missing Rmz-skin contents; run: git submodule update --init --recursive data/skins/Rmz-skin"
  [[ -f "${root}/data/skins/mz-select/music_select.luaskin" ]] || \
    die "missing mz-select contents; run: git submodule update --init --recursive data/skins/mz-select"
  [[ -f "${root}/data/skins/Luxez-Flat/music_select.luaskin" ]] || \
    die "missing Luxez-Flat contents; run: git submodule update --init --recursive data/skins/Luxez-Flat"
  [[ -f "${root}/data/songs/sample-playable/sample-playable.bms" ]] || \
    die "missing bundled sample song"
  [[ -f "${root}/data/fonts/noto-cjk/NotoSansCJK-Regular.ttc" ]] || \
    die "missing bundled Noto Sans CJK font"
  [[ -f "${root}/data/fonts/noto-cjk/LICENSE" ]] || die "missing bundled Noto Sans CJK license"
  [[ -f "${root}/assets/app-icon/bmz-player.icns" ]] || die "missing macOS app icon"

  local app_dir="${out_dir}/${app_name}.app"
  local contents_dir="${app_dir}/Contents"
  local macos_dir="${contents_dir}/MacOS"
  local resources_dir="${contents_dir}/Resources"
  local frameworks_dir="${contents_dir}/Frameworks"

  echo "==> Creating ${app_dir}"
  rm -rf "${app_dir}"
  mkdir -p "${macos_dir}" "${resources_dir}/skins" "${resources_dir}/songs" "${resources_dir}/fonts/noto-cjk" "${resources_dir}/licenses"

  copy_file "${binary}" "${macos_dir}/bmz-player"
  chmod 755 "${macos_dir}/bmz-player"

  copy_dir "${root}/data/skins/default" "${resources_dir}/skins/default"
  copy_dir "${root}/data/skins/Rmz-skin" "${resources_dir}/skins/Rmz-skin"
  copy_dir "${root}/data/skins/mz-select" "${resources_dir}/skins/mz-select"
  copy_dir "${root}/data/skins/Luxez-Flat" "${resources_dir}/skins/Luxez-Flat"
  cp "${root}/docs/skins-README.txt" "${resources_dir}/skins/README.txt"
  copy_dir "${root}/data/songs/sample-playable" "${resources_dir}/songs/sample-playable"
  copy_file "${root}/data/fonts/noto-cjk/NotoSansCJK-Regular.ttc" "${resources_dir}/fonts/noto-cjk/NotoSansCJK-Regular.ttc"
  copy_file "${root}/LICENSE" "${resources_dir}/licenses/BMZ-GPL-3.0-only.txt"
  copy_file "${root}/docs/licenses.md" "${resources_dir}/licenses/license-notes.md"
  copy_file "${root}/THIRD-PARTY-NOTICES.txt" "${resources_dir}/licenses/third-party-notices.txt"
  copy_file "${root}/data/fonts/noto-cjk/LICENSE" "${resources_dir}/licenses/NotoSansCJK-OFL-1.1.txt"
  if [[ "${skip_rust_license_report}" == "1" ]]; then
    echo "==> Skipping Rust dependency license report"
  else
    echo "==> Generating Rust dependency license report"
    generate_rust_license_report \
      "${resources_dir}/licenses/rust-dependency-licenses.txt" \
      "${target_triple}"
  fi
  copy_file "${root}/assets/app-icon/bmz-player.icns" "${resources_dir}/bmz-player.icns"
  copy_file "${root}/assets/PrivacyInfo.xcprivacy" "${resources_dir}/PrivacyInfo.xcprivacy"
  if [[ -n "${BMZ_SPARKLE_DIR:-}" ]]; then
    [[ -d "${BMZ_SPARKLE_DIR}/Sparkle.framework" ]] || die "Sparkle.framework missing"
    mkdir -p "${frameworks_dir}"
    ditto "${BMZ_SPARKLE_DIR}/Sparkle.framework" "${frameworks_dir}/Sparkle.framework"
    copy_file "${BMZ_SPARKLE_DIR}/LICENSE" "${resources_dir}/licenses/Sparkle-LICENSE.txt"
    cat "${BMZ_SPARKLE_DIR}/LICENSE" >> "${resources_dir}/licenses/third-party-notices.txt"
    # Each BMZ artifact has one architecture; also validate that architecture's OS floor.
    while IFS= read -r -d '' sparkle_binary; do
      if file "${sparkle_binary}" | grep -q 'Mach-O universal'; then
        lipo "${sparkle_binary}" -thin "${macho_arch}" -output "${sparkle_binary}.thin"
        mv "${sparkle_binary}.thin" "${sparkle_binary}"
      fi
    done < <(find "${frameworks_dir}/Sparkle.framework" -type f -print0)
  fi
  prune_macos_resource_markers "${resources_dir}"

  write_info_plist \
    "${contents_dir}/Info.plist" \
    "bmz-player" \
    "bmz-player.icns" \
    "${app_name}" \
    "${bundle_id}" \
    "${version}" \
    "${minimum_system_version}"
  printf 'APPL????' > "${contents_dir}/PkgInfo"
  if [[ -n "${BMZ_SPARKLE_DIR:-}" ]]; then
    [[ "${BMZ_SPARKLE_PUBLIC_KEY:-}" =~ ^[A-Za-z0-9+/]{43}=$ ]] || die "BMZ_SPARKLE_PUBLIC_KEY is required"
    local feed_arch=x64
    [[ "${macho_arch}" == arm64 ]] && feed_arch=arm64
    local bundle_version
    bundle_version="$(python3 "${root}/scripts/generate-sparkle-appcast.py" --version "${version}" --bundle-version-only)"
    plutil -replace CFBundleVersion -string "${bundle_version}" "${contents_dir}/Info.plist"
    plutil -insert SUPublicEDKey -string "${BMZ_SPARKLE_PUBLIC_KEY}" "${contents_dir}/Info.plist"
    plutil -insert SUFeedURL -string "https://github.com/hyrorre/bmz-player/releases/download/update-feed/appcast-stable-${feed_arch}.xml" "${contents_dir}/Info.plist"
    plutil -insert BMZPrereleaseFeedURL -string "https://github.com/hyrorre/bmz-player/releases/download/update-feed/appcast-prerelease-${feed_arch}.xml" "${contents_dir}/Info.plist"
    plutil -insert SUEnableAutomaticChecks -bool false "${contents_dir}/Info.plist"
    plutil -insert SUAutomaticallyUpdate -bool false "${contents_dir}/Info.plist"
    plutil -insert SUEnableSystemProfiling -bool false "${contents_dir}/Info.plist"
    plutil -insert SUVerifyUpdateBeforeExtraction -bool true "${contents_dir}/Info.plist"
  fi
  plutil -lint "${contents_dir}/Info.plist" >/dev/null

  if [[ "${bundle_dylibs}" == "1" ]]; then
    echo "==> Bundling non-system dylib dependencies"
    bundle_dylib_dependencies "${macos_dir}/bmz-player" "${frameworks_dir}"
  fi

  echo "==> Verifying macOS ${minimum_system_version} deployment target"
  verify_macos_deployment_target "$(cd "${app_dir}" && pwd -P)" \
    "${macho_arch}" "${minimum_system_version}" "${bundle_dylibs}"

  if [[ -n "${sign_identity}" ]]; then
    echo "==> Signing bundle (${sign_identity})"
    sign_bundle "${app_dir}" "${sign_identity}"
  fi

  if [[ "${smoke}" == "1" ]]; then
    echo "==> Running packaged smoke test"
    local smoke_data
    smoke_data="$(mktemp -d "${TMPDIR:-/tmp}/bmz-player-app-smoke.XXXXXX")"
    BMZ_DATA_DIR="${smoke_data}/data" "${macos_dir}/bmz-player" \
      --boot-play-sample \
      --smoke-exit-after-frames 3
  fi

  echo "==> Done"
  echo "${app_dir}"
}

main "$@"
