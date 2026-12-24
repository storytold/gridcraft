#!/usr/bin/env python3
"""Verify the pinned SDK source against its checksum-verified crates.io archive."""
import argparse
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import subprocess
import tarfile
import tempfile
import urllib.request


def normalized(data):
    return data.replace(b"\r\n", b"\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--crate", type=Path, help="Previously downloaded original .crate archive")
    parser.add_argument("--fork", type=Path, required=True, help="Checkout of the pinned SDK Git revision")
    parser.add_argument("--project", type=Path, default=Path(__file__).resolve().parent.parent,
                        help="Project containing vendor/upstream.json and the complete patch")
    args = parser.parse_args()
    root = args.project.resolve()
    meta = json.loads((root / "vendor/upstream.json").read_text())
    if args.crate:
        archive = args.crate.read_bytes()
    else:
        with urllib.request.urlopen(meta["url"], timeout=60) as response:
            archive = response.read()
    if hashlib.sha256(archive).hexdigest() != meta["sha256"]:
        raise ValueError("WinSafe archive SHA-256 differs from vendor/upstream.json")
    fork = args.fork.resolve()
    actual_rev = subprocess.check_output(["git", "-C", str(fork), "rev-parse", "HEAD"], text=True).strip()
    if actual_rev != meta["fork"]["rev"]:
        raise ValueError("SDK checkout is not at the pinned fork revision")
    files = {}
    prefix = f'winsafe-{meta["version"]}'
    with tarfile.open(fileobj=io.BytesIO(archive), mode="r:gz") as tar:
        for member in tar:
            if not member.isfile():
                continue
            parts = PurePosixPath(member.name).parts
            if not parts or parts[0] != prefix or ".." in parts:
                raise ValueError("unexpected archive path")
            stream = tar.extractfile(member)
            if stream is None:
                raise ValueError("missing archive file")
            files[PurePosixPath(*parts[1:]).as_posix()] = normalized(stream.read())
    archive_commit = json.loads(files[".cargo_vcs_info.json"])["git"]["sha1"]
    if archive_commit != meta["upstreamGitCommit"]:
        raise ValueError("upstream Git attribution differs from the archive's VCS metadata")
    source = {name: data for name, data in files.items() if name.startswith("src/")}
    actual = {p.relative_to(fork).as_posix(): normalized(p.read_bytes()) for p in (fork / "src").rglob("*") if p.is_file()}
    if source.keys() != actual.keys():
        raise ValueError("SDK source paths differ from the complete original archive")
    changed = sorted(name for name in source if source[name] != actual[name])
    if changed != sorted(meta["modifiedFiles"]):
        raise ValueError(f"modifiedFiles does not match the complete source comparison: {changed}")
    if files["Cargo.toml.orig"] != normalized((fork / "Cargo.toml").read_bytes()):
        raise ValueError("SDK Git manifest differs from the original crate manifest")
    if files["LICENSE.md"] != normalized((fork / "LICENSE.md").read_bytes()):
        raise ValueError("SDK licence differs from the original archive")
    with tempfile.TemporaryDirectory(prefix="winsafe-provenance-") as temporary:
        extracted = Path(temporary)
        for name, data in files.items():
            path = extracted / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        subprocess.run(["git", "apply", "--unidiff-zero", str(root / "vendor/winsafe-gridcraft.patch")], cwd=extracted, check=True)
        for name, expected in actual.items():
            if (extracted / name).read_bytes() != expected:
                raise ValueError(f"complete patch does not reproduce the pinned SDK: {name}")
    print(f"WinSafe: SHA-256 verified; all {len(source)} source files checked; {len(changed)} modified files; patch reproduces the pinned SDK.")


if __name__ == "__main__":
    main()
