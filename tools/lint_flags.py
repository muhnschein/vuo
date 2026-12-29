#!/usr/bin/env python3
import pathlib
import tomllib


def flags(lints):
    found = []
    for tool, prefix in (("rust", ""), ("clippy", "clippy::")):
        for name, setting in lints[tool].items():
            if isinstance(setting, str):
                setting = {"level": setting}
            found.append((setting.get("priority", 0), f"--{setting['level']}={prefix}{name}"))
    return [flag for _, flag in sorted(found, key=lambda lint: lint[0])]


if __name__ == "__main__":
    manifest = pathlib.Path(__file__).resolve().parent.parent / "Cargo.toml"
    print(*flags(tomllib.loads(manifest.read_text())["workspace"]["lints"]))
