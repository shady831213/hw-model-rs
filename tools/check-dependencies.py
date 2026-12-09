"""Check normal dependency boundaries, independently of workspace feature unification."""
import json
from pathlib import Path
import subprocess


def cargo(*args):
    return subprocess.check_output(
        ["cargo", *args], cwd=Path(__file__).resolve().parents[1], text=True
    )


def dependencies(package, feature_flag):
    tree = cargo("tree", "--locked", "-p", package, "--edges", "normal",
                 "--prefix", "none", feature_flag)
    return {line.split()[0] for line in tree.splitlines()}


def main():
    metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1", "--no-deps"))
    for pkg in metadata["packages"]:
        name = pkg["name"]
        forbidden = {dep for dep in dependencies(name, "--all-features")
                     if dep.startswith("pdma-model-")}
        if forbidden:
            raise SystemExit(f"{name} imports downstream packages: {sorted(forbidden)}")

    for name, required, forbidden in [
        ("hw-model-irq", set(), {"tokio", "hw-model-io", "hw-model-swenv"}),
        ("hw-model-io", set(), {"tokio", "hw-model-schema", "hw-model-swenv"}),
        ("hw-model-swenv", {"hw-model-io", "hw-model-irq", "tokio"}, {"hw-model-schema"}),
    ]:
        resolved = dependencies(name, "--no-default-features")
        if required - resolved or forbidden & resolved:
            raise SystemExit(f"{name}: missing {required - resolved}, unexpected {forbidden & resolved}")


if __name__ == "__main__":
    main()
