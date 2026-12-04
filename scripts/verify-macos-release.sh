#!/usr/bin/env bash
set -euo pipefail

archive="${1:?missing app ZIP}"
arch="${2:?missing Mach-O architecture}"
minimum="${3:?missing minimum macOS version}"
diagnostics="${4:?missing diagnostics directory}"
run_play="${5:?missing Play smoke flag}"
scripts_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work_dir="$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/bmz-macos-release.XXXXXX")"
trap 'rm -rf -- "${work_dir}"' EXIT

mkdir -p "${diagnostics}"
diagnostics="$(cd "${diagnostics}" && pwd)"
shasum -a 256 "${archive}"
ditto -x -k "${archive}" "${work_dir}"
cd "${work_dir}"
app="${work_dir}/BMZ Player.app"
codesign --verify --deep --strict --verbose=4 "${app}"
test -f "${app}/Contents/Frameworks/Sparkle.framework/Sparkle"
test -f "${app}/Contents/Resources/songs/sample-playable/sample-playable.bms"
printf 'Sparkle bundled at %s\n' "${app}/Contents/Frameworks/Sparkle.framework"
BMZ_MACOS_SYMBOL_REPORT="${diagnostics}/imports.txt" \
  bash "${scripts_dir}/package-macos-app.sh" --verify-app "${app}" "${arch}" "${minimum}"

python3 - "${app}/Contents/MacOS/bmz-player" "${diagnostics}" "${run_play}" <<'PY'
import os
from pathlib import Path
import subprocess
import sys

exe, diagnostics, run_play = sys.argv[1:]
env = {key: os.environ[key] for key in ("HOME", "USER", "LOGNAME", "LANG") if key in os.environ}
env.update(PATH="/usr/bin:/bin", BMZ_DATA_DIR=str(Path.cwd() / "data"), RUST_LOG="info", RUST_BACKTRACE="1")


def launch(name, args):
    log = Path(diagnostics) / f"{name}.log"
    with log.open("w") as output:
        try:
            code = subprocess.run([exe, *args], env=env, stdout=output, stderr=subprocess.STDOUT,
                                  timeout=120, check=False).returncode
        except subprocess.TimeoutExpired:
            code = 124
    contents = log.read_text(errors="replace")
    print(contents, end="")
    print(f"{name} exit code: {code}", flush=True)
    if code:
        sys.exit(code if code > 0 else 128 - code)
    return contents


launch("help", ["--help"])
if run_play == "true":
    play = launch("play", ["--boot-play-sample", "--autoplay-on-start", "--smoke-exit-after-play-frames", "3"])
    if "smoke play frame count reached" not in play:
        sys.exit("Play scene did not confirm three rendered frames")
PY
