# SPDX-License-Identifier: GPL-3.0-or-later
"""Shared build inputs and notices for Pinch64 packages."""

import datetime
import json
import re
import subprocess
import uuid
from pathlib import Path

# Crates published without a license file whose upstream repository's
# license, as packaged in the named crate, covers them: the Wasmtime repository
# (Apache-2.0 WITH LLVM-exception) for parts of the Cranelift graph.
SHARED_TEXTS = {
    "cranelift-assembler-x64": "cranelift-codegen",
    "cranelift-bitset": "cranelift-codegen",
    "wasmtime-internal-core": "cranelift-codegen",
    "wasmtime-internal-jit-icache-coherence": "cranelift-codegen",
}
# Native renderer sources compiled into both packages, with the notices that cover them.
NATIVE = [
    # (component, version, license, notice in the checkout, name in the package)
    (
        "paraLLEl-RDP",
        "export",
        "MIT",
        "crates/pinch64-rdp/generated/LICENSE-parallel-rdp",
        "parallel-rdp.txt",
    ),
    (
        "Granite",
        "export",
        "MIT",
        "crates/pinch64-rdp/generated/LICENSE-Granite",
        "granite.txt",
    ),
    (
        "Vulkan-Headers (Copyright The Khronos Group Inc.)",
        "export",
        "Apache-2.0",
        "crates/pinch64-rdp/generated/LICENSE-SPIRV-Tools",
        "apache-2.0.txt",
    ),
    (
        "Shader bank built with SPIRV-Tools (build tool only, no code linked)",
        "see crates/pinch64-rdp/generated",
        "Apache-2.0",
        "crates/pinch64-rdp/generated/LICENSE-SPIRV-Tools",
        "apache-2.0.txt",
    ),
    (
        "Volk",
        "vulkan-sdk-1.4.350.0",
        "MIT",
        "crates/pinch64-rdp/native/volk/LICENSE.md",
        "volk.txt",
    ),
]
LICENSE_FILE = re.compile(
    r"^(licen[cs]e|copying|notice|unlicense|copyright)", re.IGNORECASE
)

# Environment that would change the build or its flags behind the script.
DROPPED_ENV = re.compile(
    r"^(RUSTC|RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|RUSTDOCFLAGS|CARGO_INCREMENTAL"
    r"|RUSTUP_TOOLCHAIN|RUSTC_WRAPPER|RUSTC_WORKSPACE_WRAPPER|RUSTC_BOOTSTRAP"
    r"|CRATE_CC_NO_DEFAULTS|CARGO_UNSTABLE_\w+"
    r"|CARGO_PROFILE_\w+|CARGO_BUILD_\w+|CARGO_TARGET_[\w.-]+"
    r"|(HOST_|TARGET_)?(CFLAGS|CXXFLAGS|CPPFLAGS|LDFLAGS)(_[\w.-]+)?)$"
)


def build_variables(environ):
    return {k: v for k, v in environ.items() if not DROPPED_ENV.match(k)}


class Failure(Exception):
    pass


def run(cmd, cwd=None, env=None):
    try:
        result = subprocess.run(
            cmd, cwd=cwd, env=env, check=True, text=True, stdout=subprocess.PIPE,
            encoding="utf-8" if cmd[0] in ("cargo", "rustc") else None,
        )
    except FileNotFoundError:
        raise Failure(f"{cmd[0]} is not installed") from None
    except subprocess.CalledProcessError as error:
        raise Failure(f"{' '.join(map(str, cmd))} exited with {error.returncode}")
    return result.stdout


def parse_tree(tree, packages):
    """Crates in `cargo tree --prefix none -f '{p}|{l}'` output, with their
    license expression, package directory and whether they are workspace
    members. `packages` is `cargo metadata`'s package list."""
    by_id = {(p["name"], p["version"]): p for p in packages}
    found = {}
    for line in tree.splitlines():
        if "|" not in line:
            continue
        package, license_ = line.split("|", 1)
        name, version = package.split()[:2]
        version = version.removeprefix("v")
        meta = by_id[(name, version)]
        found[(name, version)] = (
            license_.removesuffix(" (*)").strip(),
            Path(meta["manifest_path"]).parent,
            meta["source"] is None,
        )
    return sorted(found.items())


def crates(source, env, target, package_args, packages):
    """Crates linked into this package: normal edges without proc macros."""
    tree = run(
        ["cargo", "tree", "--offline", "--locked", *package_args]
        + ["-e", "normal,no-proc-macro", "--target", target]
        + ["--prefix", "none", "-f", "{p}|{l}"],
        cwd=source,
        env=env,
    )
    return parse_tree(tree, packages)


def metadata(source, env, *args):
    meta = run(
        ["cargo", "metadata", "--locked", "--format-version", "1", *args],
        cwd=source,
        env=env,
    )
    return json.loads(meta)["packages"]


def license_texts(directory):
    return sorted(
        p for p in directory.iterdir() if p.is_file() and LICENSE_FILE.match(p.name)
    )


def shared_texts(name, linked):
    """License texts for `name` from the crate SHARED_TEXTS names, if linked."""
    owner = SHARED_TEXTS.get(name)
    for (other, _), (_, directory, _) in linked:
        if other == owner:
            return license_texts(directory)
    return []


def tool_version(cmd, source, env):
    try:
        return run(cmd, cwd=source, env=env).splitlines()[0].strip()
    except (Failure, IndexError):
        return "unavailable"


def collect(source, env, module_commit, linked, notices, put):
    missing = []
    for (name, version), (license_, directory, local) in linked:
        if local:
            continue
        texts = license_texts(directory) or shared_texts(name, linked)
        for text in texts:
            put(f"licenses/{name}-{version}/{text.name}", text.read_bytes())
        if not texts:
            missing.append(f"{name} {version}")
        listed = (
            ", ".join(f"`licenses/{name}-{version}/{t.name}`" for t in texts)
            or "none in crate"
        )
        notices.append(f"| {name} (Rust crate) | {version} | {license_} | {listed} |")
    # The Vulkan headers and the shader tool share one Apache text.
    native = {}
    for component, version, license_, path, name in NATIVE:
        if name not in native:
            put(f"licenses/native/{name}", (source / path).read_bytes())
            native[name] = path
        elif native[name] != path:
            raise Failure(f"different notice sources for {name}")
        if version == "export":
            version = f"paraLLEl-RDP export {module_commit[:12]}"
        notices.append(
            f"| {component} | {version} | {license_} | `licenses/native/{name}` |"
        )
    rustc = tool_version(["rustc", "--version"], source, env)
    sysroot = Path(run(["rustc", "--print", "sysroot"], cwd=source, env=env).strip())
    rust_doc = sysroot / "share/doc/rust"
    if (rust_doc / "COPYRIGHT-library.html").exists():
        put(
            "licenses/rust-std/COPYRIGHT-library.html",
            (rust_doc / "COPYRIGHT-library.html").read_bytes(),
        )
        for text in sorted((rust_doc / "licenses").glob("*.txt")):
            put(f"licenses/rust-std/{text.name}", text.read_bytes())
        rust_texts = "`licenses/rust-std/`"
    else:
        missing.append("Rust standard library")
        rust_texts = "not found in the toolchain"
    notices.append(
        f"| Rust standard library | {rustc} | "
        f"MIT OR Apache-2.0, see COPYRIGHT-library.html | {rust_texts} |"
    )
    return missing, rustc


def lock_checksums(lock):
    """The crates.io SHA-256 of each (name, version) in `Cargo.lock` text."""
    found = {}
    for block in lock.split("[[package]]")[1:]:
        fields = dict(re.findall(r'^(name|version|checksum) = "([^"]*)"$', block, re.M))
        if "checksum" in fields:
            found[(fields["name"], fields["version"])] = fields["checksum"]
    return found


def spdx_expression(license_):
    """Cargo's license field as an SPDX expression; `/` is the legacy OR."""
    return " OR ".join(part.strip() for part in license_.split("/"))


def cyclonedx(name, commit, file_name, file_sha256, linked, checksums, module_commit, rustc, epoch):
    """A CycloneDX 1.5 SBOM of one packaged binary: the crates `linked` into it,
    the bundled native sources and the Rust standard library. The bytes depend
    only on the arguments."""
    components = []
    for (crate, version), (license_, _, local) in linked:
        if local:
            continue
        purl = f"pkg:cargo/{crate}@{version}"
        component = {
            "type": "library",
            "bom-ref": purl,
            "name": crate,
            "version": version,
            "purl": purl,
            "licenses": [{"expression": spdx_expression(license_)}],
        }
        if (crate, version) in checksums:
            component["hashes"] = [
                {"alg": "SHA-256", "content": checksums[(crate, version)]}
            ]
        components.append(component)
    for component, version, license_, _, _ in NATIVE:
        if version == "export":
            version = f"paraLLEl-RDP export {module_commit}"
        components.append(
            {
                "type": "library",
                "bom-ref": f"native:{component}",
                "name": component,
                "version": version,
                # Build tools contribute no code to the binary.
                "scope": "excluded" if "build tool only" in component else "required",
                "licenses": [{"expression": license_}],
            }
        )
    components.append(
        {
            "type": "library",
            "bom-ref": "rust-std",
            "name": "Rust standard library",
            "version": rustc,
            "licenses": [{"expression": "MIT OR Apache-2.0"}],
        }
    )
    subject = {
        "type": "library",
        "bom-ref": file_name,
        "name": name,
        "version": commit,
        "licenses": [{"expression": "GPL-3.0-or-later"}],
        "hashes": [{"alg": "SHA-256", "content": file_sha256}],
        "externalReferences": [
            {"type": "vcs", "url": f"https://github.com/boburning/pinch64/tree/{commit}"}
        ],
    }
    when = datetime.datetime.fromtimestamp(epoch, datetime.timezone.utc)
    bom = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "timestamp": when.strftime("%Y-%m-%dT%H:%M:%SZ"),
            "component": subject,
        },
        "components": components,
        "dependencies": [
            {
                "ref": file_name,
                "dependsOn": [c["bom-ref"] for c in components if c.get("scope") != "excluded"],
            }
        ],
    }
    body = json.dumps(bom, sort_keys=True)
    serial = uuid.uuid5(uuid.NAMESPACE_URL, f"urn:pinch64-sbom:{body}")
    bom = {"serialNumber": f"urn:uuid:{serial}", **bom}
    return (json.dumps(bom, indent=2) + "\n").encode()
