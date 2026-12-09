"""Test the standalone consumers against their locked crates.io releases."""
import json
from pathlib import Path
import subprocess


def test_consumer(manifest):
    args = ["--locked", "--manifest-path", str(manifest)]
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", *args], text=True
    ))
    libraries = [p for p in metadata["packages"] if p["name"].startswith("hw-model-")]
    if not libraries:
        raise SystemExit(f"{manifest} does not consume any hw-model library")
    for package in libraries:
        if package["source"] != "registry+https://github.com/rust-lang/crates.io-index":
            raise SystemExit(f"{manifest} resolved {package['id']} outside crates.io")

    subprocess.run(["cargo", "test", "--workspace", *args], check=True)
    # Binary fixtures check observable results in main, including discovery under LTO.
    root = next(p for p in metadata["packages"] if p["id"] == metadata["resolve"]["root"])
    for target in root["targets"]:
        if "bin" in target["kind"] and not target.get("required-features"):
            subprocess.run(["cargo", "run", "--release", "--bin", target["name"], *args], check=True)


if __name__ == "__main__":
    repository = Path(__file__).resolve().parents[1]
    manifests = sorted(repository.glob("crates/*/tests/fixtures/*/Cargo.toml"))
    if not manifests:
        raise SystemExit("No standalone consumers found")
    for manifest in manifests:
        print(manifest.relative_to(repository), flush=True)
        test_consumer(manifest)
