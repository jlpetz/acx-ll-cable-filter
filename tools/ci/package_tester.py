"""Archive the tester binaries, matching driver package, setup scripts and licence notices."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
from zipfile import ZIP_DEFLATED, ZipFile

ROOT = Path(__file__).resolve().parents[2]
BINS = ("llcable-mixer", "llcable-broker", "llcable-status", "noise-filter", "noise-filter-cli", "nf-fx-host", "acx-ll-cable", "nf-vmic-test")
PACKAGES = ("nf-app", "llcable-mixer", "llcable-control", "llcable-sdk", "nf-fx", "nf-vmic", "nf-vmic-test", "llcable-clap")
EFFECTS = {"gain": "Gain", "llcable_eq": "LLCable EQ", "voice_colour": "Voice Colour", "scream": "Scream"}
SETUP_SCRIPTS = ("common", "PackageIdentity", "Cable", "Install-Driver", "Uninstall-Driver", "Update-DefaultAudio", "Set-DefaultAudio",
                 "Get-DriverStatus", "Get-EndpointFormat", "Update-CableAppearance")


def cargo(*args):
    return subprocess.check_output(["cargo", *args], cwd=ROOT, text=True, encoding="utf-8")


def third_party_notices(archive):
    target = "x86_64-pc-windows-msvc"
    # Cargo resolves target-specific, normal dependencies and their enabled features for the actual shipped binaries.
    roots = [arg for package in PACKAGES for arg in ("-p", package)]
    tree = cargo("tree", "--locked", "--target", target, "--edges", "normal", "--prefix", "none", "--format", "{p}", *roots)
    shipped = {tuple(line.split()[:2]) for line in tree.splitlines()}
    metadata = json.loads(cargo("metadata", "--locked", "--filter-platform", target, "--format-version", "1"))
    index = []
    for package in sorted(metadata["packages"], key=lambda p: (p["name"], p["version"])):
        name, version = package["name"], package["version"]
        if (name, "v" + version) not in shipped or package["id"] in metadata["workspace_members"]:
            continue
        src = Path(package["manifest_path"]).parent
        dest = f"licenses/crates/{name}-{version}"
        notices = [path for path in src.iterdir() if path.is_file() and
                   path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "AUTHORS", "PATENTS"))]
        if package["license_file"]:
            notices.append(src / package["license_file"])
        for notice in sorted(set(notices)):
            archive.write(notice, f"{dest}/{notice.name}")
        if not notices:
            # These published crates omit their project's licence text from the crates.io archive.
            if (name, version) == ("sonora-aec3", "0.3.0"):
                archive.write(ROOT / "vendor/sonora-0.3.0/LICENSE", dest + "/LICENSE")
            elif (name, version) in {("rlsf", "0.2.3"), ("realfft", "3.5.0")}:
                attribution = "Copyright 2021 yvt" if name == "rlsf" else "realfft by HEnquist and contributors"
                mit = (ROOT / "LICENSE-MIT").read_text(encoding="utf-8")
                archive.writestr(dest + "/LICENSE-MIT", attribution + "\n\n" + mit[mit.index("Permission is hereby granted"):])
                archive.write(src / "README.md", dest + "/README.md")
            else:
                raise ValueError(f"Review the missing licence file for {name} {version} before packaging")
        index.append(f'{name} {version} | {package["license"] or package["license_file"]} | {package["repository"] or ""}')
    archive.writestr("licenses/DEPENDENCIES.txt", "\n".join(index) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--release-dir", type=Path, required=True)
    parser.add_argument("--certificate", type=Path, required=True, help="DER public signer certificate (.cer) exported from the built catalog")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.certificate.suffix.lower() != ".cer":
        parser.error("expected a public .cer")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    # Cargo normalises some source timestamps to 1970. ZIP's earliest representable year is 1980.
    with ZipFile(args.output, "w", compression=ZIP_DEFLATED, strict_timestamps=False) as archive:
        for name in BINS:
            archive.write(args.release_dir / f"{name}.exe", f"bin/{name}.exe")
        for library, name in EFFECTS.items():
            archive.write(args.release_dir / f"examples/{library}.dll", f"effects/{name}.clap")
        for name in ("AudioCodec.inf", "AudioCodec.sys", "audiocodec.cat"):
            path = "driver/out/Release/AudioCodec/" + name
            archive.write(ROOT / path, path)
        archive.write(args.certificate, "LLCable-Test.cer")
        for name in SETUP_SCRIPTS:
            path = f"driver/scripts/{name}.ps1"
            archive.write(ROOT / path, path)
        archive.write(ROOT / "doc/tester-build.md", "TESTING.md")
        for path in ("LICENSE-MIT", "LICENSE-APACHE", "driver/LICENSE-MS-PL.txt", "driver/LICENSE-MIT-low-latency-audio.txt"):
            archive.write(ROOT / path, f"licenses/{Path(path).name}")
        third_party_notices(archive)
        revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
        archive.writestr("BUILD.txt", f"ACX-LL-Cable Windows x64 tester build\nSource commit {revision}\n128 frames, test-signed driver\n")
    digest = hashlib.sha256(args.output.read_bytes()).hexdigest()
    args.output.with_suffix(".zip.sha256").write_text(f"{digest}  {args.output.name}\n", encoding="ascii")


if __name__ == "__main__":
    main()
