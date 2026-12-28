# SPDX-License-Identifier: GPL-3.0-or-later
"""Shared build inputs and notices for Pinch64 packages."""

import datetime
import hashlib
import json
import re
import subprocess
import uuid
from pathlib import Path

# Cargo versions are unchanged. Reviewed patch sources and notices travel
# with the Pinch64 commit, outside cargo vendor's registry archives.
ZBUS = ("zbus", "5.19.0")
ZBUS_SOURCE = "third_party/zbus-5.19.0"
RFD = ("rfd", "0.18.0")
RFD_SOURCE = "third_party/rfd-0.18.0"
PATCHED_SOURCES = {ZBUS: ZBUS_SOURCE, RFD: RFD_SOURCE}

# Crates published without a license file whose upstream repository's
# license, as packaged in the named crate, covers them: the Wasmtime repository
# (Apache-2.0 WITH LLVM-exception) for parts of the Cranelift graph.
SHARED_TEXTS = {
    "cranelift-assembler-x64": "cranelift-codegen",
    "cranelift-bitset": "cranelift-codegen",
    "wasmtime-internal-core": "cranelift-codegen",
    "wasmtime-internal-jit-icache-coherence": "cranelift-codegen",
}
# Notice texts for the native components of `native_components`, by bom-ref:
# (notice in the checkout, name in the package's licenses/native/).
NOTICES = {
    "native:parallel-rdp-standalone": [
        ("crates/pinch64-rdp/generated/LICENSE-parallel-rdp", "parallel-rdp.txt")
    ],
    "native:granite": [("crates/pinch64-rdp/generated/LICENSE-Granite", "granite.txt")],
    # The generic Apache-2.0 text, kept beside the shader bank record.
    "native:vulkan-headers": [
        ("crates/pinch64-rdp/generated/LICENSE-SPIRV-Tools", "apache-2.0.txt")
    ],
    "native:volk": [("crates/pinch64-rdp/native/volk/LICENSE.md", "volk.txt")],
    # Generated from paraLLEl-RDP's shaders and Granite's include files.
    "native:shader-bank": [
        ("crates/pinch64-rdp/generated/LICENSE-parallel-rdp", "parallel-rdp.txt"),
        ("crates/pinch64-rdp/generated/LICENSE-Granite", "granite.txt"),
    ],
}
# The Volk release in crates/pinch64-rdp/native/volk, checked against its header.
VOLK_VERSION = "vulkan-sdk-1.4.350.0"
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
    license expression, package directory and whether they are path
    dependencies. `metadata` checks the origins before this lookup."""
    by_id = {(p["name"], p["version"]): p for p in packages}
    if len(by_id) != len(packages):
        raise Failure("multiple sources for the same crate and version")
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
    """Classify path inputs before omitting Pinch64's own crates from notices.

    Cargo gives local patches and first-party crates the same null source.
    The optional research interpreter belongs to a separate workspace.
    """
    meta = run(
        ["cargo", "metadata", "--locked", "--format-version", "1", *args],
        cwd=source,
        env=env,
    )
    graph = json.loads(meta)
    root = source.resolve()
    members = set(graph["workspace_members"])
    research = {
        "pinch64-hybrid": "research/pinch64-hybrid",
        "pinch64-hybrid-machine": "research/pinch64-hybrid/machine",
        "pinch64-flat": "research/pinch64-hybrid-runtime",
    }
    for pkg in graph["packages"]:
        if pkg["source"] is not None:
            continue
        name = pkg["name"]
        manifest = Path(pkg["manifest_path"]).resolve()
        patch_source = PATCHED_SOURCES.get((name, pkg["version"]))
        if patch_source is not None:
            if manifest != root / patch_source / "Cargo.toml" or pkg["license"] != "MIT":
                raise Failure(f"review the {name} patch source and license")
        elif name in research:
            if manifest != root / research[name] / "Cargo.toml":
                raise Failure(f"unexpected source for {name}")
        elif (
            pkg["id"] not in members or not name.startswith("pinch64-")
            or manifest != root / "crates" / name / "Cargo.toml"
        ):
            raise Failure(f"unreviewed local crate {name}")
    return graph["packages"]


def source_tree_sha256(directory):
    """As in a release source receipt, hash ordered relative names and file digests."""
    def files(path):
        if path.is_symlink():
            raise Failure(f"unexpected source link {path}")
        if path.is_dir():
            for entry in path.iterdir():
                yield from files(entry)
        elif path.is_file():
            yield path.relative_to(directory).as_posix()
        else:
            raise Failure(f"unexpected source entry {path}")

    digest = hashlib.sha256()
    for name in sorted(files(directory)):
        data = (directory / name).read_bytes()
        digest.update(name.encode() + b"\0" + hashlib.sha256(data).digest())
    return digest.hexdigest()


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


def collect(source, env, module_commit, linked, notices, put, *, extra_texts=None):
    """Collect notices, including any package-specific license file selections."""
    missing = []
    for (name, version), (license_, directory, local) in linked:
        if local and (name, version) not in PATCHED_SOURCES:
            continue
        texts = license_texts(directory)
        texts.extend((extra_texts or {}).get(name, ()))
        if not texts:
            texts = shared_texts(name, linked)
        for text in texts:
            put(f"licenses/{name}-{version}/{text.name}", text.read_bytes())
        if not texts:
            missing.append(f"{name} {version}")
        listed = (
            ", ".join(f"`licenses/{name}-{version}/{t.name}`" for t in texts)
            or "none in crate"
        )
        if local:
            listed += f". See `{PATCHED_SOURCES[name, version]}/PINCH64.md` in the source archive for the Pinch64 patch."
        notices.append(f"| {name} (Rust crate) | {version} | {license_} | {listed} |")
    written = {}
    for component in native_components(source, module_commit):
        if component["bom-ref"] not in NOTICES or len(component["licenses"]) != 1:
            raise Failure(f"record the notice texts of {component['name']}")
        texts = []
        for path, name in NOTICES[component["bom-ref"]]:
            if name not in written:
                put(f"licenses/native/{name}", (source / path).read_bytes())
                written[name] = path
            elif written[name] != path:
                raise Failure(f"licenses/native/{name} has two different sources")
            texts.append(f"`licenses/native/{name}`")
        (license_,) = component["licenses"]
        notices.append(
            f"| {component['name']} | {component['version']} | "
            f"{license_['expression']} | {', '.join(texts)} |"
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
    if not license_.strip():
        raise Failure("a linked crate declares no license expression")
    return " OR ".join(part.strip() for part in license_.split("/"))


def native_components(source, module_commit):
    """CycloneDX components for the native sources built into the renderer,
    read from the checkout at `source`. Fails if a record no longer matches
    the files it describes."""
    patched = "Pinch64 applies the patches in crates/pinch64-rdp/native at build time."
    export = source / "third_party/parallel-rdp-standalone"
    header = (export / "vulkan-headers/include/vulkan/vulkan_core.h").read_text(encoding="utf-8")
    complete = re.search(
        r"#define VK_HEADER_VERSION_COMPLETE VK_MAKE_API_VERSION\(0, (\d+), (\d+), VK_HEADER_VERSION\)",
        header,
    )
    patch = re.search(r"#define VK_HEADER_VERSION (\d+)", header)
    volk = re.search(
        r"#define VOLK_HEADER_VERSION (\d+)",
        (source / "crates/pinch64-rdp/native/volk/volk.h").read_text(encoding="utf-8"),
    )
    bank = source / "crates/pinch64-rdp/generated"
    record = (bank / "README.md").read_text(encoding="utf-8")
    inputs = re.search(
        r"slangmosh` at\s+`([0-9a-f]{40})` from paraLLEl-RDP\s+`([0-9a-f]{40})`", record
    )
    recorded = re.search(r"SHA-256 is `([0-9a-f]{64})`", record)
    if not (complete and patch and volk and inputs and recorded):
        raise Failure("could not read a native version or the shader bank record")
    granite, upstream = inputs.groups()
    bank_sha256 = hashlib.sha256((bank / "slangmosh.hpp").read_bytes()).hexdigest()
    if bank_sha256 != recorded[1]:
        raise Failure("crates/pinch64-rdp/generated/README.md does not record the current bank")
    if not VOLK_VERSION.endswith(f".{volk[1]}.0"):
        raise Failure(f"Volk {VOLK_VERSION} does not match VOLK_HEADER_VERSION {volk[1]}")
    exported = (export / "COMMIT").read_text(encoding="utf-8").strip()
    if exported != upstream:
        raise Failure(
            f"the export is paraLLEl-RDP {exported}, but the shader bank record names {upstream}"
        )

    def component(ref, name, version, license_, url, **extra):
        return {
            "type": "library",
            "bom-ref": f"native:{ref}",
            "name": name,
            "version": version,
            "licenses": [{"expression": license_}],
            "externalReferences": [{"type": "vcs", "url": url}],
            **extra,
        }

    return [
        component(
            "parallel-rdp-standalone", "parallel-rdp-standalone", module_commit, "MIT",
            "https://github.com/Themaister/parallel-rdp-standalone",
            description=f"Export of paraLLEl-RDP {upstream}. {patched}",
        ),
        component(
            "granite", "Granite", granite, "MIT", "https://github.com/Themaister/Granite",
            description=f"The Granite files in parallel-rdp-standalone {module_commit}. {patched}",
        ),
        component(
            "vulkan-headers", "Vulkan-Headers", f"{complete[1]}.{complete[2]}.{patch[1]}",
            "Apache-2.0", "https://github.com/KhronosGroup/Vulkan-Headers",
            copyright="Copyright The Khronos Group Inc.",
        ),
        component("volk", "Volk", VOLK_VERSION, "MIT", "https://github.com/zeux/volk"),
        component(
            "shader-bank", "paraLLEl-RDP shader bank", upstream, "MIT",
            "https://github.com/Themaister/parallel-rdp",
            hashes=[{"alg": "SHA-256", "content": bank_sha256}],
            description=f"SPIR-V that Granite's slangmosh at {granite} generated from "
            "paraLLEl-RDP's shaders and Granite's include files, with the patches and "
            "the generation record in crates/pinch64-rdp/generated. Its build tools "
            "contribute no code.",
        ),
    ]


def cyclonedx(
    name, commit, file_name, file_sha256, linked, checksums, natives, rustc, epoch,
    kind="library", *, subject_license="GPL-3.0-or-later",
):
    """A CycloneDX 1.5 SBOM of one packaged binary of type `kind`: the crates
    `linked` into it, the other components in `natives` (linked into it or,
    for the player, deployed beside it) and the Rust standard library.
    Hash the staged sources for local patches instead of a registry archive."""
    components = []
    for (crate, version), (license_, directory, local) in linked:
        if local:
            patch_source = PATCHED_SOURCES.get((crate, version))
            if patch_source is not None:
                components.append({
                    "type": "library",
                    "bom-ref": f"patched:{crate}@{version}",
                    "name": crate,
                    "version": version,
                    "description": f"Pinch64 local patch with SHA-256 of the patched tree in {patch_source}.",
                    "hashes": [{"alg": "SHA-256", "content": source_tree_sha256(directory)}],
                    "licenses": [{"expression": spdx_expression(license_)}],
                    "externalReferences": [{
                        "type": "vcs",
                        "url": f"https://github.com/boburning/pinch64/tree/{commit}/{patch_source}",
                    }],
                })
            continue
        purl = f"pkg:cargo/{crate}@{version.replace('+', '%2B')}"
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
    components += natives
    components.append(
        {
            "type": "library",
            "bom-ref": "rust-std",
            "name": "Rust standard library",
            "version": rustc.split()[1] if rustc.startswith("rustc ") else rustc,
            "description": rustc,
            # Several licenses cover the parts linked in; the package carries them.
            "licenses": [
                {"license": {"name": "See licenses/rust-std/COPYRIGHT-library.html"}}
            ],
        }
    )
    subject = {
        "type": kind,
        "bom-ref": file_name,
        "name": name,
        "version": commit,
        "licenses": [{"expression": subject_license}],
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
        # Every library is linked into the binary or loaded by it, so the
        # graph is flat. Files such as an installer are not dependencies.
        "dependencies": [
            {
                "ref": file_name,
                "dependsOn": [c["bom-ref"] for c in components if c["type"] != "file"],
            }
        ],
    }
    body = json.dumps(bom, sort_keys=True)
    # Derived from the contents rather than random, so the package stays reproducible.
    serial = uuid.uuid5(uuid.NAMESPACE_URL, f"urn:pinch64-sbom:{body}")
    bom = {"serialNumber": f"urn:uuid:{serial}", **bom}
    return (json.dumps(bom, indent=2) + "\n").encode()
