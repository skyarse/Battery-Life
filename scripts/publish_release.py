"""Publish the scanned Battery Life packages from the serialized release job."""

import hashlib
import http.client
import json
import os
import re
import sys
import time
from email.utils import parsedate_to_datetime
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import urlopen


class Retry(Exception):
    def __init__(self, message, after=None):
        super().__init__(message)
        self.after = after


def require(condition, message):
    if not condition:
        raise ValueError(message)


def delay(header):
    if not header:
        return 0
    if header.isdecimal():
        return int(header)
    return parsedate_to_datetime(header).timestamp() - time.time()


def check_status(status, after):
    if status in (408, 429) or 500 <= status < 600 or (status == 403 and after):
        raise Retry(f"GitHub HTTP {status}", after)
    require(200 <= status < 300, f"Unexpected GitHub HTTP {status}")


def api(repo, method, path, data=None):
    upload = isinstance(data, bytes)
    host = "uploads.github.com" if upload else "api.github.com"
    headers = {
        "Authorization": "Bearer " + os.environ["GH_TOKEN"],
        "User-Agent": "Battery-Life-release",
        "Accept": "application/vnd.github+json",
    }
    if upload:
        headers["Content-Type"] = "application/octet-stream"
    elif data is not None:
        headers["Content-Type"] = "application/json"
        data = json.dumps(data).encode()
    conn = http.client.HTTPSConnection(host, timeout=30)
    try:
        conn.request(method, f"/repos/{repo}/{path}", data, headers)
        response = conn.getresponse()
        check_status(response.status, response.getheader("Retry-After"))
        return json.loads(response.read())
    except (OSError, http.client.HTTPException) as exc:
        raise Retry("GitHub connection interrupted") from exc
    finally:
        conn.close()


def verify_download(url, digest):
    try:
        with urlopen(url, timeout=30) as response:
            actual = hashlib.file_digest(response, "sha256").hexdigest()
    except HTTPError as exc:
        check_status(exc.code, exc.headers.get("Retry-After"))
    except (OSError, http.client.HTTPException) as exc:
        raise Retry("Download interrupted") from exc
    require(actual == digest, "Downloaded asset does not match the scanned release")


def version(tag):
    return tuple(map(int, tag[1:].split(".")))


def sha(data):
    return hashlib.sha256(data).hexdigest()


class Release:
    def __init__(self):
        env = os.environ
        self.repo = env["GH_REPO"]
        self.target = env["TARGET_SHA"]
        self.tag = env["RELEASE_TAG"]
        self.title = f"Battery Life {self.tag}"
        self.draft_title = self.title + " (run " + env["GITHUB_RUN_ID"] + ")"
        self.expires = int(env["VALID_UNTIL"])
        self.deadline = time.monotonic() + 210
        self.release_id = None
        self.uploaded = set()
        self.published = False
        self.last_method = None
        require(re.fullmatch(r"[\w.-]+/[\w.-]+", self.repo), "Invalid repository")
        require(re.fullmatch(r"[0-9a-f]{40}", self.target), "Invalid target commit")
        require(re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", self.tag)
                and self.tag == "v" + env["RELEASE_VERSION"], "Invalid release version")
        require(env["RELEASE_MODE"] in ("weekly", "manual"), "Invalid release mode")

        app = "Battery-Life-x86_64.AppImage"
        bundle = f"Battery-Life-{self.tag[1:]}-x86_64.flatpak"
        packages = [app, app + ".zsync", bundle]
        self.files = packages + [app + ".sha256", "SHA256SUMS"]
        self.hashes = {name: sha(self.read(name)) for name in self.files}
        lines = [f"{self.hashes[name]}  {name}\n" for name in packages]
        require(self.read(app + ".sha256") == lines[0].encode()
                and self.read("SHA256SUMS") == "".join(lines).encode(), "Invalid checksum files")
        # Use the same package fingerprint as the pinned Trivy action.
        records = sorted((name, self.hashes[name]) for name in (app, bundle))
        require(sha(json.dumps(records).encode()) == env["SCAN_DIGEST"], "Packages differ from scan")
        notes = Path("release-notes/next.md")
        self.notes = {"generate_release_notes": True}
        if env["RELEASE_MODE"] == "manual" and notes.is_file() and notes.stat().st_size:
            self.notes = {"body": self.read(notes).decode()}

    @staticmethod
    def read(name):
        path = Path(name)
        require(path.is_file() and not path.is_symlink() and path.stat().st_size, f"Invalid {name}")
        return path.read_bytes()

    def request(self, method, path, data=None):
        if method != "GET":
            # A file already uploaded to the draft could change during a later upload.
            for name, digest in self.hashes.items():
                require(sha(self.read(name)) == digest, f"Local asset changed: {name}")
            require(time.time() < self.expires, "Trivy scan expired, rescan before publishing")
        require(time.monotonic() < self.deadline, "Release recovery deadline reached")
        self.last_method = method
        return api(self.repo, method, path, data)

    def pages(self, path):
        page = 1
        while True:
            rows = self.request("GET", f"{path}?per_page=100&page={page}")
            require(isinstance(rows, list), f"Invalid {path} response")
            yield from rows
            if len(rows) < 100:
                return
            page += 1

    def tags(self):
        tags = {row["name"]: row["commit"]["sha"] for row in self.pages("tags")
                if re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", row["name"])}
        if self.tag in tags:
            require(tags[self.tag] == self.target, "Tag points to a different commit")
        latest = max(tags, key=version, default=None)
        if latest and latest != self.tag:
            if version(latest) > version(self.tag):
                return False
            result = self.request("GET", f"compare/{latest}...{self.target}")
            require(result["status"] in ("ahead", "behind", "identical", "diverged"),
                    "Cannot determine commit order")
            return result["status"] == "ahead"
        return True

    def inspect(self, release):
        require(release["tag_name"] == self.tag and release["target_commitish"] == self.target
                and release["prerelease"] is False, "Release target or channel conflict")
        require(type(release["id"]) is int and release["id"] > 0
                and self.release_id in (None, release["id"]), "Release identity changed")
        self.release_id = release["id"]
        draft = release["draft"]
        require(draft is True or draft is False, "Invalid release state")
        require(release["name"] == (self.draft_title if draft else self.title),
                "Unrelated draft or release")
        present = set()
        for asset in release["assets"]:
            name = asset["name"]
            require(name in self.hashes and name not in present and asset["state"] == "uploaded"
                    and asset["digest"] == "sha256:" + self.hashes[name], "Release asset conflict")
            present.add(name)
        require(self.uploaded <= present, "Previously confirmed assets are missing")
        self.uploaded = present
        if not draft:
            require(present == self.hashes.keys(), "Published release is incomplete")
            self.published = True

    def reconcile(self):
        # A failed write may have succeeded. Refresh state before deciding what is missing.
        if not self.tags():
            require(self.release_id is None, "A newer release superseded this draft")
            print("Skipping obsolete release", self.tag)
            return
        matches = [r for r in self.pages("releases")
                   if r["tag_name"] == self.tag or r["name"] == self.draft_title]
        require(len(matches) <= 1, "Several releases match the tag")
        if matches:
            self.inspect(matches[0])
        else:
            require(self.release_id is None, "Previously confirmed draft disappeared")
            draft = self.request("POST", "releases", {
                "tag_name": self.tag, "target_commitish": self.target, "draft": True,
                "name": self.draft_title, **self.notes,
            })
            self.inspect(draft)

        if not self.published:
            path = f"releases/{self.release_id}"
            for name in self.files:
                if name in self.uploaded:
                    continue
                data = self.read(name)
                require(sha(data) == self.hashes[name], f"Local asset changed: {name}")
                asset = self.request("POST", f"{path}/assets?name={name}", data)
                require(asset["name"] == name and asset["state"] == "uploaded"
                        and asset["digest"] == "sha256:" + self.hashes[name],
                        "Upload could not be verified")
                self.uploaded.add(name)
            self.inspect(self.request("GET", path))
            require(self.tags(), "A newer release superseded this draft")
            if not self.published:
                self.request("PATCH", path, {"draft": False, "make_latest": "true", "name": self.title})
                self.published = True
        self.verify_published()

    def verify_published(self):
        # Only reads are allowed after publication, even if a download fails.
        latest = self.request("GET", "releases/latest")
        require(latest["draft"] is False and latest["id"] == self.release_id,
                "Cannot verify the latest release")
        self.inspect(latest)
        commit = self.request("GET", f"commits/{self.tag}")
        require(commit["sha"] == self.target, "Published tag points to another commit")
        for name, digest in self.hashes.items():
            require(time.monotonic() < self.deadline, "Download verification deadline reached")
            verify_download(f"https://github.com/{self.repo}/releases/latest/download/{name}", digest)
        print(f"Verified {self.tag} at {self.target} and all {len(self.files)} downloads")

    def publish(self):
        for attempt in range(4):
            try:
                return self.verify_published() if self.published else self.reconcile()
            except Retry as exc:
                wait = max(2 ** (attempt + 1), delay(exc.after))
                if time.monotonic() + wait >= self.deadline:
                    raise
                if attempt == 3 and self.last_method != "PATCH":
                    raise
                print(f"{exc}. Rechecking GitHub in {wait:g}s.")
                time.sleep(wait)
                if attempt == 3:
                    # Even the final PATCH may have succeeded. Never write again.
                    return self.verify_published()


if __name__ == "__main__":
    release = None
    try:
        release = Release()
        release.publish()
    except (ValueError, KeyError, TypeError, OSError, Retry) as exc:
        if release and release.published:
            print("Release published, but verification is incomplete.", file=sys.stderr)
        sys.exit(f"Release stopped: {exc}")
