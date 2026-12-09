#!/usr/bin/env bash
set -euo pipefail
if [[ -f /run/proxy-ca.pem ]]; then
  printf '\nsslcacert=/run/proxy-ca.pem\n' >> /etc/dnf/dnf.conf
fi
cp -a /source/. /work/
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}
# Keep test linking and temporary artifacts within the hosted runner's budget.
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
cargo fmt --check
cargo check --workspace --locked --features bmz-player/pipewire,bmz-player/linux-evdev
cargo clippy --workspace --all-targets --locked --features bmz-player/pipewire,bmz-player/linux-evdev -- -D warnings
# Existing UI tests expect Japanese defaults; permission tests need a non-root
# process. Keep Cargo/toolchain access as root and run the test binaries as nobody.
LANG=ja_JP.UTF-8 CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER='runuser -u nobody --' \
  cargo test --workspace --locked --features bmz-player/pipewire,bmz-player/linux-evdev --no-fail-fast
cargo clean --profile dev
cargo build --locked --release -p bmz-player -p bmz-updater --no-default-features --features bmz-player/pulseaudio,bmz-player/pipewire,bmz-player/linux-evdev
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([^"]*\)"/\1/p' Cargo.toml)
name="bmz-player-v${version}-linux-x64"
package="/tmp/$name"
sources="/tmp/$name-sources"
mkdir -p "$package/bin" "$package/lib" "$package/resources/licenses" "$sources/ffmpeg"
mkdir -p "$package/lib/pipewire-0.3" "$package/lib/spa-0.2" "$package/resources/pipewire" "$sources/pipewire"
cp -a /opt/pipewire/lib/libpipewire-0.3.so* "$package/lib/"
for module in rt protocol-native client-node adapter metadata; do
  cp "/opt/pipewire/lib/pipewire-0.3/libpipewire-module-${module}.so" "$package/lib/pipewire-0.3/"
done
cp -a /opt/pipewire/lib/spa-0.2/support /opt/pipewire/lib/spa-0.2/audioconvert "$package/lib/spa-0.2/"
cp installer/linux-tar/pipewire-client.conf "$package/resources/pipewire/client.conf"
cp /opt/pipewire-source/pipewire-*.tar.bz2 /opt/pipewire-source/configure.txt "$sources/pipewire/"
cp /opt/pipewire-source/LICENSE "$package/resources/licenses/PipeWire-MIT.txt"
cp /opt/pipewire-source/configure.txt "$package/resources/licenses/pipewire-build.txt"
install -m755 target/release/bmz-player target/release/bmz-updater "$package/bin/"
install -m755 installer/linux-tar/bmz-player "$package/"
cp -a /source/data/skins /source/data/fonts /source/data/songs "$package/resources/"
cp LICENSE "$package/resources/licenses/BMZ-GPL-3.0-only.txt"
cp THIRD-PARTY-NOTICES.txt "$package/resources/licenses/third-party-notices.txt"
cp docs/licenses.md "$package/resources/licenses/license-notes.md"
cp data/fonts/noto-cjk/LICENSE "$package/resources/licenses/NotoSansCJK-OFL-1.1.txt"
cp docs/linux-tar.md "$package/README.md"
printf '\nCorresponding source: %s-sources.tar.gz\nCompare build-manifest.json in both archives for version and full commit.\n' "$name" >> "$package/README.md"
cargo-about generate --workspace --locked --fail --target x86_64-unknown-linux-gnu \
  --features bmz-player/pipewire,bmz-player/linux-evdev \
  --output-file "$package/resources/licenses/rust-dependency-licenses.txt" about.hbs
rust_docs="$(rustc --print sysroot)/share/doc/rust"
mkdir "$package/resources/licenses/rust-runtime"
cp -a "$rust_docs/COPYRIGHT-library.html" "$rust_docs/licenses" \
  "$package/resources/licenses/rust-runtime/"
python3 installer/linux-tar/bundle-libraries.py "$package" "$sources"
cp /opt/ffmpeg-source/*.tar.xz /opt/ffmpeg-source/configure.txt "$sources/ffmpeg/"
cp /opt/ffmpeg-source/configure.txt "$package/resources/licenses/ffmpeg-build.txt"
cp /opt/ffmpeg-source/COPYING* /opt/ffmpeg-source/LICENSE.md "$package/resources/licenses/"
{
  cat BUILD-COMMIT BUILD-SUBMODULES
  rustc -Vv
  cargo -V
  cc --version
  python3 --version
  meson --version
  ninja --version
  nasm -v
  clang --version
  ldd --version
  rpm -qa --qf '%{NAME}-%{EPOCHNUM}:%{VERSION}-%{RELEASE}.%{ARCH}\n' | sort
  printf '\nBuild command: cargo build --locked --release -p bmz-player -p bmz-updater --no-default-features --features bmz-player/pulseaudio,bmz-player/pipewire,bmz-player/linux-evdev\n'
  printf '\nFFmpeg source SHA256:\n'
  sha256sum /opt/ffmpeg-source/*.tar.xz
} > "$package/resources/licenses/build.txt"
# Ship the actual application source and Cargo dependencies, including build scripts.
# This avoids an expiring external source offer for an Actions artifact.
cp -a /source/. "$sources/"
cp installer/linux-tar/SOURCE-README.md "$sources/BUILDING.md"
mkdir -p "$sources/.cargo"
(
  cd "$sources"
  cargo vendor --locked vendor > /tmp/vendor-config.toml
  # Preserve existing Cargo settings; duplicate source tables must fail rather
  # than silently replacing the original registry/build configuration.
  printf '\n' >> .cargo/config.toml
  cat /tmp/vendor-config.toml >> .cargo/config.toml
  cargo metadata --offline --locked --format-version 1 > /dev/null
)
python3 installer/linux-tar/manifest.py create "$package" "$sources"
for directory in "$package" "$sources"; do
  tar -cf - -C /tmp "$(basename "$directory")" | gzip -9 > "/output/$(basename "$directory").tar.gz"
done
