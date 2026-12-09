"""Build identity and content inventories shared by the two Linux archives."""

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys


def sha256(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def inventory(root, exclude=()):
    result = {}
    for path in sorted(root.rglob("*")):
        name = path.relative_to(root).as_posix()
        if name in exclude:
            continue
        if path.is_symlink():
            result[name] = {"symlink": os.readlink(path)}
        elif path.is_dir():
            continue
        else:
            result[name] = {"sha256": sha256(path), "size": path.stat().st_size,
                            "executable": bool(path.stat().st_mode & 0o111)}
    return result


def check_inventory(root, expected, exact=True):
    actual = inventory(root, ("build-manifest.json",))
    for name, entry in expected.items():
        if actual.get(name) != entry:
            raise ValueError(f"Content mismatch: {root / name}")
    if exact and actual.keys() != expected.keys():
        raise ValueError(f"Unexpected files in {root}: {actual.keys() - expected.keys()}")


def check_snapshot(root, snapshot):
    check_inventory(root, {k: v for k, v in snapshot.items()
                           if k != ".cargo/config.toml"}, exact=False)
    if ".cargo/config.toml" in snapshot:
        original = snapshot[".cargo/config.toml"]
        content = (root / ".cargo/config.toml").read_bytes()[:original["size"]]
        if hashlib.sha256(content).hexdigest() != original["sha256"]:
            raise ValueError("Original Cargo configuration was not preserved")


def version(root):
    section = (root / "Cargo.toml").read_text().split("[workspace.package]", 1)[1].split("[", 1)[0]
    return re.search(r'^version\s*=\s*"([^"]+)"', section, re.M)[1]


def command(*args):
    return subprocess.check_output(args, text=True).strip()


def create(runtime, source):
    snapshot = json.loads((source / "BUILD-SNAPSHOT.json").read_text())
    # The only committed file allowed to change is Cargo config, which gains
    # vendor replacement tables. Its original content remains in the snapshot.
    check_snapshot(source, snapshot)
    ffmpeg = (source / "ffmpeg/configure.txt").read_text()
    manifest = {
        "schema": 2, "version": version(source),
        "glibc_baseline": "2.28",
        "commit": (source / "BUILD-COMMIT").read_text().strip(),
        "submodules": [dict(commit=line.split()[0], path=line.split()[1])
                       for line in (source / "BUILD-SUBMODULES").read_text().splitlines()],
        "target": "x86_64-unknown-linux-gnu", "default_features": False,
        # The in-app updater refuses a package that needs a newer protocol
        # (crates/bmz-updater/src/linux_tar.rs). Raise it when the layout or
        # the way an update must be applied changes incompatibly.
        "min_updater_protocol": 1,
        "update_public_key": os.environ.get("BMZ_UPDATE_PUBLIC_KEY") or None,
        "features": ["pulseaudio", "pipewire", "linux-evdev"],
        "build_command": "cargo build --locked --release -p bmz-player -p bmz-updater --no-default-features --features bmz-player/pulseaudio,bmz-player/pipewire,bmz-player/linux-evdev",
        "rebuild_command": "cargo build --offline --locked --release -p bmz-player -p bmz-updater --no-default-features --features bmz-player/pulseaudio,bmz-player/pipewire,bmz-player/linux-evdev",
        "pipewire_client": (source / "pipewire/configure.txt").read_text(),
        "cargo_lock_sha256": sha256(source / "Cargo.lock"),
        "toolchain": {tool: command(*args) for tool, args in {
            "rust": ["rustc", "-Vv"], "cargo": ["cargo", "-V"],
            "cc": ["cc", "--version"], "cxx": ["c++", "--version"],
            "glibc": ["ldd", "--version"], "python": ["python3", "--version"],
            "meson": ["meson", "--version"], "ninja": ["ninja", "--version"],
            "nasm": ["nasm", "-v"], "clang": ["clang", "--version"]}.items()},
        "os_release": Path("/etc/os-release").read_text(),
        "build_image": os.environ["BMZ_BUILD_IMAGE_ID"],
        "ffmpeg": {"version": re.search(r"ffmpeg-([0-9.]+)\.tar", ffmpeg)[1],
                   "url": ffmpeg.splitlines()[0].split("=", 1)[1],
                   "sha256": ffmpeg.splitlines()[1].split("=", 1)[1],
                   "configure": ffmpeg.splitlines()[2]},
        "rpm": json.loads((runtime / "resources/licenses/rpm/packages.json").read_text()),
        "custom_libraries": json.loads((runtime / "resources/licenses/rpm/custom-libraries.json").read_text()),
        "srpms": json.loads((source / "srpms.json").read_text()),
        "snapshot": snapshot,
        "files": {"runtime": inventory(runtime), "sources": inventory(source)},
    }
    encoded = json.dumps(manifest, indent=2, sort_keys=True) + "\n"
    for root in (runtime, source):
        (root / "build-manifest.json").write_text(encoded)


def check_pair(runtime, source):
    manifest = json.loads((source / "build-manifest.json").read_text())
    if (runtime / "build-manifest.json").read_bytes() != (source / "build-manifest.json").read_bytes():
        raise ValueError("Runtime/source manifests do not match")
    if manifest["schema"] != 2 or manifest["glibc_baseline"] != "2.28" or not re.fullmatch(r"[0-9a-f]{40}", manifest["commit"]):
        raise ValueError("Invalid build identity")
    for kind, root in (("runtime", runtime), ("sources", source)):
        check_inventory(root, manifest["files"][kind])
    if version(source) != manifest["version"] or sha256(source / "Cargo.lock") != manifest["cargo_lock_sha256"]:
        raise ValueError("Cargo version/lockfile mismatch")
    check_snapshot(source, manifest["snapshot"])
    if (source / "BUILD-COMMIT").read_text().strip() != manifest["commit"]:
        raise ValueError("Source commit mismatch")
    ffmpeg = manifest["ffmpeg"]
    if sha256(source / "ffmpeg" / f"ffmpeg-{ffmpeg['version']}.tar.xz") != ffmpeg["sha256"]:
        raise ValueError("FFmpeg source mismatch")
    if (source / "ffmpeg/configure.txt").read_bytes() != (runtime / "resources/licenses/ffmpeg-build.txt").read_bytes():
        raise ValueError("FFmpeg configuration mismatch")
    if (source / "ffmpeg/configure.txt").read_text().splitlines()[2] != ffmpeg["configure"]:
        raise ValueError("FFmpeg manifest configuration mismatch")
    pipewire = manifest["pipewire_client"]
    if (source / "pipewire/configure.txt").read_text() != pipewire or (runtime / "resources/licenses/pipewire-build.txt").read_text() != pipewire:
        raise ValueError("PipeWire configuration mismatch")
    pipewire_version = re.search(r"pipewire_([0-9.]+)\.orig", pipewire)[1]
    pipewire_sha = pipewire.splitlines()[1].split("=", 1)[1]
    if sha256(source / "pipewire" / f"pipewire-{pipewire_version}.tar.bz2") != pipewire_sha:
        raise ValueError("PipeWire source mismatch")
    if json.loads((runtime / "resources/licenses/rpm/packages.json").read_text()) != manifest["rpm"]:
        raise ValueError("RPM manifest mismatch")
    if json.loads((runtime / "resources/licenses/rpm/custom-libraries.json").read_text()) != manifest["custom_libraries"]:
        raise ValueError("Custom library source mapping mismatch")
    for name, origin in manifest["custom_libraries"].items():
        if name not in manifest["files"]["runtime"] or origin not in ("ffmpeg", "pipewire"):
            raise ValueError("Invalid custom library source mapping")
    if json.loads((source / "srpms.json").read_text()) != manifest["srpms"]:
        raise ValueError("SRPM manifest mismatch")
    expected = {p["rpm"]["sourcerpm"] for p in manifest["rpm"]}
    records = manifest["srpms"]
    if len(records) != len(expected) or {p["filename"] for p in records} != expected:
        raise ValueError("Missing/duplicate SRPM mapping")
    if {p.name for p in (source / "srpms").glob("*")} != expected:
        raise ValueError("Unexpected/missing SRPM files")
    for record in records:
        if Path(record["filename"]).name != record["filename"]:
            raise ValueError("Unsafe SRPM filename")
        if sha256(source / "srpms" / record["filename"]) != record["sha256"]:
            raise ValueError("SRPM checksum mismatch")
    return manifest


if __name__ == "__main__":
    if sys.argv[1] == "snapshot":
        root = Path(sys.argv[2])
        (root / "BUILD-SNAPSHOT.json").write_text(json.dumps(inventory(root), sort_keys=True) + "\n")
    elif sys.argv[1] == "create":
        create(Path(sys.argv[2]), Path(sys.argv[3]))
    else:
        raise SystemExit("Usage: manifest.py snapshot SOURCE | create RUNTIME SOURCE")
