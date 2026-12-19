#!/usr/bin/env python3
"""Write cargo-sources.json for flatpak-builder from Cargo.lock.

Every crate from crates.io becomes an archive source unpacked into
cargo/vendor/<name>-<version>, plus the .cargo-checksum.json cargo expects
and a .cargo/config.toml that points cargo at the vendored copies, so the
build works offline inside the Flatpak sandbox.

    python3 flatpak/gen-cargo-sources.py Cargo.lock > flatpak/cargo-sources.json
"""
import json
import sys
import tomllib

REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


def main(lock_path):
    with open(lock_path, "rb") as f:
        lock = tomllib.load(f)
    sources = []
    for pkg in lock["package"]:
        source = pkg.get("source")
        if source is None:
            continue  # the app itself
        if source != REGISTRY:
            sys.exit(f"unsupported source for {pkg['name']}: {source}")
        name, version, checksum = pkg["name"], pkg["version"], pkg["checksum"]
        dest = f"cargo/vendor/{name}-{version}"
        sources.append(
            {
                "type": "archive",
                "archive-type": "tar-gzip",
                "url": f"https://static.crates.io/crates/{name}/{name}-{version}.crate",
                "sha256": checksum,
                "dest": dest,
            }
        )
        sources.append(
            {
                "type": "inline",
                "contents": json.dumps({"package": checksum, "files": {}}),
                "dest": dest,
                "dest-filename": ".cargo-checksum.json",
            }
        )
    sources.append(
        {
            "type": "inline",
            "contents": '[source.vendored-sources]\ndirectory = "cargo/vendor"\n\n'
            '[source.crates-io]\nreplace-with = "vendored-sources"\n',
            "dest": "cargo",
            "dest-filename": "config",
        }
    )
    json.dump(sources, sys.stdout, indent=2)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "Cargo.lock")
