"""The tracked list. It lives on the main branch of the repository, in `watch/tracked/`, where the
daily check and the `leopold` commands also find it. The host of the API keeps nothing."""

import base64
import json
import re
import tomllib
import urllib.error

import github
from changes import expand, newest, order, refs

FOLDER = "watch/tracked"
NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]{0,99}")
REPO = re.compile(r"https://github\.com/[A-Za-z0-9-]+/[A-Za-z0-9._-]+")
TEXT = re.compile(r"[A-Za-z0-9._/+@{} -]+")


class Refused(Exception):
    """Something the person can put right. `code` is the HTTP status that says so."""

    def __init__(self, why, code=400):
        super().__init__(why)
        self.code = code


def projects():
    """Every tracked project, by name, as it is on GitHub now."""
    tree = github.call("git/trees/main?recursive=1")["tree"]
    found = {}
    for entry in tree:
        match = re.fullmatch(FOLDER + r"/([^/]+)/(sources|releases)\.toml", entry["path"])
        if match:
            blob = github.call(f"git/blobs/{entry['sha']}")
            text = base64.b64decode(blob["content"]).decode()
            found.setdefault(match[1], {})[match[2]] = text
    return {name: read(name, files) for name, files in sorted(found.items())}


def read(name, files):
    try:
        sources = tomllib.loads(files.get("sources", "")).get("source", [])
        releases = tomllib.loads(files.get("releases", "")).get("release", [])
    except tomllib.TOMLDecodeError as why:
        return {"name": name, "sources": [], "versions": [], "problem": str(why)}
    versions = list(dict.fromkeys(r["version"] for r in releases))
    return {"name": name, "sources": sources, "versions": versions}


def project(name):
    found = projects()
    if name not in found:
        raise Refused(f"There is no tracked project named {name}.", 404)
    return found[name]


def add(given):
    if not isinstance(given, dict):
        raise Refused("Send an object with sources.")
    sources = check(given.get("sources"))
    tagged = next(s["repo"] for s in sources if "tag" in s)
    name = given.get("name") or tagged.rsplit("/", 1)[1].lower()
    if not isinstance(name, str) or not NAME.fullmatch(name):
        raise Refused("A name has only letters, digits, dots, dashes and underscores.")
    now = projects()
    if name.lower() in {n.lower() for n in now}:
        raise Refused(f"A project named {name} is already tracked. Give this one another name.", 409)
    unused(tagged, now)
    save({f"{name}/sources.toml": write(sources)}, f"Track {name}")
    return {"name": name, "sources": sources, "versions": []}


def edit(name, given):
    if not isinstance(given, dict):
        raise Refused("Send an object with sources.")
    now = projects()
    old = now.pop(name, None)
    if old is None:
        raise Refused(f"There is no tracked project named {name}.", 404)
    # Books and websites have no releases to follow, so they are not edited here. They stay as they are.
    books = [s for s in old["sources"] if "file" in s or "site" in s]
    sources = check(given.get("sources"))
    # The page does not show the licence and the credit of a source, so they are kept when it is sent back.
    kept = {s["repo"].lower(): s for s in old["sources"] if "repo" in s}
    for source in sources:
        before = kept.get(source["repo"].lower(), {})
        source.update({k: before[k] for k in ("license", "credit") if k in before and k not in source})
    unused(next(s["repo"] for s in sources if "tag" in s), now)
    sources += books
    if sources != old["sources"]:
        save({f"{name}/sources.toml": write(sources)}, f"Change the sources of {name}")
    return {**old, "sources": sources}


def remove(name):
    project(name)
    tree = github.call("git/trees/main?recursive=1")["tree"]
    inside = [e["path"] for e in tree if e["type"] == "blob"]
    start = f"{FOLDER}/{name}/"
    save(
        {p.removeprefix(FOLDER + "/"): None for p in inside if p.startswith(start)},
        f"Stop tracking {name}",
    )


def unused(repo, now):
    """One repository tracked twice would open two issues for each release."""
    for name, other in now.items():
        if any("tag" in s and s["repo"].lower() == repo.lower() for s in other["sources"]):
            raise Refused(f"{repo} is already tracked as {name}.", 409)


def check(sources):
    """The sources in the form Leopold reads, after a look at each repository. Follows the rules of
    `sources` in src/model.rs."""
    if not isinstance(sources, list) or not sources:
        raise Refused("Give at least one source.")
    clean = []
    for source in sources:
        if not isinstance(source, dict) or not all(
            isinstance(v, str) for k, v in source.items() if v is not None and k != "path"
        ):
            raise Refused("A source is an object whose values are text.")
        path = folders(source.get("path"))
        source = {k: v.strip() for k, v in source.items() if k != "path" and v and v.strip()}
        if extra := source.keys() - {"repo", "tag", "branch", "license", "credit"}:
            raise Refused(f"A source has no {sorted(extra)[0]}.")
        repo = source.get("repo", "").rstrip("/").removesuffix(".git")
        if not REPO.fullmatch(repo):
            raise Refused("An address must look like https://github.com/owner/name.")
        if repo.lower() in {s["repo"].lower() for s in clean}:
            raise Refused(f"{repo} is listed twice.")
        if "tag" in source and "branch" in source:
            raise Refused(f"{repo} needs either a tag or a branch, not both.")
        rule = {k: source[k] for k in ("tag", "branch") if k in source}
        if not all(TEXT.fullmatch(text) for text in rule.values()):
            raise Refused(f"The tag or branch of {repo} holds a character it may not have.")
        rights = {k: source[k] for k in ("license", "credit") if k in source}
        clean.append({"repo": repo, "path": path, **rule, **rights})
    # The code repository may leave its tag out. It is then read from the tags it has.
    if not any("tag" in s for s in clean):
        unnamed = [s for s in clean if "branch" not in s]
        if len(unnamed) != 1:
            raise Refused("One source needs the release tag.")
        unnamed[0]["tag"] = None
    if sum("tag" in s for s in clean) != 1:
        raise Refused("Only one source can have the release tag.")
    clean.sort(key=lambda s: "tag" not in s)
    version = None
    for source in clean:
        found = look(source["repo"])
        if "tag" in source:
            source["tag"] = source["tag"] or guess(source["repo"], found)
            if "{version}" not in source["tag"]:
                raise Refused("A tag must hold {version}, as in v{version}.")
            version = newest(found, source["tag"])
            if version is None:
                raise Refused(f"{source['repo']} has no release tagged like {source['tag']}.")
        elif "branch" not in source:
            raise Refused(f"{source['repo']} needs a branch.")
        elif "refs/heads/" + expand(source["branch"], version) not in found:
            branch = expand(source["branch"], version)
            raise Refused(f"{source['repo']} has no branch named {branch}.")
    return clean


def folders(path):
    """What to read of a repository: one folder or file, or a list of them."""
    several = isinstance(path, list)
    paths = path if several else [path or "."]
    if not paths or not all(isinstance(p, str) for p in paths):
        raise Refused("A folder to read is text, or a list of texts.")
    paths = [p.strip() for p in paths]
    if not several:
        paths = [paths[0] or "."]
    for p in paths:
        # A * stands for any one name, so it is never part of a name.
        plain = all(part == "*" or "*" not in part for part in p.split("/"))
        if p.startswith("/") or ".." in p.split("/") or not plain or not TEXT.fullmatch(p.replace("*", "x")):
            raise Refused("A folder must be inside the repository, such as src, or . for all of it.")
    return paths if several else paths[0]


def look(repo):
    try:
        return refs(repo)
    except urllib.error.HTTPError as why:
        if why.code in (401, 403, 404):
            raise Refused(f"{repo} does not exist or is not public.") from why
        raise


def guess(repo, found):
    fits = {p: newest(found, p) for p in ("v{version}", "{version}")}
    fits = {p: v for p, v in fits.items() if v}
    if not fits:
        raise Refused(f"{repo} has no tags like v1.2.0 or 1.2.0. Say how its release tags look.")
    return max(fits, key=lambda p: order(fits[p]))


def write(sources):
    return "\n".join(
        # A JSON string is also a TOML string.
        "[[source]]\n" + "".join(f"{key} = {json.dumps(value, ensure_ascii=False)}\n" for key, value in source.items())
        for source in sources
    )


def save(files, message):
    """Saves files, or removes those that are None, as one commit on main."""
    parent = github.call("git/ref/heads/main")["object"]["sha"]
    base = github.call(f"git/commits/{parent}")["tree"]["sha"]
    entries = [
        {"path": f"{FOLDER}/{path}", "mode": "100644", "type": "blob"}
        | ({"sha": None} if text is None else {"content": text})
        for path, text in files.items()
    ]
    tree = github.call("git/trees", {"base_tree": base, "tree": entries})["sha"]
    commit = {"message": message, "tree": tree, "parents": [parent]}
    made = github.call("git/commits", commit)["sha"]
    try:
        github.call("git/refs/heads/main", {"sha": made}, "PATCH")
    except urllib.error.HTTPError as why:
        if why.code in (409, 422):
            raise Refused("The list changed at the same moment. Try again.", 409) from why
        raise
