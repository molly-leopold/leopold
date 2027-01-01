# leopold

Versioned, deterministic source and documentation graphs for citing every call in generated code.

**Status:** Leopold finds the exact commits for a release, records them and builds the graph of the code, the documentation and books in PDF or EPUB. It does not search yet.

## Use it

A project is a git repository with a `sources.toml`:

```toml
[[source]]
repo = "https://github.com/laravel/framework"
path = "src"
tag = "v{version}"

[[source]]
repo = "https://github.com/laravel/docs"
path = "."
branch = "{major}.x"
```

```
leopold ./laravel 12.1.0
```

Leopold adds the commits to `releases.toml`. A source with a `tag` gives the commit of the release. A source with a `branch` gives the commit the branch was at when the release was made.

It then writes the graph to `12.1.0/` and saves it as one entry in the project's git history. Set `git config user.name` and `git config user.email` first. Only `publish` and `update` send anything to GitHub.

A web address works in place of `./laravel`. Leopold copies that project into a new folder first. Use the folder after that.

If a recorded commit no longer matches, Leopold prints both and keeps the recorded one.

## Add a book

A book in PDF or EPUB is a source with one field. It is a web address, which may hold `{version}`, or an ISBN:

```toml
[[source]]
file = "https://github.com/progit/progit2/releases/download/{version}/progit.pdf"

[[source]]
file = "https://www.gutenberg.org/cache/epub/37134/pg37134-images-3.epub"

[[source]]
file = "isbn:9781484200773"
```

An ISBN has no address, so tell git where your copy is. Leopold reads it there and never saves the path:

```
git config --local url."/path/to/book.epub".insteadOf "isbn:9781484200773"
```

- `releases.toml` holds the SHA-256 of the book. When the file is another one later, Leopold says so and builds nothing.
- A project can list only books. The version is then any number you choose, such as `1.0`.
- A book that needs a password or does not allow copying is refused. So is an EPUB with copy protection.
- Some sites make their EPUB files again from time to time, such as Project Gutenberg. Keep the file you built from, because a new one has another SHA-256.
- For a Kindle book, convert it to EPUB first.
- A PDF or EPUB inside a repository needs no source. It is read with the rest.
- Downloads need the `curl` program.

## Languages

Leopold reads the code of these languages. Any other file is in the graph as plain text.

| Language | Files | A full name |
| --- | --- | --- |
| PHP | `.php` | `Illuminate\Queue\Worker::process` |
| Go | `.go` | `net/http.Client.Do` |
| Rust | `.rs` | `tokio::sync::Mutex::lock` |
| JavaScript and TypeScript | `.js`, `.jsx`, `.ts`, `.tsx` and the like | `@inertiajs/core/src/router.ts:Router.visit` |
| Python | `.py`, `.pyi` | `flask.app.Flask.run` |

- For every language but PHP, `path` must be a folder that holds the file with the name of the package, such as `go.mod`, `Cargo.toml` or `package.json`. Use `path = "."` when in doubt. Without that file, a full name starts with the folder.
- A Go package is not an item, because it has many files. An `imports` link ends at its import path.
- Go does not write down which interfaces a type has, so there are no `implements` links in Go.
- Files that the `go` tool passes over, such as those in `testdata`, are plain text.
- In Rust a field is `Job.name`, because a method may be `Job::name`. The name of a macro ends in `!`.
- What a type does for a trait is an item, such as `<app::Job as std::fmt::Display>`, with an `implements` link to the trait and a `names` link to the type. `#[derive]` and code that a macro makes are left out.
- In JavaScript a module is a file, so a full name holds its path in the package. Minified files and `node_modules` are plain text, and so are `.vue` and `.svelte` files.
- In Python the packages in a full name are the folders with an `__init__.py`. Values that only a method gives, such as `self.name = ...`, are left out.
- The names that Sphinx marks in Python, such as ``:class:`Flask` ``, are `names` links.

To add a language, see the top of `src/code.rs`.

Leopold also reads templates:

| Templates | Files | What a template declares |
| --- | --- | --- |
| Blade | `.blade.php` | Its `@props`, and the places that `@yield` and `@stack` leave open |
| Jinja | `.j2`, `.jinja`, `.jinja2`, and `.html`, `.xml` or `.txt` in a folder called `templates` or `views` | Its blocks and macros |

- A template is its file. What it declares is named after it, such as `views/button.blade.php:color`.
- `extends` and `includes` links lead to the file of another template, also for a component such as `<x-filament::button>`. This needs the code that registers the templates, such as a service provider, so `path` must hold both.
- Jinja covers the tools that write the same tags, such as Django and MiniJinja. The name of a template is its path in `templates` or `views`, and the templates next to it come first. A file there without tags such as `{% block %}` or `{% include %}` is plain text, but other templates can still lead to it.
- A name that is only known when the page is made, such as `{% include name %}`, gives no link.
- When two files have the same name, such as the HTML and the text of a mail, each gets a `may_name` link.

## Start, publish and update a project

These commands work through [`gh`](https://cli.github.com), GitHub's command-line tool. Run `gh auth login` once.

```
leopold new laravel https://github.com/laravel/framework https://github.com/laravel/docs
leopold laravel 12.1.0
leopold publish laravel
leopold issues
leopold update laravel
```

| Command | What it does |
| --- | --- |
| `new` | Makes the folder, as a git repository with a `sources.toml`. The second address, for the documentation, is optional. |
| `publish` | Makes the public repository on GitHub if there is none, and sends the project's history to it. Then adds the project to the watched ones. |
| `issues` | Lists the open issues that ask for an update. Add a project to see only its own. |
| `update` | Builds each version that an issue asks for, publishes it, comments with the link and closes the issue. Add a version to build only that one, with or without an issue. |

`new` expects the code in `src`, tags such as `v12.1.0`, and documentation in branches such as `12.x`. Change that with `--path`, `--tag`, `--docs-path` and `--branch`, or in `sources.toml`.

Everything in the project's git history becomes public, with the name and email you set in git. Leopold never overwrites what is already published.

An issue stays open when its release now points to another commit, or is gone. You decide which graph to keep.

Two git settings change where things go:

```
git config --global leopold.owner <owner>
git config --global leopold.issues <owner>/<name>
```

`leopold publish laravel` makes `molly-leopold/laravel`. With `leopold.owner` it makes `<owner>/laravel`, for a person or an organization. To choose the whole name, run `leopold publish laravel <owner>/<name>`. `leopold.issues` is the repository that watches the sources and holds the issues, `molly-leopold/leopold` unless you set it. `publish` and `update` commit a copy of the project's `sources.toml` and `releases.toml` to its main branch, in `watch/tracked/`, so you need permission to push there. A project that is already watched keeps its folder there, even when its graph repository has another name.

## Hear about changes

`watch/` checks the repositories of the projects in `watch/tracked/` once a day. It opens an issue here, labelled `graph-update` and assigned to the person in `ASSIGN_TO` in `.github/workflows/watch.yml`, when:

- a newer finished version is released. Betas and release candidates do not count.
- the tag of a release you recorded now points to another commit, or is gone.

It never builds a graph. New commits on a branch, such as the one of `laravel/docs`, open no issue, because a graph holds the branch as it was when the version was released.

To track a project, run `leopold publish` or add it on the admin page below. `leopold update` builds what the issues ask for and closes them. Close an issue yourself to skip that change.

`.github/workflows/watch.yml` runs the check. GitHub turns off the schedule of a public repository after 60 days without activity; the Actions tab turns it on again.

### The API and the admin page

`watch/app.py` is a small Flask app.

| Request | What it does |
| --- | --- |
| `GET /` | Gives `projects`, `changes` and `problems`. Open to anyone. |
| `GET /admin` | The page to add, edit and remove tracked projects. |
| `GET /projects` | Lists the tracked projects. |
| `POST /projects` | Adds one. |
| `GET /projects/<name>` | Gives one. |
| `PUT /projects/<name>` | Replaces its sources. Books stay as they are. |
| `DELETE /projects/<name>` | Stops tracking it. |

All but the first need the admin password. Any user name will do.

```
curl -u admin https://<your app>/projects --json '{"sources": [
  {"repo": "https://github.com/laravel/framework", "path": "src"},
  {"repo": "https://github.com/laravel/docs", "branch": "{major}.x"}
]}'
```

A source has the same keys as in `sources.toml`. The name comes from the address unless you give a `name`. The tag is found for you when it looks like `v1.2.0` or `1.2.0`. Only public GitHub repositories with release tags can be added.

The app keeps nothing itself. Each change is a commit to `watch/tracked/` on main, so a removed project can be brought back from the history. That commit also runs the check.

To host it on Vercel, import this repository, set the root directory to `watch` and add two environment variables:

- `ADMIN_PASSWORD`: a long random password of at least 16 characters.
- `GITHUB_TOKEN`: a [fine-grained token](https://github.com/settings/personal-access-tokens/new) with `molly-leopold` as its resource owner, for this repository only, with read and write access to Contents. It expires on the date you choose, and the admin page stops working then.

Without them, only `GET /` works. In a copy of this repository, set `GITHUB_REPOSITORY` to `<owner>/<name>` too.

To run it here:

```
cd watch
pip install -r requirements.txt
flask run
```

## Keep track of imports

```
leopold ui
```

This prints the address of a page that only your machine can open. It lists each release you imported, with its status, its dates, its output folder and the exact commits it came from. You can also import a release there, try a failed build again and add a project. Press Ctrl+C to stop it.

A project appears in the list once you import a release of it with Leopold, or add it on the page.

| Status | Meaning |
| --- | --- |
| Built | The graph matches the recorded commits. |
| Built with gaps | Some parts of the source could not be read. `gaps.jsonl` lists them. |
| No graph yet | The commits are recorded, and the graph is not built. |
| Source moved | A source gave a different commit the last time you imported this release. Leopold kept the recorded one. |
| Build failed | The last import stopped. The page says why. |

The import date comes from the project's git history. The release date is known only on a machine that has looked the release up, because no project file holds it.

Two things are kept on your machine and never committed: the list of project folders in `~/.leopold/projects.json`, and what went wrong with an import in the project's `.git/leopold/problems.json`. Set `LEOPOLD_HOME` to keep the list in another folder.

The fonts of the page, Hanken Grotesk and IBM Plex Mono, are under the SIL Open Font License. Their licenses are beside them in `src/ui/`.

## What a graph holds

| File | Each row |
| --- | --- |
| `nodes.jsonl` | A file, page, section, type, member, function or repeated passage |
| `edges.jsonl` | A link between two of them: `contains`, `extends`, `implements`, `includes`, `imports`, `links_to`, `names`, `may_name`, `repeats` |
| `gaps.jsonl` | A part that could not be read, and why |
| `chunks.jsonl` | A piece of one item's text, at most 512 tokens |
| `tokens.jsonl` | A word or name, and how often it appears |

`at` is the start and end byte in the file that holds the item. Follow `contains` up from an item to find that file.

Some rules are easy to miss:

- A type, member or function starts at the `/** */` comment directly before it.
- `imports` starts at the file, because that is where the code writes it.
- A method that stands in another file than its type is contained by its own file. Its name says which type it belongs to.
- In languages other than PHP, `may_name` is only for what code outside the package can use. A `names` link from code comes from its comment, such as `[Client.Do]` in Go or ``[`Mutex::lock`]`` in Rust.
- In Go, a name in a block of code counts only with its package, such as `queue.Push`, because that is how Go writes it. It is `names` when the same block imports the package.
- `names` means the text settles which item it is: it gives the full name, or the same block of code imports it. `may_name` is a short name, with one edge for each candidate.
- A short name counts only inside code. A word alone in inline code, such as `dispatch`, may name every method or function called that.
- When two sources have a file with the same path, its name starts with the address of its source.
- When a name is declared more than once, the later ones end in `~2`, `~3` and so on.
- A part with no words, such as a closing bracket, has no chunk.
- A function outside a type, such as `collect()`, is an item of its own. A call to it in a block of PHP is `names`. A function declared inside another function is left out.
- Each page of a PDF is an item, such as `progit.pdf#page=46`, and its number counts from the first page of the file. `at` counts in the text of that page, not in the file.
- A section of a PDF comes from its outline and is named with the headings above it, such as `progit.pdf#git-basics/tagging`. The page it starts on contains it, and `at` is the place of its heading, or the whole page when the heading is not there.
- A PDF does not say what is code. A short name on its pages is always `may_name`, and a type counts only when it cannot be plain English, such as `Queue::push` or `ServiceProvider`.
- Each chapter of an EPUB is a page, named by its file in the book, such as `progit.epub/EPUB/ch02-git-basics-chapter.xhtml`. Every heading in it is a section, such as `progit.epub/EPUB/ch02-git-basics-chapter.xhtml#tagging`, and links start at the section, as in Markdown.
- `at` in an EPUB counts in the file of the chapter, markup included. It starts and ends at words, so a section starts at the words of its heading. A link or section that is only a picture has no `at`.
- An EPUB says what is code, so names in it follow the rules for Markdown. A block in a language that Leopold does not read is passed over.
- The graph holds no text of a book except headings, single words, and the first 8 tokens of a repeated passage.

## Keep paths private

`repo` is always the public address. To read from a copy on your machine, run this inside the project:

```
git config --local url."/path/to/framework".insteadOf "https://github.com/laravel/framework"
```

Git keeps that setting in `.git/config`, which is never committed or cloned.

## Test it

```
cargo test
cargo test -- --ignored
```

The second command uses the network to check six Laravel releases and the book Pro Git in both formats.

`python watch/test_watch.py` tests the check and the API.
