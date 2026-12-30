"""Test the standalone consumers against their locked crates.io releases."""
import json
from pathlib import Path
import subprocess
import tempfile


def test_plugin(manifest, args, metadata, target, ffi):
    # Compile the host against the exact header and loader packaged with the plugin's FFI.
    subprocess.run(["cargo", "build", "--release", "--lib", *args], check=True)
    plugin = Path(metadata["target_directory"]) / "release" / f"lib{target['name']}.so"
    with tempfile.TemporaryDirectory() as tmp:
        host = Path(tmp) / "host"
        subprocess.run([
            "cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-pedantic",
            "-I", ffi / "include", "-I", ffi / "c", manifest.parent / "host.c",
            ffi / "c/hw_model_pipeline_loader.c", "-ldl", "-o", host,
        ], check=True)
        subprocess.run([host, plugin], check=True)


def test_consumer(manifest):
    args = ["--locked", "--manifest-path", str(manifest)]
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", *args], text=True
    ))
    libraries = [p for p in metadata["packages"] if p["name"].startswith("hw-model-")]
    if not libraries:
        raise SystemExit(f"{manifest} does not consume any hw-model library")
    roots = {p["name"]: Path(p["manifest_path"]).parent for p in libraries}
    if len(roots) != len(libraries):
        raise SystemExit(f"{manifest} resolves multiple versions of the same hw-model library")
    for package in libraries:
        if package["source"] != "registry+https://github.com/rust-lang/crates.io-index":
            raise SystemExit(f"{manifest} resolved {package['id']} outside crates.io")

    subprocess.run(["cargo", "test", "--workspace", *args], check=True)
    # Binary fixtures check observable results in main, including discovery under LTO.
    root = next(p for p in metadata["packages"] if p["id"] == metadata["resolve"]["root"])
    for target in root["targets"]:
        if "cdylib" in target["crate_types"] and "hw-model-pipeline-ffi" in roots:
            test_plugin(manifest, args, metadata, target, roots["hw-model-pipeline-ffi"])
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
