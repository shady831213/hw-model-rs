"""Install this binding into a disposable QEMU source tree, not the Cargo cache."""
import argparse
import hashlib
from pathlib import Path


# Integration files in the QEMU revision qualified by this spike.
MESON_SHA = "aef1ee2a5f5ee485ccb8e2589fcd4601922793d7296d5d9efe254f2dcd12ebc9"
TRACE_SHA = "a595b4ff0f386c178b48ccc349cc6c7047a6480bba5eeeea125463a234d2d30b"
MESON_ENTRY = (
    b"system_ss.add(when: 'CONFIG_PCI', if_true: files("
    b"'qemu-pcie-model.c', 'endpoint.c', 'endpoint-reset.c', 'requester.c', 'pcie-model-session.c', 'hw_model_pipeline_loader.c'))\n"
)


def append_once(path, digest, suffix):
    content = path.read_bytes()
    if hashlib.sha256(content).hexdigest() == digest:
        return content + suffix
    if content.endswith(suffix) and hashlib.sha256(content[:-len(suffix)]).hexdigest() == digest:
        return content
    raise ValueError(f"{path}: unsupported QEMU revision or foreign overlay; use a clean source copy")


def integrate(qemu, ffi):
    binding = Path(__file__).resolve().parents[1] / "qemu"
    dest = qemu / "hw/misc"
    sources = [binding / name for name in
               ("qemu-pcie-model.c", "endpoint.c", "endpoint-reset.c", "requester.c", "endpoint.h", "endpoint-protocol.h", "pcie-model-session.c",
                "pcie-model-session.h", "qemu_pcie_model.h")]
    sources += [ffi / "include/hw_model_pipeline.h", ffi / "c/hw_model_pipeline_loader.c",
                ffi / "c/hw_model_pipeline_loader.h"]
    planned = {}
    for source in sources:
        target = dest / source.name
        data = source.read_bytes()
        if target.is_symlink() or (target.exists() and target.read_bytes() != data):
            raise ValueError(f"{target}: refusing to replace an existing source")
        planned[target] = data

    for name, digest, suffix in [
        ("meson.build", MESON_SHA, b"\n" + MESON_ENTRY),
        ("trace-events", TRACE_SHA, b"\n" + (binding / "trace-events").read_bytes()),
    ]:
        target = dest / name
        if target.is_symlink():
            raise ValueError(f"{target}: expected a regular integration file")
        planned[target] = append_once(target, digest, suffix)
    # Validate the whole overlay before touching the consumer's source tree.
    for target, data in planned.items():
        if not target.exists() or target.read_bytes() != data:
            target.write_bytes(data)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu-source", required=True, type=Path)
    parser.add_argument("--ffi-root", required=True, type=Path,
                        help="root of the matching hw-model-pipeline-ffi source package")
    args = parser.parse_args()
    try:
        integrate(args.qemu_source, args.ffi_root)
    except (OSError, ValueError) as error:
        parser.exit(1, f"integration failed: {error}\n")
