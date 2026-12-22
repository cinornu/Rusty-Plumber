#!/usr/bin/env python3
"""Create and sign Rusty Plumber's GitHub Releases update metadata."""

import argparse
import datetime
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.parse

NOTES_LIMIT = 16 * 1024
MANIFEST_LIMIT = 128 * 1024
PACKAGE_LIMIT = 256 * 1024 * 1024
GITHUB_RELEASES = "https://github.com/cinornu/Rusty-Plumber/releases/download"
ED25519_SPKI = bytes.fromhex("302a300506032b6570032100")


def openssl_executable():
    configured = os.environ.get("OPENSSL_BIN")
    if configured:
        return configured
    found = shutil.which("openssl")
    if found:
        return found
    if os.name == "nt":
        for key in ("ProgramFiles", "ProgramFiles(x86)"):
            base = os.environ.get(key)
            if not base:
                continue
            for rel in ("Git/usr/bin/openssl.exe", "OpenSSL-Win64/bin/openssl.exe"):
                candidate = pathlib.Path(base) / rel
                if candidate.is_file():
                    return str(candidate)
    return "openssl"


def run_openssl(*args):
    result = subprocess.run([openssl_executable(), *args], check=False, capture_output=True)
    if result.returncode:
        raise ValueError(result.stderr.decode(errors="replace").strip()
                         or result.stdout.decode(errors="replace").strip()
                         or "openssl failed")
    return result.stdout


def public_key_hex(path, public=True):
    args = ["-pubin"] if public else []
    der = run_openssl("pkey", *args, "-in", str(path), "-pubout", "-outform", "DER")
    if len(der) != len(ED25519_SPKI) + 32 or not der.startswith(ED25519_SPKI):
        raise ValueError("Expected an Ed25519 PEM key")
    return der[len(ED25519_SPKI):].hex()


def atomic_write(path, data):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as temp:
        temporary = pathlib.Path(temp.name)
    try:
        temporary.write_bytes(data)
        temporary.replace(path)
    finally:
        temporary.unlink(missing_ok=True)


def disjoint(output, *inputs):
    for input_path in inputs:
        if output.resolve() == input_path.resolve():
            raise ValueError("Output must not overwrite an input file")


def package_entry(argument, base_url):
    try:
        os_name, arch, fmt, path = argument.split(":", 3)
    except ValueError:
        raise ValueError("Package must be OS:ARCH:FORMAT:PATH") from None
    if not all(re.fullmatch(r"[a-zA-Z0-9_-]{1,32}", x) for x in (os_name, arch, fmt)):
        raise ValueError("Invalid package OS, architecture, or format")
    file = pathlib.Path(path)
    name = file.name
    stem = name.split(".", 1)[0].rstrip().upper()
    if (not re.fullmatch(r"[ -~]{1,255}", name) or name.endswith((".", " "))
            or any(char in name for char in '/\\:*?"<>|~%#')
            or re.fullmatch(r"CON|PRN|AUX|NUL|(?:COM|LPT)[0-9]", stem)):
        raise ValueError(f"Unsafe release filename: {name}")
    if fmt == "portable-zip" and file.suffix.lower() != ".zip":
        raise ValueError("Portable ZIP packages must use a .zip filename")
    digest = hashlib.sha256()
    size = 0
    with file.open("rb") as data:
        while (chunk := data.read(1024 * 1024)):
            size += len(chunk)
            if size > PACKAGE_LIMIT:
                raise ValueError(f"Package exceeds 256 MiB: {name}")
            digest.update(chunk)
    if not size:
        raise ValueError(f"Package is empty: {name}")
    return file, {
        "os": os_name, "arch": arch, "format": fmt, "filename": name,
        "url": base_url + "/" + urllib.parse.quote(name),
        "sha256": digest.hexdigest(), "size": size,
    }


def generate(args):
    version = args.version
    if (not re.fullmatch(r"(?:0|[1-9][0-9]{0,19})(?:\.(?:0|[1-9][0-9]{0,19})){2}", version)
            or any(int(part) >= 2**64 for part in version.split("."))):
        raise ValueError("Version must be numeric MAJOR.MINOR.PATCH without leading zeroes")
    base = (args.base_url or f"{GITHUB_RELEASES}/v{version}").rstrip("/")
    url = urllib.parse.urlsplit(base)
    if (not re.fullmatch(r"https://[a-zA-Z0-9.-]+/[^\\?#%]*", base)
            or any(not 33 <= ord(c) <= 126 for c in base)
            or len(url.netloc) > 253
            or not all(re.fullmatch(r"[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?", label)
                       for label in url.netloc.split("."))
            or url.path.startswith("//") or any(part in {".", ".."} for part in url.path.split("/"))
            or (url.netloc.lower() == "github.com" and not base.startswith(GITHUB_RELEASES + "/"))):
        raise ValueError("Base URL must be a trusted HTTPS release asset directory")
    notes = args.notes or ""
    inputs = []
    if args.notes_file:
        inputs.append(args.notes_file)
        with args.notes_file.open("rb") as data:
            notes = data.read(NOTES_LIMIT + 1).decode("utf-8")
    if len(notes.encode()) > NOTES_LIMIT:
        raise ValueError("Release notes exceed 16 KiB")
    packages = []
    targets = set()
    for argument in args.package:
        path, package = package_entry(argument, base)
        inputs.append(path)
        target = tuple(package[key] for key in ("os", "arch", "format"))
        if target in targets:
            raise ValueError("A platform and package format may only be specified once")
        targets.add(target)
        if len(package["url"]) > 4096:
            raise ValueError("Package URL is too long")
        packages.append(package)
    channel = args.channel
    if not re.fullmatch(r"[a-z0-9_-]{1,32}", channel):
        raise ValueError("Channel must match [a-z0-9_-]{1,32}")
    now = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0)
    published_at = now.isoformat().replace("+00:00", "Z")
    if args.expires_at:
        if not re.fullmatch(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z", args.expires_at):
            raise ValueError("expires-at must be UTC RFC3339 YYYY-MM-DDTHH:MM:SSZ")
        exp = datetime.datetime.strptime(args.expires_at, "%Y-%m-%dT%H:%M:%SZ").replace(
            tzinfo=datetime.timezone.utc
        )
        if exp <= now:
            raise ValueError("expires-at must be later than published_at")
        expires_at = args.expires_at
    else:
        if not (1 <= args.expires_days <= 365):
            raise ValueError("expires-days must be between 1 and 365")
        expires_at = (now + datetime.timedelta(days=args.expires_days)).isoformat().replace(
            "+00:00", "Z"
        )
    disjoint(args.out, *inputs)
    manifest = {
        "schema": 1, "channel": channel, "version": version,
        "published_at": published_at, "expires_at": expires_at,
        "notes": notes, "packages": packages,
    }
    data = (json.dumps(manifest, ensure_ascii=False, indent=2) + "\n").encode()
    if len(data) > MANIFEST_LIMIT:
        raise ValueError("Release manifest exceeds 128 KiB")
    atomic_write(args.out, data)


def sign(args):
    disjoint(args.out, args.manifest, args.key)
    public_key_hex(args.key, public=False)
    signature = run_openssl("pkeyutl", "-sign", "-rawin", "-inkey", str(args.key),
                            "-in", str(args.manifest))
    if len(signature) != 64:
        raise ValueError("Unexpected Ed25519 signature length")
    atomic_write(args.out, signature)


def verify(args):
    public_key_hex(args.pubkey)
    with args.sig.open("rb") as file:
        signature = file.read(513)
    if len(signature) > 512:
        raise ValueError("Detached signature exceeds 512 bytes")
    if len(signature) != 64:
        encoded = signature.strip()
        if not re.fullmatch(rb"[0-9a-fA-F]{128}", encoded):
            raise ValueError("Invalid detached Ed25519 signature")
        signature = bytes.fromhex(encoded.decode("ascii"))
    with tempfile.TemporaryDirectory() as folder:
        path = pathlib.Path(folder) / "manifest.sig"
        path.write_bytes(signature)
        run_openssl("pkeyutl", "-verify", "-rawin", "-pubin", "-inkey", str(args.pubkey),
                    "-in", str(args.manifest), "-sigfile", str(path))
    print("Signature verified")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True)
    gen = commands.add_parser("generate")
    gen.add_argument("--version", required=True)
    gen.add_argument("--channel", default="stable")
    expiry = gen.add_mutually_exclusive_group()
    expiry.add_argument("--expires-days", type=int, default=90)
    expiry.add_argument("--expires-at")
    notes = gen.add_mutually_exclusive_group()
    notes.add_argument("--notes")
    notes.add_argument("--notes-file", type=pathlib.Path)
    gen.add_argument("--base-url")
    gen.add_argument("--package", required=True, action="append", metavar="OS:ARCH:FORMAT:PATH")
    gen.add_argument("--out", required=True, type=pathlib.Path)
    gen.set_defaults(action=generate)

    signer = commands.add_parser("sign")
    signer.add_argument("--manifest", required=True, type=pathlib.Path)
    signer.add_argument("--key", required=True, type=pathlib.Path)
    signer.add_argument("--out", required=True, type=pathlib.Path)
    signer.set_defaults(action=sign)

    verifier = commands.add_parser("verify")
    verifier.add_argument("--manifest", required=True, type=pathlib.Path)
    verifier.add_argument("--sig", required=True, type=pathlib.Path)
    verifier.add_argument("--pubkey", required=True, type=pathlib.Path)
    verifier.set_defaults(action=verify)

    pubkey = commands.add_parser("pubkey-hex")
    pubkey_src = pubkey.add_mutually_exclusive_group(required=True)
    pubkey_src.add_argument("--pubkey", type=pathlib.Path)
    pubkey_src.add_argument("--key", type=pathlib.Path)
    pubkey.set_defaults(
        action=lambda args: print(
            public_key_hex(args.pubkey, public=True)
            if args.pubkey
            else public_key_hex(args.key, public=False)
        )
    )

    args = parser.parse_args()
    try:
        args.action(args)
        return 0
    except (OSError, ValueError) as error:
        print(f"release-manifest: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
