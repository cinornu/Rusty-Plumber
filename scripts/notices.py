"""Regenerate the offline third-party notices from locked Cargo sources."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tarfile
from tempfile import TemporaryDirectory

root = Path(__file__).resolve().parents[1]
os.chdir(root)
local = root / ".local-tools"
if (local / "cargo/bin/cargo").exists():
    os.environ.update(CARGO_HOME=str(local / "cargo"), RUSTUP_HOME=str(local / "rustup"),
                      PATH=str(local / "cargo/bin") + os.pathsep + os.environ["PATH"])
args = argparse.ArgumentParser()
args.add_argument("--check", action="store_true")
args.add_argument("--archive", action="store_true")
options = args.parse_args()
data = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--format-version", "1"]))
packages = [p for p in data["packages"] if p["id"] != data["resolve"]["root"]]
notices = {}
index = []
fallback = Path("assets/licenses/Apache-2.0.txt")
for p in sorted(packages, key=lambda p: (p["name"], p["version"])):
    name = p["name"] + " " + p["version"]
    directory = Path(p["manifest_path"]).parent
    if not p["license"] or not p["repository"] or not (p["source"] or "").startswith("registry+"):
        raise SystemExit(f"출처와 라이선스를 직접 확인하세요. {name}")
    files = sorted(f for f in directory.rglob("*") if f.is_file() and (
        f.name.upper().startswith(("COPYING", "LICENSE", "NOTICE", "LICENCE", "UNLICENSE", "COPYRIGHT"))
        or f.parent.name == "LICENSES"))
    if (directory / "AUTHORS").is_file():
        files.append(directory / "AUTHORS")
    if not files:
        if "Apache-2.0" not in p["license"].split():
            raise SystemExit(f"라이선스 원문이 필요합니다. {name}")
        files = [fallback]
    refs = []
    for f in files:
        body = f.read_text(encoding="utf-8-sig").strip("\n")
        record = notices.setdefault(body, len(notices) + 1)
        label = "Apache-2.0 (standard text)" if f == fallback else f.relative_to(directory).as_posix()
        refs.append(f"[{record}] {label}")
    credits = set()
    if files == [fallback]:
        for file in directory.rglob("*.rs"):
            for line in file.read_text(encoding="utf-8").splitlines():
                if line.startswith(("// Copyright ", "// SPDX-FileCopyrightText:")):
                    credits.add(line[3:].strip())
    index.append("\n".join([name + "  |  " + p["license"], p["repository"],
                            *sorted(credits), "  ".join(refs)]))

text = "Rusty Plumber · Cargo.lock · " + str(len(index)) + " packages\n"
text += "Includes build and platform dependencies. See the numbered notices below.\n\n"
text += "\n\n".join(index) + "\n"
for body, number in notices.items():
    text += f"\n========== [{number}] ==========\n{body}\n"
output = Path("assets/licenses/rust-notices.txt")
if options.check or options.archive:
    if not output.exists() or output.read_text(encoding="utf-8") != text:
        raise SystemExit("고지 갱신이 필요합니다. python3 scripts/notices.py")
else:
    output.write_bytes(text.encode("utf-8"))
print(f"{len(index)} packages, {len(notices)} distinct notices")

if options.archive:
    (root / "target").mkdir(exist_ok=True)
    with TemporaryDirectory(dir=root / "target") as folder:
        stage = Path(folder)
        vendor = stage / "vendor"
        config = stage / "config.toml"
        subprocess.run(["cargo", "vendor", "--quiet", "--locked", "--versioned-dirs", str(vendor)],
                       stdout=subprocess.DEVNULL, check=True)
        for p in packages:
            if not (vendor / (p["name"] + "-" + p["version"]) / ".cargo-checksum.json").is_file():
                raise SystemExit("의존성 소스 누락 " + p["name"])
        config.write_text('[source.crates-io]\nreplace-with = "vendored"\n'
                          '[source.vendored]\ndirectory = "vendor"\n', encoding="utf-8")
        archive = stage / "rusty-plumber-source.tar.gz"
        with tarfile.open(archive, "w:gz", compresslevel=4) as tar:
            def check_not_private(rel_name):
                parts = Path(rel_name).parts
                if parts and parts[0] == "rusty-plumber":
                    parts = parts[1:]
                if parts and parts[0] == "vendor":
                    return
                if any(
                    part in ("AGENTS", ".openclaw", ".local-tools", ".git")
                    or part.startswith("AGENTS.")
                    for part in parts
                ):
                    raise SystemExit("제외 대상: " + rel_name)

            def anonymous(info):
                check_not_private(info.name)
                if info.issym() or info.islnk():
                    raise SystemExit("심볼릭/하드 링크 제외: " + info.name)
                info.uid = info.gid = 0
                info.uname = info.gname = ""
                return info

            def add(path, name):
                path = Path(path)
                check_not_private(name)
                if (any(part.is_symlink() for part in (path, *path.parents))
                        or (path != vendor and not path.is_file())):
                    raise SystemExit("제외 대상: " + name)
                if path == vendor:
                    for dirpath, dirnames, filenames in os.walk(vendor, followlinks=False):
                        for entry in (*dirnames, *filenames):
                            full = Path(dirpath) / entry
                            rel = full.relative_to(stage).as_posix()
                            if full.is_symlink():
                                raise SystemExit("vendor 심볼릭 링크 제외: " + rel)
                tar.add(path, "rusty-plumber/" + name, filter=anonymous)

            tracked = subprocess.check_output(["git", "ls-files", "-z"]).split(b"\0")
            for raw in sorted(p.decode("utf-8") for p in tracked if p):
                add(raw, raw)
            add(config, ".cargo/config.toml")
            add(vendor, "vendor")
        archive.replace(root / "target" / archive.name)
        print("target/" + archive.name)
