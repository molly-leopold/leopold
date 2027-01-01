"""Compares the releases Leopold has recorded with what their repositories hold now."""

import re
import tomllib
import urllib.request
from pathlib import Path

TRACKED = Path(__file__).parent / "tracked"


def refs(repo):
    """Every branch and tag of a public repository, with its commit. Asks the way git does, so it
    needs no git program and no account."""
    request = urllib.request.Request(
        f"{repo.removesuffix('/')}/info/refs?service=git-upload-pack",
        headers={"User-Agent": "git/leopold-watch"},
    )
    with urllib.request.urlopen(request, timeout=30) as answer:
        return read_refs(answer.read())


def read_refs(data):
    """Reads git's list of refs. Each line starts with its own length as four hex digits."""
    found, at = {}, 0
    while at < len(data):
        size = int(data[at : at + 4], 16)
        line = data[at + 4 : at + size]
        at += max(size, 4)
        if size > 4 and not line.startswith(b"#"):
            commit, name = line.split(b"\0")[0].decode().strip().split(" ", 1)
            # A signed or annotated tag is listed twice. The `^{}` line, which comes second, has the commit.
            found[name.removesuffix("^{}")] = commit
    if not found:
        raise ValueError("The repository lists no branches or tags.")
    return found


def expand(pattern, version):
    """The same rule as `expand` in src/model.rs."""
    return pattern.replace("{version}", version).replace("{major}", version.split(".")[0])


def order(version):
    return [int(part) for part in version.split(".")]


def newest(names, pattern):
    """The highest finished version among the tags. Betas and release candidates do not count."""
    shape = re.escape(pattern)
    shape = shape.replace(re.escape("{version}"), r"(\d+(?:\.\d+)*)", 1)
    shape = shape.replace(re.escape("{version}"), r"\d+(?:\.\d+)*")
    shape = shape.replace(re.escape("{major}"), r"\d+")
    versions = []
    for name in names:
        match = re.fullmatch("refs/tags/" + shape, name)
        if match and "refs/tags/" + expand(pattern, match[1]) == name:
            versions.append(match[1])
    return max(versions, key=order, default=None)


def compare(project, source, releases, found):
    """What changed in the source that carries a project's release tags."""
    repo, pattern = source["repo"], source["tag"]
    recorded = {r["version"]: r["commit"] for r in releases if r.get("repo") == repo}
    changes = []
    for version, commit in recorded.items():
        now = found.get("refs/tags/" + expand(pattern, version))
        if now != commit:
            changes.append(
                {
                    "project": project,
                    "change": "moved" if now else "removed",
                    "version": version,
                    "repo": repo,
                    "recorded": commit,
                    "now": now,
                }
            )
    finished = [v for v in recorded if re.fullmatch(r"\d+(\.\d+)*", v)]
    have = max(finished, key=order, default=None)
    latest = newest(found, pattern)
    if latest and (have is None or order(latest) > order(have)):
        changes.append(
            {
                "project": project,
                "change": "new",
                "version": latest,
                "repo": repo,
                "recorded": have,
                "now": found["refs/tags/" + expand(pattern, latest)],
            }
        )
    return changes


def check(tracked=TRACKED, refs=refs):
    """Checks every tracked project. One that cannot be checked never hides the others."""
    report = {"projects": [], "changes": [], "problems": []}
    for folder in sorted(p for p in tracked.iterdir() if p.is_dir()):
        report["projects"].append(folder.name)
        try:
            sources = tomllib.loads((folder / "sources.toml").read_text())["source"]
            # A project added on the admin page has no releases until its first graph is built.
            releases = folder / "releases.toml"
            releases = tomllib.loads(releases.read_text()) if releases.exists() else {}
            source = next(s for s in sources if "tag" in s)
            changes = compare(folder.name, source, releases.get("release", []), refs(source["repo"]))
            # A project with this file is only watched, until it has a graph.
            only = folder / "watch.toml"
            if only.exists() and not releases.get("release"):
                reason = tomllib.loads(only.read_text())["reason"]
                changes = [{**change, "change": "watch", "reason": reason} for change in changes]
            report["changes"] += changes
        except StopIteration:
            report["problems"].append(f"{folder.name}: no source in sources.toml has a tag.")
        except (OSError, ValueError, KeyError) as why:
            report["problems"].append(f"{folder.name}: {type(why).__name__}: {why}")
    return report
