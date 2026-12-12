"""End-to-end test of the Linux tar.gz in-app update, through the GUI.

Builds the checkout as the installed version and a copy with the next patch version as the
release, both with a test signing key. A local server stands in for GitHub with a signed
release.json; debug builds send their update requests there (BMZ_TEST_UPDATE_SERVER) and
write where the update dialog's buttons are (BMZ_TEST_UI_BUTTONS). The test clicks them with
xdotool in Xvfb, like a player would:

1. "Update", then "Update and restart" in the old version. BMZ Player closes, the helper
   replaces the files and starts the new version, which shows that it was updated. The data
   directory and a file the user added under resources/ stay as they were.
2. The same with a release whose new binary cannot start. The helper restores the old
   version and starts it, and it shows that the update was not applied. This one runs in
   Japanese.

In both, the progress window is up while the helper works (each step is slowed down by
BMZ_UPDATE_TEST_STEP_DELAY_MS so that it can be seen) and closes once the restarted player is
up. Screenshots are saved in WORK_DIR/screens.

Needs Linux, Xvfb, xdotool, ImageMagick `import`, Mesa's lavapipe Vulkan driver, Node.js
and the build dependencies of BMZ Player. Builds share CARGO_TARGET_DIR (default: target/).

    python3 scripts/e2e-linux-tar-update.py [WORK_DIR]

WORK_DIR must be new or empty. Run it again on a WORK_DIR of an earlier run to reuse its builds.
"""

import hashlib
import http.server
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import threading
import time

REPO = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(REPO / "installer/linux-tar"))
from manifest import inventory  # noqa: E402

TIMEOUT = 300
# Slows each step of the helper down, so that the progress window stays up for a few seconds.
STEP_DELAY_MS = 400


def log(message):
    print(f"[e2e] {message}", flush=True)


def run(*args, **kwargs):
    log(" ".join(map(str, args)))
    return subprocess.run(args, check=True, text=True, **kwargs)


def workspace_version(root):
    section = (root / "Cargo.toml").read_text().split("[workspace.package]", 1)[1].split("\n[", 1)[0]
    return re.search(r'^version\s*=\s*"([^"]+)"', section, re.M)[1]


def next_patch(version):
    major, minor, patch = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)", version).groups()
    return f"{major}.{minor}.{int(patch) + 1}"


def signing_key():
    script = """
const { generateKeyPairSync } = require('node:crypto')
const { privateKey, publicKey } = generateKeyPairSync('ed25519')
console.log(JSON.stringify({
  private: privateKey.export({ type: 'pkcs8', format: 'pem' }),
  public: publicKey.export({ type: 'spki', format: 'der' }).subarray(-32).toString('base64'),
}))
"""
    return json.loads(run("node", "-e", script, capture_output=True).stdout)


def copy_source(destination, version):
    """The checkout, tracked and untracked files, with the workspace version set to `version`."""
    files = run("git", "ls-files", "-z", "-co", "--exclude-standard", cwd=REPO,
                capture_output=True).stdout.split("\0")
    for name in filter(None, files):
        source = REPO / name
        if source.is_symlink() or source.is_file():
            target = destination / name
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, target, follow_symlinks=False)
    old = workspace_version(REPO)
    cargo = destination / "Cargo.toml"
    head, rest = cargo.read_text().split("[workspace.package]", 1)
    cargo.write_text(head + "[workspace.package]" + rest.replace(f'version = "{old}"', f'version = "{version}"', 1))
    lock = destination / "Cargo.lock"
    blocks = lock.read_text().split("\n[[package]]\n")
    # Workspace members are the packages without a source.
    blocks = [block if "\nsource = " in block else block.replace(f'\nversion = "{old}"\n', f'\nversion = "{version}"\n')
              for block in blocks]
    lock.write_text("\n[[package]]\n".join(blocks))


def build(source, key, output):
    env = dict(os.environ, BMZ_UPDATE_PUBLIC_KEY=key)
    env.setdefault("CARGO_TARGET_DIR", str(REPO / "target"))
    run("cargo", "build", "--locked", "-p", "bmz-player", "-p", "bmz-updater", cwd=source, env=env)
    output.mkdir(parents=True)
    for name in ("bmz-player", "bmz-updater"):
        # The debug info is not needed and would make the release archive large.
        run("objcopy", "--strip-debug", Path(env["CARGO_TARGET_DIR"]) / "debug" / name, output / name)


def normalize_modes(root):
    for path in [root, *root.rglob("*")]:
        if path.is_symlink():
            continue
        if path.is_dir():
            path.chmod(0o755)
        else:
            path.chmod(0o755 if path.stat().st_mode & 0o111 else 0o644)


def make_package(parent, version, binaries, key):
    """A package laid out like the release archive, with a build manifest."""
    root = parent / f"bmz-player-v{version}-linux-x64"
    (root / "bin").mkdir(parents=True)
    shutil.copy2(REPO / "installer/linux-tar/bmz-player", root / "bmz-player")
    for name in ("bmz-player", "bmz-updater"):
        shutil.copy2(binaries / name, root / "bin" / name)
    (root / "lib").mkdir()
    libgcc = re.search(r"libgcc_s\.so\.1 => (\S+)", run("ldd", binaries / "bmz-updater", capture_output=True).stdout)[1]
    shutil.copy2(libgcc, root / "lib/libgcc_s.so.1")
    for name in ("skins/default", "fonts", "songs/sample-playable"):
        shutil.copytree(REPO / "data" / name, root / "resources" / name)
    (root / "README.md").write_text(f"BMZ Player {version} (end-to-end update test)\n")
    normalize_modes(root)
    manifest = {"schema": 2, "version": version, "target": "x86_64-unknown-linux-gnu",
                "min_updater_protocol": 1, "update_public_key": key,
                "files": {"runtime": inventory(root, ("build-manifest.json",))}}
    (root / "build-manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    (root / "build-manifest.json").chmod(0o644)
    return root


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def release(directory, package, key):
    """The release archive and its signed release.json, as the release workflow makes them."""
    version = package.name.removeprefix("bmz-player-v").removesuffix("-linux-x64")
    archive = directory / f"{package.name}.tar.gz"
    with tarfile.open(archive, "w:gz", compresslevel=1) as tar:
        tar.add(package, arcname=package.name)
    builds = [("windows-x64", "windows", "x86_64", "portable-installer"), ("macos-arm64", "macos", "aarch64", "app"),
              ("macos-x64", "macos", "x86_64", "app"), ("linux-x64-flatpak", "linux", "x86_64", "flatpak"),
              ("linux-x64-tar", "linux", "x86_64", "tar")]
    artifacts = [("windows-x64-portable.zip", "windows-x64", "portable"),
                 ("windows-x64-setup.exe", "windows-x64", "installer"),
                 ("macos-arm64.app.zip", "macos-arm64", "app"), ("macos-x64.app.zip", "macos-x64", "app"),
                 ("linux-x64.flatpak", "linux-x64-flatpak", "flatpak"), ("linux-x64.tar.gz", "linux-x64-tar", "tar"),
                 ("linux-x64-sources.tar.gz", "linux-x64-tar", "sources")]
    entries = []
    for suffix, build_id, kind in artifacts:
        name = f"bmz-player-v{version}-{suffix}"
        real = name == archive.name
        entry = dict(name=name, build=build_id, kind=kind,
                     url=f"https://github.com/hyrorre/bmz-player/releases/download/v{version}/{name}",
                     size=archive.stat().st_size if real else 1,
                     sha256=sha256(archive) if real else "0" * 64)
        if build_id == "windows-x64":
            entry["update"] = dict(min_updater_protocol=1, bridge_tag=None)
        entries.append(entry)
    manifest = dict(schema="bmz-release-manifest-v1", client="bmz-player", version=version, git_commit="0" * 40,
                    builds=[dict(id=i, platform=p, arch=a, package_kind=k, client_hash="0" * 64)
                            for i, p, a, k in builds],
                    artifacts=entries)
    unsigned = directory / "release.unsigned.json"
    unsigned.write_text(json.dumps(manifest))
    # Sign with the release workflow's own code.
    script = """
import { readFileSync, writeFileSync } from 'node:fs'
const [module, input, output] = process.argv.slice(1)
const { signRelease } = await import(module)
const manifest = JSON.parse(readFileSync(input, 'utf8'))
const signed = signRelease(manifest, process.env.BMZ_E2E_PRIVATE_KEY, process.env.BMZ_E2E_PUBLIC_KEY)
writeFileSync(output, JSON.stringify(signed, null, 2) + '\\n')
"""
    run("node", "--input-type=module", "-e", script,
        (REPO / "scripts/generate-release-metadata.mjs").as_uri(), unsigned, directory / "release.json",
        env=dict(os.environ, BMZ_E2E_PRIVATE_KEY=key["private"], BMZ_E2E_PUBLIC_KEY=key["public"]))
    unsigned.unlink()
    return version, archive


class FakeGithub(http.server.ThreadingHTTPServer):
    """The GitHub API and release downloads, for the release in `self.directory`."""

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Handler)
        self.directory = None
        self.version = None

    @property
    def url(self):
        return f"http://127.0.0.1:{self.server_address[1]}"


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, format, *args):
        log("server: " + format % args)

    def send(self, body, kind="application/octet-stream"):
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        server = self.server
        version, directory = server.version, server.directory
        tag = f"v{version}"
        if self.path.startswith("/api/repos/hyrorre/bmz-player/releases?"):
            assets = [dict(name=path.name, browser_download_url=f"{server.url}/assets/{path.name}",
                           size=path.stat().st_size, digest=None)
                      for path in sorted(directory.iterdir())]
            body = [dict(tag_name=tag, name=f"BMZ Player {version}",
                         html_url=f"https://github.com/hyrorre/bmz-player/releases/tag/{tag}",
                         body="End-to-end update test", draft=False, prerelease=False,
                         published_at="2026-12-09T00:00:00Z", assets=assets)]
            return self.send(json.dumps(body).encode(), "application/json")
        name = None
        if self.path.startswith("/assets/"):
            name = self.path.removeprefix("/assets/")
        elif self.path.startswith(f"/web/hyrorre/bmz-player/releases/download/{tag}/"):
            name = self.path.rsplit("/", 1)[1]
        if name and "/" not in name and (directory / name).is_file():
            return self.send((directory / name).read_bytes())
        self.send_error(404)


def wait(what, check, timeout=TIMEOUT):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = check()
        if result:
            return result
        time.sleep(0.5)
    raise TimeoutError(f"timed out waiting for {what}")


class Desktop:
    def __init__(self, work):
        self.work = work
        self.screens = work / "screens"
        self.screens.mkdir()
        self.xvfb = subprocess.Popen(["Xvfb", "-displayfd", "1", "-screen", "0", "1280x720x24", "-nolisten", "tcp"],
                                     stdout=subprocess.PIPE, text=True)
        self.display = ":" + self.xvfb.stdout.readline().strip()
        log(f"Xvfb on {self.display}")

    def env(self):
        icds = list(Path("/usr/share/vulkan/icd.d").glob("lvp_icd*.json"))
        return dict(DISPLAY=self.display, VK_ICD_FILENAMES=str(icds[0])) if icds else dict(DISPLAY=self.display)

    def xdotool(self, *args):
        return run("xdotool", *args, env=dict(os.environ, DISPLAY=self.display), capture_output=True).stdout

    def screenshot(self, name):
        subprocess.run(["import", "-display", self.display, "-window", "root", self.screens / f"{name}.png"],
                       check=False)

    def click(self, buttons, name):
        """Clicks the button that the player says is at `buttons/name`."""
        position = wait(f"the {name} button", lambda: (buttons / name).is_file() and (buttons / name).read_text())
        x, y = position.split()
        window = wait("the BMZ Player window", lambda: subprocess.run(
            ["xdotool", "search", "--onlyvisible", "--name", "^bmz-player"], env=dict(os.environ, DISPLAY=self.display),
            capture_output=True, text=True).stdout.split())[0]
        self.screenshot(f"before-{name}")
        self.xdotool("windowfocus", "--sync", window)
        self.xdotool("mousemove", "--window", window, x, y)
        time.sleep(0.5)
        self.xdotool("click", "1")
        log(f"clicked {name} at {x},{y}")

    def close(self):
        self.xvfb.terminate()
        self.xvfb.wait(timeout=10)


class ProgressWindow:
    """Watches for the update progress window and takes a screenshot of it now and then."""

    # "BMZ Player Update" / "BMZ Playerの更新"; the player window is "bmz-player - ...".
    NAME = "^BMZ Player"

    def __init__(self, desktop, name):
        self.desktop = desktop
        self.name = name
        self.shots = 0
        self.stopped = threading.Event()
        self.thread = threading.Thread(target=self.watch, daemon=True)
        self.thread.start()

    def visible(self):
        return subprocess.run(["xdotool", "search", "--onlyvisible", "--name", self.NAME],
                              env=dict(os.environ, DISPLAY=self.desktop.display), capture_output=True,
                              text=True).stdout.split()

    def watch(self):
        last = 0
        while not self.stopped.wait(0.2):
            if self.visible() and time.monotonic() - last >= 1:
                last = time.monotonic()
                self.shots += 1
                self.desktop.screenshot(f"progress-{self.name}-{self.shots:02}")

    def closed(self):
        """Stops watching once the window is gone; says whether it was ever seen."""
        wait("the progress window to close", lambda: not self.visible(), timeout=30)
        self.stopped.set()
        self.thread.join()
        return self.shots > 0


def players(package):
    """Process ids of BMZ Player and its helper running from `package`."""
    found = []
    for proc in Path("/proc").iterdir():
        if not proc.name.isdigit():
            continue
        try:
            exe = os.readlink(proc / "exe")
        except OSError:
            continue
        if exe.startswith(str(package) + "/"):
            found.append((int(proc.name), exe))
    return found


def stop(package):
    for pid, _ in players(package):
        os.kill(pid, signal.SIGTERM)
    try:
        wait("BMZ Player to exit", lambda: not players(package), timeout=30)
    except TimeoutError:
        for pid, _ in players(package):
            os.kill(pid, signal.SIGKILL)


def snapshot(package):
    """The package files that an update replaces, by path."""
    result = {}
    for path in sorted(package.rglob("*")):
        name = path.relative_to(package).as_posix()
        if name.split("/")[0] in ("data", "updater") or path.is_dir() and not path.is_symlink():
            continue
        result[name] = os.readlink(path) if path.is_symlink() else sha256(path)
    return result


def install(work, old_package, name):
    """A fresh copy of the old package with portable data and a file the user added."""
    package = work / name / old_package.name
    shutil.copytree(old_package, package, symlinks=True)
    (package / "data").mkdir()
    user_file = package / "resources/skins/my-skin/skin.txt"
    user_file.parent.mkdir(parents=True)
    user_file.write_text("added by the player\n")
    sample = package / "resources/songs/sample-playable"
    run(package / "bmz-player", "songs", "add", sample, env=dict(os.environ, HOME=str(work / "home")),
        capture_output=True)
    config = package / "data/config.toml"
    text = config.read_text()
    assert "check_on_startup = false" in text, text
    config.write_text(text.replace("check_on_startup = false", "check_on_startup = true"))
    return package


def start(desktop, package, server, buttons, log_name, language="en_US.UTF-8"):
    shutil.rmtree(buttons, ignore_errors=True)
    buttons.mkdir()
    env = dict(os.environ, **desktop.env(), HOME=str(desktop.work / "home"), LANG=language, LC_ALL=language,
               LANGUAGE="", BMZ_TEST_UPDATE_SERVER=server.url, BMZ_TEST_UI_BUTTONS=str(buttons),
               BMZ_UPDATE_TEST_STEP_DELAY_MS=str(STEP_DELAY_MS))
    output = (desktop.work / log_name).open("w")
    # The helper starts the next player with this environment, the test hooks included.
    return subprocess.Popen([package / "bmz-player"], env=env, stdout=output, stderr=subprocess.STDOUT,
                            start_new_session=True)


def version_of(package):
    return json.loads((package / "build-manifest.json").read_text())["version"]


def running_version(package):
    for pid, exe in players(package):
        if exe == str(package / "bin/bmz-player"):
            return subprocess.run([f"/proc/{pid}/exe", "--version"], capture_output=True, text=True).stdout.split()[1]
    return None


def scenario_update(work, desktop, server, old_package, old, new):
    log("scenario 1: update to the new version through the GUI")
    package = install(work, old_package, "updated")
    before_data = snapshot_data(package)
    buttons = work / "buttons-updated"
    start(desktop, package, server, buttons, "updated.log")
    desktop.click(buttons, "update")
    progress = ProgressWindow(desktop, "updated")
    desktop.click(buttons, "install")
    # The old player exits; the helper starts the new one, which shows the notice. The progress
    # window closes when the new player is up.
    wait("the updated notice", lambda: (buttons / "updated-close").is_file())
    assert progress.closed(), "the progress window did not show"
    desktop.click(buttons, "updated-close")
    desktop.screenshot("after-update")
    assert version_of(package) == new, version_of(package)
    assert running_version(package) == new, running_version(package)
    assert (package / "resources/skins/my-skin/skin.txt").read_text() == "added by the player\n"
    assert not (package / "updater/active.json").exists()
    # Nothing in the old package was changed, so the update keeps no backup.
    assert not list((package / "updater").glob("job-*")), list((package / "updater").glob("job-*"))
    assert (package / "updater/bmz-updater").is_file()
    # The portable data directory is the player's: the update leaves it where it is, and the new
    # version uses it.
    after_data = snapshot_data(package)
    assert before_data <= after_data, before_data - after_data
    wait("the launched version to be saved",
         lambda: f'last_run_version = "{new}"' in (package / "data/config.toml").read_text(), timeout=30)
    stop(package)


def snapshot_data(package):
    """The lasting files in the data directory."""
    return {path.relative_to(package).as_posix() for path in (package / "data").rglob("*")
            if path.is_file() and not {"logs", "cache"} & set(path.parts)
            and not path.name.endswith(("-wal", "-shm", "-journal", ".lock"))}


def scenario_failure(work, desktop, server, old_package, old, new):
    log("scenario 2: the new version cannot start; the old one comes back")
    package = install(work, old_package, "rolled-back")
    before = snapshot(package)
    buttons = work / "buttons-rolled-back"
    start(desktop, package, server, buttons, "rolled-back.log", language="ja_JP.UTF-8")
    desktop.click(buttons, "update")
    progress = ProgressWindow(desktop, "rolled-back")
    desktop.click(buttons, "install")
    wait("the failure notice", lambda: (buttons / "failed-close").is_file())
    assert progress.closed(), "the progress window did not show"
    desktop.click(buttons, "failed-close")
    desktop.screenshot("after-failed-update")
    assert version_of(package) == old, version_of(package)
    assert running_version(package) == old, running_version(package)
    assert snapshot(package) == before
    assert not (package / "updater/active.json").exists()
    assert not (package / "updater/notice.json").exists()
    stop(package)


def main():
    work = Path(sys.argv[1] if len(sys.argv) > 1 else run("mktemp", "-d", "/tmp/bmz-e2e-update.XXXXXX",
                                                          capture_output=True).stdout.strip()).resolve()
    work.mkdir(parents=True, exist_ok=True)
    builds = ("key.json", "old-bin", "new-bin")
    reuse = all((work / name).exists() for name in builds)
    for item in work.iterdir():
        assert reuse, f"{work} must be empty"
        if item.name not in builds:
            shutil.rmtree(item) if item.is_dir() and not item.is_symlink() else item.unlink()
    (work / "home").mkdir()
    old = workspace_version(REPO)
    new = next_patch(old)
    if reuse:
        log("reusing the builds in " + str(work))
        key = json.loads((work / "key.json").read_text())
    else:
        key = signing_key()
        build(REPO, key["public"], work / "old-bin")
        copy_source(work / "new-src", new)
        build(work / "new-src", key["public"], work / "new-bin")
        shutil.rmtree(work / "new-src")
        (work / "key.json").write_text(json.dumps(key))
    old_package = make_package(work / "old", old, work / "old-bin", key["public"])
    new_package = make_package(work / "new", new, work / "new-bin", key["public"])
    good = work / "release-good"
    good.mkdir()
    release(good, new_package, key)
    # A release whose new player fails to start, as with a missing library.
    broken_player = new_package / "bin/bmz-player"
    broken_player.write_text("#!/bin/sh\necho 'bmz-player: error while loading shared libraries: "
                             "libavcodec.so.99: cannot open shared object file' >&2\nexit 127\n")
    manifest = json.loads((new_package / "build-manifest.json").read_text())
    manifest["files"]["runtime"] = inventory(new_package, ("build-manifest.json",))
    (new_package / "build-manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    broken = work / "release-broken"
    broken.mkdir()
    release(broken, new_package, key)

    server = FakeGithub()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    desktop = Desktop(work)
    try:
        server.version, server.directory = new, good
        scenario_update(work, desktop, server, old_package, old, new)
        server.directory = broken
        scenario_failure(work, desktop, server, old_package, old, new)
    finally:
        for name in ("updated", "rolled-back"):
            package = work / name / old_package.name
            if package.exists():
                stop(package)
        desktop.close()
        server.shutdown()
    log(f"PASS: GUI update {old} -> {new} and rollback of a release that cannot start ({work})")


if __name__ == "__main__":
    main()
