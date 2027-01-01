"""Opens one GitHub issue for each change. GitHub Actions runs this every day."""

import json
import os
import shlex
import sys
import tomllib
import urllib.error

import github
from changes import TRACKED, check

LABEL = "graph-update"
# For projects that are only watched. The `leopold` commands act on the other label, so they leave these alone.
WATCH = "new-version"


def mark(change):
    """The last line of each issue, which GitHub does not show. Programs find an issue by it."""
    facts = {key: change[key] for key in ("repo", "version", "change", "project", "now")}
    return f"<!-- leopold: {json.dumps(facts, separators=(',', ':'))} -->"


def label(change):
    return WATCH if change["change"] == "watch" else LABEL


def title(change):
    name, version = change["project"].capitalize(), change["version"]
    if change["change"] == "watch":
        return f"{name} {version} is out"
    if change["change"] == "new":
        if not change["recorded"]:
            return f"{name} {version} has no graph yet"
        return f"{name} {version} is out: update the graph"
    if change["change"] == "removed":
        return f"{name} {version} lost its release tag"
    return f"{name} {version} now points to commit {change['now'][:12]}"


def start(project, version):
    """How to make the project on a computer that does not have it yet, from its tracked sources."""
    sources = tomllib.loads((TRACKED / project / "sources.toml").read_text())["source"]
    code = next(s for s in sources if "tag" in s)
    docs = next((s for s in sources if "branch" in s), None)
    command = ["leopold", "new", project, code["repo"]]
    options = [("--tag", code["tag"], "v{version}")]
    # A list of paths does not fit in an option.
    fits = all(isinstance(s["path"], str) for s in (code, docs) if s)
    if fits:
        options.append(("--path", code["path"], "src"))
    if docs:
        command.append(docs["repo"])
        options.append(("--branch", docs["branch"], "{major}.x"))
        if fits:
            options.append(("--docs-path", docs["path"], "."))
    for option, value, usual in options:
        if value != usual:
            command += [option, value]
    made = f"```\n{shlex.join(command)}\n```\n\n"
    if not fits or len(sources) > (2 if docs else 1):
        listed = f"https://github.com/{github.repository()}/blob/main/watch/tracked/{project}/sources.toml"
        made += (
            f"This project also reads other things. Replace the `sources.toml` in the new folder with "
            f"[the tracked one]({listed}).\n\n"
        )
    return (
        f"{made}Then run:\n\n```\nleopold {project} {version}\nleopold publish {project}\n"
        f"leopold update {project}\n```\n\n"
    )


def body(change):
    """Written to be enough on its own, because it is read in an email."""
    project, version, repo = change["project"], change["version"], change["repo"]
    name = project.capitalize()
    if change["change"] == "watch":
        return (
            f"{name} {version} was released. {change['reason']}\n\n"
            f"What changed: {repo}/releases\n\n"
            f"Close this issue to hear about the next version of {name}. While it is open, you will hear "
            "about no other."
        )
    if change["change"] == "new":
        source = f"Source: {repo}, commit {change['now']}\n\n"
        skip = "Close this issue to skip this release. You will hear about the next one."
        if change["recorded"]:
            return (
                f"{name} {version} was released. The newest graph you have is {change['recorded']}.\n\n"
                f"To build and publish the new graph, run this from any folder:\n\n"
                f"```\nleopold update {project}\n```\n\n"
                f"It closes this issue when it is done.\n\n"
                f"If {name} is not on this computer yet, start it first:\n\n"
                f"{start(project, version)}{source}{skip}"
            )
        return (
            f"{name} is tracked, and you have no graph of it. Its newest release is {version}.\n\n"
            f"To build one, run this from any folder:\n\n{start(project, version)}"
            f"The last command closes this issue.\n\n{source}{skip}"
        )
    if change["change"] == "removed":
        return (
            f"The release tag of {name} {version} is gone from {repo}. Your graph was built from commit "
            f"{change['recorded']} and still describes that code. There is nothing to rebuild.\n\n"
            "Close this issue once you have seen it."
        )
    return (
        f"The release tag of {name} {version} in {repo} was moved after you built its graph.\n\n"
        f"- Your graph: commit {change['recorded']}\n- The tag now: commit {change['now']}\n\n"
        f"Your graph still describes the earlier code. To build it again from the new commit, delete the "
        f"{version} entries from `releases.toml` in the project's folder, then run:\n\n"
        f"```\nleopold update {project}\n```\n\n"
        "Close this issue to keep the graph you have."
    )


def make_label(call, name):
    try:
        call("labels", {"name": name, "description": "A tracked repository changed"})
    except urllib.error.HTTPError as why:
        if why.code != 422:  # It exists.
            raise


def prompt(changes, call=github.call):
    """Opens an issue for each change that never had one. A closed issue counts as an answer. A project
    that is only watched has one open issue at most, because some release every day."""
    # Only the issues this script opened count, because anyone can open one here.
    page, asked, waiting = 1, "", ""
    while found := call(
        f"issues?state=all&creator=github-actions%5Bbot%5D&per_page=100&page={page}"
    ):
        asked += "\n".join(issue["body"] or "" for issue in found) + "\n"
        for issue in found:
            if issue["state"] == "open" and any(l["name"] == WATCH for l in issue["labels"]):
                waiting += issue["body"] or ""
        page += 1
    new = [
        change
        for change in changes
        if mark(change) not in asked
        and not (change["change"] == "watch" and f'"repo":"{change["repo"]}"' in waiting)
    ]
    for name in sorted({label(change) for change in new}):
        make_label(call, name)
    opened = []
    for change in new:
        # Being assigned is what makes GitHub email a person.
        issue = {
            "title": title(change),
            "body": f"{body(change)}\n\n{mark(change)}",
            "labels": [label(change)],
            "assignees": [os.environ["ASSIGN_TO"]],
        }
        opened.append(call("issues", issue)["html_url"])
    return opened


if __name__ == "__main__":
    report = check()
    for url in prompt(report["changes"]):
        print("Opened", url)
    print(f"Checked {len(report['projects'])}, changes: {len(report['changes'])}")
    if report["problems"]:
        # A failed run is how GitHub tells the owner that a check did not work.
        sys.exit("\n".join(report["problems"]))
