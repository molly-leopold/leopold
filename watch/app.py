"""The API and the admin page.

`GET /` answers with what changed in the tracked repositories, and is open to anyone. Everything else
needs the password."""

import hmac
import os
import urllib.error
from pathlib import Path

from flask import Flask, jsonify, request
from werkzeug.exceptions import HTTPException

import tracked
from changes import check

app = Flask(__name__)
app.json.sort_keys = False
PAGE = Path(__file__).parent / "admin.html"


@app.before_request
def sign_in():
    if request.endpoint == "changes":
        return None
    password = os.environ.get("ADMIN_PASSWORD", "")
    if len(password) < 16 or not os.environ.get("GITHUB_TOKEN"):
        why = "Set ADMIN_PASSWORD, with at least 16 characters, and GITHUB_TOKEN on the host first."
        return {"error": why}, 503
    given = request.authorization
    given = given.password if given and given.type == "basic" else None
    if not hmac.compare_digest((given or "").encode(), password.encode()):
        refusal = {"WWW-Authenticate": 'Basic realm="Leopold", charset="UTF-8"'}
        return {"error": "Sign in with the admin password."}, 401, refusal
    return None


@app.after_request
def protect(answer):
    answer.headers.setdefault("Cache-Control", "no-store")
    answer.headers["Content-Security-Policy"] = "frame-ancestors 'none'"
    return answer


@app.errorhandler(tracked.Refused)
def refused(why):
    return {"error": str(why)}, why.code


@app.errorhandler(urllib.error.URLError)
@app.errorhandler(TimeoutError)
def unreachable(why):
    code = getattr(why, "code", None)
    if code in (401, 403, 404):
        return {"error": "GitHub refused GITHUB_TOKEN. It may have expired."}, 502
    return {"error": "GitHub could not be reached. Try again."}, 502


@app.errorhandler(HTTPException)
def wrong(why):
    return {"error": why.description}, why.code


@app.get("/")
def changes():
    report = check()
    answer = jsonify(report)
    # The host keeps a good answer for an hour, so many visits do not become many requests to GitHub.
    answer.headers["Cache-Control"] = (
        "no-store" if report["problems"] else "public, max-age=0, s-maxage=3600"
    )
    return answer


@app.get("/admin")
def admin():
    return PAGE.read_text(), {"Content-Type": "text/html; charset=utf-8"}


# A page of another site cannot use these through a signed-in browser. JSON, PUT and DELETE all need
# a permission from this server first, which it never gives.
@app.get("/projects")
def listing():
    return {"projects": list(tracked.projects().values())}


@app.post("/projects")
def add():
    return tracked.add(request.get_json()), 201


@app.get("/projects/<name>")
def view(name):
    return tracked.project(name)


@app.put("/projects/<name>")
def edit(name):
    return tracked.edit(name, request.get_json())


@app.delete("/projects/<name>")
def remove(name):
    tracked.remove(name)
    return "", 204
