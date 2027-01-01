import base64
import os
import tempfile
import unittest
import urllib.error
from pathlib import Path
from unittest.mock import patch

import app
import changes
import issues
import tracked

REPO = "https://example.com/a"
SOURCE = {"repo": REPO, "tag": "v{version}"}
OLD, NEW = "a" * 40, "b" * 40


def recorded(version):
    return [{"version": version, "repo": REPO, "commit": OLD}]


def line(text):
    return f"{len(text) + 4:04x}{text}".encode()


class Changes(unittest.TestCase):
    def compare(self, version, **tags):
        found = {f"refs/tags/{name}": commit for name, commit in tags.items()}
        return changes.compare("a", SOURCE, recorded(version), found)

    def test_an_annotated_tag_gives_its_commit(self):
        data = (
            line("# service=git-upload-pack\n")
            + b"0000"
            + line(f"{OLD} HEAD\0symref=HEAD:refs/heads/main\n")
            + line(f"{OLD} refs/tags/v1.0\n")
            + line(f"{NEW} refs/tags/v1.0^{{}}\n")
            + b"0000"
        )
        self.assertEqual(changes.read_refs(data), {"HEAD": OLD, "refs/tags/v1.0": NEW})

    def test_a_book_is_passed_over(self):
        releases = recorded("1.0") + [{"version": "1.0", "file": "isbn:1", "sha256": "c" * 64}]
        found = {"refs/tags/v1.0": OLD}
        self.assertEqual(changes.compare("a", SOURCE, releases, found), [])

    def test_nothing_changed(self):
        self.assertEqual(self.compare("1.9.0", **{"v1.9.0": OLD, "v1.8.0": NEW}), [])

    def test_versions_compare_as_numbers_and_betas_do_not_count(self):
        tags = {"v1.9.0": OLD, "v1.10.0": NEW, "v2.0.0-beta.1": NEW, "other-3.0": NEW}
        [change] = self.compare("1.9.0", **tags)
        self.assertEqual((change["change"], change["version"]), ("new", "1.10.0"))

    def test_a_moved_and_a_removed_tag(self):
        self.assertEqual(self.compare("1.0", **{"v1.0": NEW})[0]["change"], "moved")
        self.assertEqual(self.compare("1.0", **{"v0.9": NEW})[0]["change"], "removed")

    def test_one_broken_project_does_not_hide_the_others(self):
        with tempfile.TemporaryDirectory() as folder:
            for name in ["bad", "good"]:
                (Path(folder) / name).mkdir()
            good = Path(folder) / "good"
            (good / "sources.toml").write_text(f'[[source]]\nrepo = "{REPO}"\ntag = "v{{version}}"')
            (good / "releases.toml").write_text("")
            report = changes.check(Path(folder), lambda repo: {"refs/tags/v1.0": NEW})
        self.assertEqual([c["project"] for c in report["changes"]], ["good"])
        self.assertEqual(len(report["problems"]), 1)

    def test_a_project_is_only_watched_until_it_has_a_graph(self):
        with tempfile.TemporaryDirectory() as folder:
            project = Path(folder) / "a"
            project.mkdir()
            (project / "sources.toml").write_text(f'[[source]]\nrepo = "{REPO}"\ntag = "v{{version}}"')
            (project / "watch.toml").write_text('reason = "Not yet."')

            def kinds(found):
                report = changes.check(Path(folder), lambda repo: found)
                self.assertEqual(report["problems"], [])
                return [c["change"] for c in report["changes"]]

            self.assertEqual(kinds({"refs/heads/main": NEW}), [])
            found = {"refs/tags/v1.0": OLD, "refs/tags/v1.1": NEW}
            self.assertEqual(kinds(found), ["watch"])
            release = f'[[release]]\nversion = "1.0"\nrepo = "{REPO}"\ncommit = "{OLD}"'
            (project / "releases.toml").write_text(release)
            self.assertEqual(kinds(found), ["new"])


class Issues(unittest.TestCase):
    def test_each_change_is_asked_once(self):
        change = {
            "project": "a",
            "change": "new",
            "version": "2.0",
            "repo": REPO,
            "recorded": "1.0",
            "now": NEW,
        }
        kept = []

        def call(path, data=None):
            if path == "labels":
                raise urllib.error.HTTPError(path, 422, "exists", None, None)
            if data:
                labels = [{"name": name} for name in data["labels"]]
                kept.append({**data, "labels": labels, "state": "open"})
                return {"html_url": "x"}
            return kept if path.endswith("page=1") else []

        with patch.dict(os.environ, ASSIGN_TO="me"), patch.object(issues, "start", lambda *_: ""):
            self.assertEqual(issues.prompt([change], call), ["x"])
            self.assertEqual(issues.prompt([change], call), [])
            self.assertEqual(kept[0]["assignees"], ["me"])

            # Only watched: the next version waits until the issue is closed.
            first = {**change, "change": "watch", "reason": "Not yet."}
            second = {**first, "version": "3.0"}
            self.assertEqual(issues.prompt([first], call), ["x"])
            self.assertEqual(issues.prompt([second], call), [])
            kept[1]["state"] = "closed"
            self.assertEqual(issues.prompt([first], call), [])
            self.assertEqual(issues.prompt([second], call), ["x"])
            self.assertEqual(kept[2]["labels"], [{"name": issues.WATCH}])

    def test_every_kind_has_words(self):
        for kind, now in [("new", NEW), ("watch", NEW), ("moved", NEW), ("removed", None)]:
            change = dict(project="a", change=kind, version="1", repo=REPO, recorded=OLD, now=now, reason="Not yet.")
            with patch.object(issues, "start", lambda *_: ""):
                self.assertNotIn("None", issues.title(change) + issues.body(change))

    def test_a_project_is_started_from_its_tracked_sources(self):
        code = f'[[source]]\nrepo = "{REPO}"\npath = "src"\ntag = "v{{version}}"\n'
        docs = f'[[source]]\nrepo = "{REPO}-docs"\npath = "."\nbranch = "main"\n'
        with tempfile.TemporaryDirectory() as folder, patch.object(issues, "TRACKED", Path(folder)):
            file = Path(folder) / "a" / "sources.toml"
            file.parent.mkdir()
            for text, command in [
                (code, f"leopold new a {REPO}\n"),
                (code.replace("v{", "{") + docs, f"leopold new a {REPO} {REPO}-docs --tag '{{version}}' --branch main\n"),
            ]:
                file.write_text(text)
                said = issues.start("a", "1.0")
                self.assertIn(command, said)
                self.assertNotIn("other things", said)
            file.write_text(code + '[[source]]\nfile = "isbn:1"\n')
            self.assertIn("other things", issues.start("a", "1.0"))
            file.write_text(code.replace('"src"', '["src", "docs"]'))
            said = issues.start("a", "1.0")
            self.assertIn(f"leopold new a {REPO}\n", said)
            self.assertIn("other things", said)


class Api(unittest.TestCase):
    def test_a_failed_check_is_not_kept(self):
        for problems, kept in [([], True), (["a: no"], False)]:
            report = {"projects": [], "changes": [], "problems": problems}
            with patch.object(app, "check", lambda: report):
                answer = app.app.test_client().get("/")
            self.assertEqual(answer.json, report)
            self.assertEqual("s-maxage" in answer.headers["Cache-Control"], kept)


PASSWORD = "a long enough password"


class GitHub:
    """Just enough of GitHub's API to hold one branch."""

    def __init__(self, files):
        self.files, self.trees, self.messages = files, {}, []

    def __call__(self, path, data=None, method=None):
        if path.startswith("git/trees/main"):
            return {"tree": [{"path": p, "type": "blob", "sha": p} for p in self.files]}
        if path.startswith("git/blobs/"):
            text = self.files[path.removeprefix("git/blobs/")]
            return {"content": base64.b64encode(text.encode()).decode()}
        if path == "git/ref/heads/main":
            return {"object": {"sha": "head"}}
        if path == "git/commits/head":
            return {"tree": {"sha": "base"}}
        if path == "git/trees":
            self.next = dict(self.files)
            for entry in data["tree"]:
                self.next[entry["path"]] = entry.get("content")
            return {"sha": "tree"}
        if path == "git/commits":
            self.messages.append(data["message"])
            return {"sha": "commit"}
        if path == "git/refs/heads/main" and method == "PATCH":
            self.files = {p: text for p, text in self.next.items() if text is not None}
            return {}
        raise AssertionError(path)


class Admin(unittest.TestCase):
    CODE, DOCS = "https://github.com/a/code", "https://github.com/a/docs"

    def setUp(self):
        self.github = GitHub({"README.md": "x"})
        found = {
            self.CODE: {"refs/tags/v2.1.0": NEW, "refs/tags/v2.0.0": OLD},
            self.DOCS: {"refs/heads/2.x": NEW},
            "https://github.com/a/plain": {"refs/heads/main": NEW},
        }
        for change in [
            patch.dict(os.environ, ADMIN_PASSWORD=PASSWORD, GITHUB_TOKEN="t"),
            patch("github.call", self.github),
            patch.object(tracked, "refs", found.__getitem__),
        ]:
            change.start()
            self.addCleanup(change.stop)
        self.client = app.app.test_client()

    def ask(self, method, path, data=None, password=PASSWORD):
        return self.client.open(path, method=method, json=data, auth=("mary", password))

    def test_everything_but_the_changes_needs_the_password(self):
        for method, path in [
            ("GET", "/admin"),
            ("GET", "/projects"),
            ("POST", "/projects"),
            ("GET", "/projects/a"),
            ("PUT", "/projects/a"),
            ("DELETE", "/projects/a"),
            ("GET", "/nothing"),
        ]:
            self.assertEqual(self.client.open(path, method=method).status_code, 401, path)
            self.assertEqual(self.ask(method, path, password="wrong").status_code, 401, path)
        for short in ["", "short"]:
            with patch.dict(os.environ, ADMIN_PASSWORD=short):
                self.assertEqual(self.ask("GET", "/projects", password=short).status_code, 503)

    def test_add_view_edit_and_remove(self):
        answer = self.ask("POST", "/projects", {"sources": [{"repo": self.CODE + ".git"}]})
        self.assertEqual(answer.status_code, 201)
        code = {"repo": self.CODE, "path": ".", "tag": "v{version}"}
        self.assertEqual(answer.json, {"name": "code", "sources": [code], "versions": []})
        self.assertEqual(self.ask("GET", "/projects").json, {"projects": [answer.json]})

        docs = {"repo": self.DOCS, "path": ".", "branch": "{major}.x"}
        answer = self.ask("PUT", "/projects/code", {"sources": [docs, {**code, "path": "src"}]})
        self.assertEqual(answer.status_code, 200)
        self.assertEqual(self.ask("GET", "/projects/code").json["sources"][1], docs)

        several = {**code, "path": ["src", "packages/*/src", "README.md"]}
        answer = self.ask("PUT", "/projects/code", {"sources": [several]})
        self.assertEqual(answer.status_code, 200)
        self.assertEqual(self.ask("GET", "/projects/code").json["sources"], [several])

        book = {"file": "isbn:9781484200773"}
        site = {"site": "https://example.com/docs/"}
        self.github.files["watch/tracked/code/sources.toml"] += (
            f'\n[[source]]\nfile = "{book["file"]}"\n\n[[source]]\nsite = "{site["site"]}"\n'
        )
        answer = self.ask("PUT", "/projects/code", {"sources": [code]})
        self.assertEqual(answer.json["sources"], [code, book, site])
        self.assertEqual(self.ask("GET", "/projects/code").json["sources"], [code, book, site])

        rights = {"license": "MIT", "credit": "Zoë\nand others"}
        self.ask("PUT", "/projects/code", {"sources": [{**code, **rights}]})
        answer = self.ask("PUT", "/projects/code", {"sources": [{**code, "path": "src"}]})
        kept = {**code, "path": "src", **rights}
        self.assertEqual(self.ask("GET", "/projects/code").json["sources"], [kept, book, site])

        self.github.files["watch/tracked/code/releases.toml"] = ""
        self.assertEqual(self.ask("DELETE", "/projects/code").status_code, 204)
        self.assertEqual(self.github.files, {"README.md": "x"})
        self.assertEqual(self.ask("GET", "/projects/code").status_code, 404)
        self.assertEqual(len(self.github.messages), 7)

    def test_what_is_refused(self):
        self.ask("POST", "/projects", {"sources": [{"repo": self.CODE}]})
        plain = "https://github.com/a/plain"
        for code, data in [
            (409, {"sources": [{"repo": self.CODE}], "name": "other"}),
            (400, {"sources": [{"repo": "https://example.com/a/b"}]}),
            (400, {"sources": [{"repo": "https://github.com/a/b?c"}]}),
            (400, {"sources": [{"repo": plain}]}),
            (400, {"sources": [{"repo": plain, "tag": 'v{version}"\nx = "'}]}),
            (400, {"sources": [{"repo": plain, "path": "../x"}]}),
            (400, {"sources": [{"repo": self.DOCS, "path": []}]}),
            (400, {"sources": [{"repo": self.DOCS, "path": ["src", "../x"]}]}),
            (400, {"sources": [{"repo": self.DOCS, "path": ["src", 3]}]}),
            (400, {"sources": [{"repo": self.CODE}, {"repo": self.DOCS, "branch": "9.x"}]}),
            (400, {"sources": [{"repo": self.CODE}], "name": "../x"}),
            (400, {"sources": []}),
            (400, []),
        ]:
            self.assertEqual(self.ask("POST", "/projects", data).status_code, code, data)
        form = self.client.post("/projects", data={"a": "b"}, auth=("mary", PASSWORD))
        self.assertEqual(form.status_code, 415)
        self.assertEqual(len(self.github.messages), 1)


if __name__ == "__main__":
    unittest.main()
