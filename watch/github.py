"""Calls to GitHub's API for the repository that holds the tracked list and the issues."""

import json
import os
import urllib.request


def repository():
    return os.environ.get("GITHUB_REPOSITORY", "molly-leopold/leopold")


def call(path, data=None, method=None):
    request = urllib.request.Request(
        f"{os.environ.get('GITHUB_API_URL', 'https://api.github.com')}/repos/{repository()}/{path}",
        data=json.dumps(data).encode() if data else None,
        method=method,
        headers={
            "Authorization": f"Bearer {os.environ['GITHUB_TOKEN']}",
            "Accept": "application/vnd.github+json",
            "Content-Type": "application/json",
        },
    )
    with urllib.request.urlopen(request, timeout=30) as answer:
        return json.load(answer)
