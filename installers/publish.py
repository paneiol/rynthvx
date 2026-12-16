"""Publish only a complete set of GitHub Actions installers."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tomllib


repo = os.environ["GITHUB_REPOSITORY"]
files = {
    "windows-2025": "RynthVX-windows-x86_64.exe",
    "ubuntu-24.04": "RynthVX-linux-x86_64.run",
    "macos-15-intel": "RynthVX-macos-x86_64.pkg",
    "macos-arm64": "RynthVX-macos-arm64.pkg",
}


def api(endpoint, method="GET", **fields):
    result = subprocess.run(
        ["gh", "api", f"repos/{repo}/{endpoint}", "-X", method, *(["--input", "-"] if fields else [])],
        input=json.dumps(fields) if fields else "",
        text=True, check=True, stdout=subprocess.PIPE,
    )
    return json.loads(result.stdout)


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def source():
    run_id = os.environ.get("SOURCE_RUN")
    if not run_id:
        return os.environ["GITHUB_SHA"], os.environ["GITHUB_REF_NAME"]
    require(run_id.isdecimal(), "Invalid workflow run ID")
    run = api(f"actions/runs/{run_id}")
    require(run["path"] == ".github/workflows/release.yml"
            and run["head_repository"]["full_name"] == repo
            and run["head_branch"] == "master"
            and run["event"] == "workflow_dispatch"
            and run["conclusion"] == "success", "Expected a successful master build")
    sha = run["head_sha"]
    manifest = subprocess.check_output([
        "gh", "api", f"repos/{repo}/contents/Cargo.toml?ref={sha}",
        "-H", "Accept: application/vnd.github.raw+json",
    ], text=True)
    return sha, "v" + tomllib.loads(manifest)["package"]["version"]


def main():
    sha, tag = source()
    require(re.fullmatch(r"v\d+\.\d+\.\d+", tag), "Expected vMAJOR.MINOR.PATCH")
    version = tag[1:]
    for manifest in [Path("Cargo.toml"), *Path("crates").glob("rynthv*/Cargo.toml")]:
        package = tomllib.loads(manifest.read_text())["package"]
        require(package["version"] == version, f"{manifest} does not match {tag}")
    paths = [Path("dist", platform, name) for platform, name in files.items()]
    digests = {}
    for path in paths:
        with path.open("rb") as stream:
            header = stream.read(12)
            expected = {".exe": b"MZ", ".pkg": b"xar!", ".run": b"#!/bin/bash"}
            require(header.startswith(expected[path.suffix]), f"Invalid installer {path}")
            stream.seek(0)
            digests[path.name] = "sha256:" + hashlib.file_digest(stream, "sha256").hexdigest()

    title = f"RynthVX {version}"
    releases = api("releases?per_page=100")
    draft = next((r for r in releases if r["tag_name"] == tag), None)
    if draft:
        require(draft["draft"] and draft["target_commitish"] == sha,
                "Release already public or points at another commit")
    else:
        notes = api("releases/generate-notes", "POST", tag_name=tag, target_commitish=sha)
        intro = ("Choose standalone, VST3 (instrument and ARA), or both. Close your DAW first. "
                 "Windows and macOS installers are unsigned. On Linux run "
                 "`bash RynthVX-linux-x86_64.run`.\n\n")
        draft = api("releases", "POST", tag_name=tag, target_commitish=sha,
                    name=title, draft=True, body=intro + notes["body"])

    uploaded = {a["name"]: a["digest"] for a in draft["assets"]}
    for path in paths:
        if uploaded.get(path.name) == digests[path.name]:
            continue
        subprocess.run(["gh", "release", "upload", tag, str(path), "--clobber"], check=True)
    endpoint = f"releases/{draft['id']}"
    assets = api(endpoint)["assets"]
    require({a["name"]: a["digest"] for a in assets if a["state"] == "uploaded"} == digests,
            "Installer set or SHA-256 mismatch")
    release = api(endpoint, "PATCH", tag_name=tag, draft=False, prerelease=False, make_latest="true")
    print(release["html_url"])


if __name__ == "__main__":
    main()
