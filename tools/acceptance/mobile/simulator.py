#!/usr/bin/env python3
"""Run headless XCUI touches against an app on a newly created simulator."""

import argparse
import json
import os
from pathlib import Path
import plistlib
import stat
import subprocess
import tempfile
import uuid

HERE = Path(__file__).resolve().parent
TYPES = {"phone": "iPhone-16", "pad": "iPad-Air-11-inch-M2"}


def sim(*args, **kwargs):
    return subprocess.run(["xcrun", "simctl", *args], check=True, text=True, **kwargs)


def create(args):
    root = Path(tempfile.mkdtemp(prefix="emu.", dir="/private/tmp"))
    name = f"e-agent acceptance {root.name}"
    print(root, flush=True)
    created = sim("create", name, f"com.apple.CoreSimulator.SimDeviceType.{TYPES[args.kind]}",
                  args.runtime, capture_output=True).stdout.strip()
    device = str(uuid.UUID(created)).upper()
    (root / "device.json").write_text(json.dumps({"id": device, "name": name}) + "\n")
    sim("boot", device)
    sim("bootstatus", device, "-b", stdout=subprocess.DEVNULL)


def owned_device(root):
    if root.parent != Path("/private/tmp") or not root.name.startswith("emu."):
        raise ValueError("Use a run directory created by this runner under /private/tmp")
    marker = json.loads((root / "device.json").read_text())
    devices = json.loads(sim("list", "devices", "-j", capture_output=True).stdout)["devices"]
    for group in devices.values():
        for device in group:
            if device["udid"] == marker["id"] and device["name"] == marker["name"] == f"e-agent acceptance {root.name}":
                return device["udid"]
    raise ValueError("Run directory does not identify an owned simulator")


def delete(args):
    sim("delete", owned_device(args.root.resolve()))


def xcode(log, *args):
    with log.open("wb") as output:
        completed = subprocess.run(["xcodebuild", *args], stdout=output, stderr=subprocess.STDOUT)
    if completed.returncode:
        raise SystemExit(f"xcodebuild failed ({completed.returncode}): {log}")


def run(args):
    root = args.root.resolve()
    device = owned_device(root)
    plan = json.loads(args.plan.read_text())
    if not isinstance(plan, list) or not plan:
        raise ValueError("Plan must be a nonempty JSON step list")
    booted = json.loads(sim("list", "devices", "booted", "-j", capture_output=True).stdout)["devices"]
    if device not in {d["udid"] for group in booted.values() for d in group}:
        sim("boot", device)
        sim("bootstatus", device, "-b", stdout=subprocess.DEVNULL)
    bundle = args.bundle
    if args.app:
        app = args.app.resolve()
        with (app / "Info.plist").open("rb") as info:
            bundle = plistlib.load(info)["CFBundleIdentifier"]
        sim("install", device, str(app))
    settings = {"MOBILE_QA_BUNDLE": bundle, "MOBILE_QA_PLAN": json.dumps(plan)}
    if args.invitation:
        with args.invitation.open() as file:
            info = os.fstat(file.fileno())
            if info.st_uid != os.getuid() or stat.S_IMODE(info.st_mode) != 0o600:
                raise ValueError("Invitation must be private (mode 0600)")
            invitation = json.load(file)
        settings.update(MOBILE_QA_ADDRESS=invitation["address"], MOBILE_QA_CODE=invitation["code"])
    print(f"Running {args.plan.name} on {bundle} ({device})", flush=True)
    destination = f"platform=iOS Simulator,id={device}"
    derived = root / "derived"
    builds = derived / "Build" / "Products"
    evidence = Path(tempfile.mkdtemp(prefix="ui.", dir=root))
    print(f"Private evidence: {evidence}", flush=True)
    xcode(evidence / "build.log", "build-for-testing", "-project", str(HERE / "Acceptance.xcodeproj"),
          "-scheme", "MobileAcceptance", "-destination", destination,
          "-derivedDataPath", str(derived), "-jobs", "1", "CODE_SIGNING_ALLOWED=NO")
    original, = builds.glob("MobileAcceptance_*.xctestrun")
    with original.open("rb") as file:
        config = plistlib.load(file)
    if "TestConfigurations" in config:
        target, = config["TestConfigurations"][0]["TestTargets"]
    else:
        target = config["MobileAcceptance"]
    target.setdefault("EnvironmentVariables", {}).update(settings)
    test = builds / f"{evidence.name}.xctestrun"
    try:
        with test.open("wb") as file:
            plistlib.dump(config, file)
        xcode(evidence / "test.log", "test-without-building", "-xctestrun", str(test),
              "-destination", destination, "-parallel-testing-enabled", "NO",
              "-collect-test-diagnostics", "never", "-resultBundlePath", str(evidence / "run.xcresult"))
    finally:
        test.unlink(missing_ok=True)
    print("Plan passed")


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="command", required=True)
    make = subs.add_parser("create")
    make.add_argument("kind", choices=TYPES)
    make.add_argument("--runtime", default="com.apple.CoreSimulator.SimRuntime.iOS-18-2")
    make.set_defaults(handle=create)
    test = subs.add_parser("run")
    test.add_argument("root", type=Path)
    test.add_argument("plan", type=Path)
    app = test.add_mutually_exclusive_group(required=True)
    app.add_argument("--app", type=Path, help="install a simulator application")
    app.add_argument("--bundle", help="use an already installed bundle ID")
    test.add_argument("--invitation", type=Path)
    test.set_defaults(handle=run)
    clean = subs.add_parser("delete")
    clean.add_argument("root", type=Path)
    clean.set_defaults(handle=delete)
    args = parser.parse_args()
    args.handle(args)


if __name__ == "__main__":
    main()
