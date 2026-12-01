#!/usr/bin/env python3
"""Build and package MeatShell on the current Mac, without GitHub Actions."""

import argparse
import datetime
import hashlib
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import subprocess
import tempfile
import zipfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--debug", action="store_true", help="Use the faster development build")
    parser.add_argument("--dmg", action="store_true", help="Also create a DMG installer")
    parser.add_argument("--output", type=Path, default=Path.home() / "Downloads/MeatShell-Local")
    args = parser.parse_args()
    if platform.system() != "Darwin":
        parser.error("Run this script on macOS with Rust and Xcode command line tools installed")
    repo = Path(__file__).resolve().parent.parent

    def run(*cmd, **kwargs):
        return subprocess.run([str(x) for x in cmd], cwd=repo, check=True, **kwargs)

    cmd = ["cargo", "build", "--locked", "--bin", "meatshell"]
    if not args.debug:
        cmd.append("--release")
    run(*cmd)
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", repo / "target"))
    if not target_dir.is_absolute():
        target_dir = repo / target_dir
    binary = target_dir / ("debug" if args.debug else "release") / "meatshell"
    version = re.search(r'^version = "([^"]+)"', (repo / "Cargo.toml").read_text(), re.M).group(1)
    revision = run("git", "rev-parse", "--short", "HEAD", capture_output=True, text=True).stdout.strip()
    if run("git", "status", "--porcelain", capture_output=True, text=True).stdout.strip():
        revision += "-dirty"
    built_at = datetime.datetime.now().astimezone().isoformat(timespec="seconds")
    output = args.output.expanduser().resolve()
    output.mkdir(parents=True, exist_ok=True)
    arch = "arm64" if platform.machine() == "arm64" else "x86_64"

    with tempfile.TemporaryDirectory(prefix="meatshell-macos-") as temp:
        stage = Path(temp)
        app = stage / "meatshell.app"
        contents = app / "Contents"
        (contents / "MacOS").mkdir(parents=True)
        (contents / "Resources").mkdir()
        shutil.copy2(binary, contents / "MacOS/meatshell")
        for resource in [repo / "THIRD_PARTY_NOTICES.md", repo / "docs/REMOTE_MCP.md"]:
            shutil.copy2(resource, contents / "Resources")
        info = plistlib.loads((repo / "assets/Info.plist").read_bytes())
        info.update(CFBundleVersion=version, CFBundleShortVersionString=version,
                    MeatShellBuildRevision=revision, MeatShellBuildTime=built_at,
                    CFBundleGetInfoString=f"MeatShell {version} · {revision} · {built_at}")
        (contents / "Info.plist").write_bytes(plistlib.dumps(info))
        icons = stage / "meatshell.iconset"
        icons.mkdir()
        for size in [16, 32, 128, 256, 512]:
            for scale in [1, 2]:
                name = f"icon_{size}x{size}" + ("@2x" if scale == 2 else "") + ".png"
                run("sips", "-z", size * scale, size * scale, repo / "assets/icon@512.png",
                    "--out", icons / name, stdout=subprocess.DEVNULL)
        run("iconutil", "-c", "icns", icons, "-o", contents / "Resources/meatshell.icns")
        run("codesign", "--force", "--deep", "--sign", "-", app)
        run("codesign", "--verify", "--deep", "--strict", app)
        actual = run(contents / "MacOS/meatshell", "--version", capture_output=True, text=True).stdout.strip()
        if actual != f"meatshell {version}":
            raise RuntimeError(f"Unexpected executable version: {actual}")
        archive = output / f"meatshell-macos-{arch}.zip"
        run("ditto", "-c", "-k", "--keepParent", app, archive)
        with zipfile.ZipFile(archive) as z:
            if z.testzip() is not None:
                raise RuntimeError("ZIP integrity check failed")
        packages = [archive]
        if args.dmg:
            # Only include the app and installation shortcut in the disk image.
            dmg_root = stage / "dmg"
            dmg_root.mkdir()
            run("ditto", app, dmg_root / app.name)
            (dmg_root / "Applications").symlink_to("/Applications")
            dmg = output / f"meatshell-macos-{arch}.dmg"
            run("hdiutil", "create", "-volname", "MeatShell Local", "-srcfolder", dmg_root,
                "-fs", "HFS+", "-format", "UDZO", "-ov", dmg)
            run("hdiutil", "verify", dmg)
            packages.append(dmg)
        (output / "SHA256SUMS.txt").write_text("".join(
            f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.name}\n" for p in packages))
        (output / "BUILD-INFO.txt").write_text(
            f"MeatShell {version}\nRevision: {revision}\nBuilt: {built_at}\n"
            f"Architecture: {arch}\nProfile: {'debug' if args.debug else 'release'}\n"
            "Signed locally with an ad-hoc signature; not notarized by Apple.\n")
    print(f"\nLocal packages: {output}")


if __name__ == "__main__":
    main()
