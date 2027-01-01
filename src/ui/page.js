'use strict';

// Everything from a project is set as text, never as HTML.
const $ = (id) => document.getElementById(id);
const make = (tag, set = {}, ...inside) => {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(set)) {
    if (name === 'class') node.className = value;
    else if (name.startsWith('aria-') || name === 'for' || name === 'role' || name === 'scope') node.setAttribute(name, value);
    else node[name] = value;
  }
  node.append(...inside.filter((i) => i !== null && i !== undefined && i !== ''));
  return node;
};

const LOOK = { failed: 'Build failed', moved: 'Source moved', recorded: 'No graph yet', gaps: 'Built with gaps', built: 'Built', running: 'Importing…' };
const ORDER = Object.keys(LOOK);
const WIDTHS = ['18%', '18%', '22%', '17%', '25%'];
const view = { data: null, project: '', filter: 'all', find: '', sort: 'imported', down: true, panel: '', open: null, message: '', alert: false };

const title = (name) => name.charAt(0).toUpperCase() + name.slice(1);
const isBook = (source) => !source.tag && !source.branch;
const short = (repo) => repo.replace(/^https:\/\/(github\.com\/)?/, '').replace(/\.git$/, '');
const expand = (pattern, version) => pattern.replaceAll('{version}', version).replaceAll('{major}', version.split('.')[0]);
const shown = (path) => {
  const home = view.data.home;
  return home && path.startsWith(home + '/') ? '~' + path.slice(home.length) : path;
};
const format = (seconds, options) => new Intl.DateTimeFormat('en-GB', { day: 'numeric', month: 'short', year: 'numeric', ...options }).format(seconds * 1000);
const day = (seconds) => (seconds === null ? 'Unknown' : format(seconds, { timeZone: 'UTC' }));
const TIME = { hour: '2-digit', minute: '2-digit' };
const stamp = (seconds) => format(seconds, TIME);
const plural = (count, one, many) => count + ' ' + (count === 1 ? one : many);
// Numbers inside a version sort as numbers, so 12.10.0 comes after 12.9.0.
const compare = (a, b) => (typeof a === 'string' ? a.localeCompare(b, 'en', { numeric: true }) : a - b);

const find = (path) => view.data.projects.find((p) => p.path === path);
const isRunning = (path, version) => view.data.running.some((r) => r.project === path && r.version === version);
const rows = () => view.data.projects.filter((p) => !view.project || p.path === view.project).flatMap((p) => p.imports.map((i) => ({
  ...i, project: p, state: isRunning(p.path, i.version) ? 'running' : i.status, imported: i.entries.length ? i.entries[i.entries.length - 1].at : null,
})));
const needs = (r) => r.state === 'failed' || r.state === 'moved';
const FILTERS = { all: ['All', () => true], attention: ['Needs attention', needs], built: ['Built', (r) => r.state === 'built' || r.state === 'gaps'] };
const KEYS = {
  name: (r) => r.project.name + ' ' + r.version, status: (r) => ORDER.indexOf(r.state),
  imported: (r) => r.imported ?? 0, released: (r) => r.released ?? 0,
};

async function ask(path, body) {
  let answer;
  try {
    answer = await fetch(path, body && { method: 'POST', headers: { 'X-Leopold': '1' }, body: JSON.stringify(body) });
  } catch {
    throw new Error('Leopold is not running. Start it again with leopold ui, then reload this page.');
  }
  if (!answer.ok) throw new Error(await answer.text());
  return answer.json();
}

let timer = 0;
async function load() {
  clearTimeout(timer);
  view.data = await ask('/state');
  if (view.project && !find(view.project)) view.project = '';
  // An import that another tab started ends without telling this one.
  if (view.data.running.length) timer = setTimeout(() => refresh().catch(fail), 2000);
}
async function refresh() {
  await load();
  draw();
  if (view.panel === 'detail') drawPanel();
}
function say(message, alert = false) {
  Object.assign(view, { message, alert });
  drawMessage();
}
const fail = (error) => say(error.message, true);

function draw() {
  const all = rows(), project = view.project && find(view.project), { projects, running } = view.data;
  $('projects').replaceChildren(...[null, ...projects].map((p) => make('button', {
    type: 'button', 'aria-pressed': String((p ? p.path : '') === view.project), onclick: () => choose(p ? p.path : ''),
  }, make('span', {}, p ? title(p.name) : 'All projects', p && make('small', {}, shown(p.path))),
  make('b', {}, String(p ? p.imports.length : projects.reduce((n, q) => n + q.imports.length, 0))))));

  $('heading').textContent = project ? title(project.name) + ' imports' : 'Imports';
  const need = all.filter(needs).length, last = Math.max(0, ...all.map((r) => r.imported ?? 0));
  const busy = running.filter((r) => !view.project || r.project === view.project).map((r) => title(find(r.project)?.name ?? '') + ' ' + r.version);
  $('summary').textContent = [
    all.length ? plural(all.length, 'release', 'releases') + '.' : 'Nothing imported yet.',
    need ? plural(need, 'needs', 'need') + ' attention.' : '', last ? 'Last import ' + stamp(last) + '.' : '',
    busy.length ? 'Importing ' + busy.join(', ') + '…' : '',
  ].filter(Boolean).join(' ');

  $('tools').hidden = $('table').hidden = !all.length;
  $('filters').replaceChildren(...Object.entries(FILTERS).map(([id, [label, test]]) => make('button', {
    type: 'button', 'aria-pressed': String(view.filter === id), onclick: () => { view.filter = id; draw(); },
  }, label + ' (' + all.filter(test).length + ')')));

  const wanted = view.find.trim().toLowerCase(), key = KEYS[view.sort];
  const list = all.filter(FILTERS[view.filter][1])
    .filter((r) => [r.project.name + ' ' + r.version, ...r.commits.map((c) => c.commit)].some((t) => t.toLowerCase().includes(wanted)))
    .sort((a, b) => compare(key(a), key(b)) * (view.down ? -1 : 1));
  drawTable(list);
  drawEmpty(all, list, project);
  $('manage').replaceChildren(...(project ? [make('button', { type: 'button', class: 'plain', onclick: () => forget(project) }, 'Remove from this list')] : []));
}

function drawTable(list) {
  // The button that was pressed is made again, so give it back the focus.
  const had = $('table').contains(document.activeElement) ? document.activeElement.dataset.id : '';
  const head = [['name', 'Release'], ['status', 'Status'], ['imported', 'Imported'], ['released', 'Released']].map(([id, label], i) => {
    const on = view.sort === id, button = make('button', { type: 'button', onclick: () => sort(id) }, label + (on ? (view.down ? ' ↓' : ' ↑') : ''));
    button.dataset.id = id;
    const cell = make('th', { scope: 'col', 'aria-sort': on ? (view.down ? 'descending' : 'ascending') : 'none' }, button);
    cell.style.width = WIDTHS[i];
    return cell;
  });
  const folder = make('th', { scope: 'col' }, 'Output folder');
  folder.style.width = WIDTHS[4];
  const body = list.map((r) => {
    const on = view.panel === 'detail' && view.open?.project === r.project.path && view.open.version === r.version;
    const button = make('button', { type: 'button', 'aria-pressed': String(on), onclick: () => openDetail(r.project.path, r.version) }, title(r.project.name) + ' ' + r.version);
    button.dataset.id = r.project.path + ' ' + r.version;
    return make('tr', { class: on ? 'on' : '' }, make('th', { scope: 'row' }, button),
      make('td', {}, make('span', { class: 'status ' + r.state }, r.state === 'gaps' ? 'Built, ' + plural(r.gaps, 'gap', 'gaps') : LOOK[r.state])),
      make('td', {}, r.imported === null ? 'Not yet' : stamp(r.imported)), make('td', {}, day(r.released)),
      make('td', {}, make('code', {}, r.project.name + '/' + r.version + '/')));
  });
  $('table').replaceChildren(make('table', {}, make('thead', {}, make('tr', {}, ...head, folder)), make('tbody', {}, ...body)));
  if (had) [...$('table').querySelectorAll('button')].find((b) => b.dataset.id === had)?.focus();
}

function drawEmpty(all, list, project) {
  const broken = view.data.projects.filter((p) => p.error && (!project || p === project))
    .map((p) => make('p', { class: 'alert why' }, title(p.name) + ': ' + p.error));
  let rest = [];
  if (!view.data.projects.length) {
    rest = [make('h2', {}, 'Add your first project'), make('p', {}, 'Open a project folder, or paste the address of one. Its imports will be listed here with their commits, dates and output folders.'),
      make('button', { type: 'button', onclick: () => openPanel('add') }, 'Add a project')];
  } else if (!all.length && !broken.length) {
    rest = [make('h2', {}, 'No releases imported'), make('p', {}, 'Give a version number and Leopold finds its exact commits, then writes the graph to a folder of that name.'),
      make('button', { type: 'button', onclick: () => openPanel('import') }, 'Import a release')];
  } else if (all.length && !list.length) {
    rest = [make('p', {}, 'No imports match.'), make('button', { type: 'button', onclick: () => { view.find = $('find').value = ''; view.filter = 'all'; draw(); } }, 'Show all imports')];
  }
  $('empty').replaceChildren(...broken, ...rest);
}

function drawMessage() {
  $('message').replaceChildren(...(view.message ? [make('span', { class: 'why' + (view.alert ? ' alert' : '') }, view.message),
    make('button', { type: 'button', class: 'plain', onclick: () => say('') }, 'Dismiss')] : []));
}

function sort(id) {
  view.down = view.sort === id ? !view.down : id === 'imported' || id === 'released';
  view.sort = id;
  draw();
}
function choose(path) {
  view.project = path;
  const open = view.panel === 'detail' && path && view.open.project !== path;
  if (open) closePanel(); else draw();
}
function openPanel(panel) {
  view.panel = panel;
  draw();
  drawPanel();
  // On a narrow window the panel is under the list, out of sight.
  if ($('panel').offsetTop > $('list').offsetTop) $('panel').scrollIntoView();
  if (panel !== 'detail') $('panel').querySelector('input').focus({ preventScroll: true });
}
function openDetail(project, version) {
  view.open = { project, version };
  openPanel('detail');
}
function closePanel() {
  view.panel = '';
  draw();
  drawPanel();
}

function drawPanel() {
  const panel = $('panel');
  const inside = { detail, import: importForm, add: addForm }[view.panel]?.();
  panel.hidden = !inside;
  panel.replaceChildren(...(inside ?? []));
}

function detail() {
  const project = find(view.open.project), r = project && rows().find((i) => i.project === project && i.version === view.open.version);
  if (!r) return null;
  const name = title(project.name) + ' ' + r.version, folder = project.path + '/' + r.version, moved = r.state === 'moved';
  const explain = {
    built: 'The graph matches the recorded commits.',
    gaps: plural(r.gaps, 'part of the source could not be read. It is', 'parts of the source could not be read. They are') + ' listed in gaps.jsonl.',
    recorded: 'The commits are recorded. The graph has not been built.',
    moved: 'A source now gives a different commit for this release. Leopold kept the recorded one. To use the new commit, edit releases.toml and build again.',
    failed: r.failed + '\n' + (r.graph ? 'The output folder was left unchanged.' : 'The output folder has no graph yet.'),
    running: 'Leopold is reading the sources and building the graph.',
  }[r.state];
  const action = { failed: 'Try again', recorded: 'Build graph', running: 'Importing…' }[r.state] ?? 'Build again';
  const source = (c) => {
    const how = project.sources.find((s) => s.repo === c.repo), book = how ? isBook(how) : c.commit.length === 64;
    const github = !book && /^https:\/\/github\.com\//.test(c.repo), address = expand(c.repo, r.version);
    return make('div', { class: 'card' },
      address.startsWith('https://')
        ? make('a', { href: github ? c.repo.replace(/\.git$/, '') + '/tree/' + c.commit : address, target: '_blank', rel: 'noreferrer' }, short(address))
        : make('b', {}, address),
      make('code', { title: c.commit }, c.commit.slice(0, 12)),
      book ? make('small', {}, how && how.site ? 'Website, as it was when imported' : 'Book, known by its SHA-256') : how && make('small', {}, how.tag ? 'Tag ' + expand(how.tag, r.version) : 'Branch ' + expand(how.branch, r.version) + (c.date === null ? ', matched by date' : ', matched by date to ' + day(c.date))),
      c.now && make('span', { class: 'alert' }, 'Now gives ', make('code', { title: c.now }, c.now.slice(0, 12))));
  };
  const date = (what, when) => make('div', { class: 'date' }, make('span', {}, what), make('span', {}, when));
  return [
    make('div', { class: 'top' }, make('div', {}, make('h2', {}, name), make('p', { class: needs(r) ? 'alert' : '' }, LOOK[r.state])),
      make('button', { type: 'button', class: 'close', 'aria-label': 'Close details', onclick: closePanel }, '×')),
    make('div', { class: 'explain' }, make('p', { class: 'why' }, explain), make('div', { class: 'buttons' },
      moved ? make('button', { type: 'button', onclick: () => keep(r) }, 'Keep the recorded commit') : null,
      make('button', { type: 'button', disabled: r.state === 'running', onclick: () => run(project.path, r.version).catch(fail) }, action))),
    make('div', { class: 'block' }, make('h3', {}, 'Output folder'),
      make('div', { class: 'card row' }, make('code', {}, shown(folder)), make('button', { type: 'button', class: 'plain', onclick: () => copy(folder) }, 'Copy')),
      make('small', {}, r.graph ? 'Holds nodes, edges, gaps, chunks and tokens, one .jsonl file each.' : 'No graph files here yet.')),
    make('div', { class: 'block' }, make('h3', {}, 'Sources'), ...r.commits.map(source)),
    make('div', { class: 'block' }, make('h3', {}, 'Dates'), date('Released', r.released === null ? 'Unknown' : format(r.released, { ...TIME, timeZone: 'UTC' }) + ' UTC'),
      ...(r.entries.length ? r.entries.map((e, i) => date(i === r.entries.length - 1 ? 'Imported' : 'Graph changed', stamp(e.at))) : [date('Imported', 'Not yet')]),
      r.entries.length ? make('small', {}, 'Last entry: ' + r.entries[0].message) : null),
  ];
}

function importForm() {
  const { projects } = view.data;
  if (!projects.length) return addForm();
  const select = make('select', { id: 'which' }, ...projects.map((p) => make('option', { value: p.path }, title(p.name))));
  select.value = view.project || projects[0].path;
  const version = make('input', { id: 'version', autocomplete: 'off', placeholder: '12.1.0' });
  const error = make('p', { class: 'alert why', role: 'alert' }), plan = make('div', { class: 'block' });
  const go = make('button', { type: 'submit', class: 'main' }, 'Import');
  const update = () => {
    const p = find(select.value), v = version.value.trim() || '…';
    error.textContent = p.error ?? '';
    plan.replaceChildren(make('h3', {}, 'Leopold will read'), ...p.sources.map((s) => make('div', { class: 'card' }, make('b', {}, short(isBook(s) ? expand(s.repo, v) : s.repo)),
      make('small', {}, s.site ? 'Website, as it is now' : isBook(s) ? 'Book' : s.tag ? 'Tag ' + expand(s.tag, v) : 'Branch ' + expand(s.branch, v) + ', as it was on the release date'))),
    make('h3', {}, 'And write to'), make('div', { class: 'card' }, make('code', {}, shown(p.path) + '/' + v)));
  };
  select.onchange = version.oninput = update;
  update();
  const send = async (event) => {
    event.preventDefault();
    const project = select.value, v = version.value.trim();
    if (!v) { error.textContent = 'Enter a version number such as 12.1.0.'; return; }
    if (find(project).imports.some((i) => i.version === v)) { say(title(find(project).name) + ' ' + v + ' is already imported.'); openDetail(project, v); return; }
    error.textContent = '';
    go.disabled = true;
    go.textContent = 'Importing…';
    try {
      await run(project, v);
    } catch (e) {
      // A version that was not recorded has no row, so the reason belongs beside the number.
      if (go.isConnected) error.textContent = e.message; else fail(e);
    }
    go.disabled = false;
    go.textContent = 'Import';
  };
  return [make('form', { onsubmit: send }, make('h2', {}, 'Import a release'),
    make('div', { class: 'field' }, make('label', { for: 'which' }, 'Project'), select),
    make('div', { class: 'field' }, make('label', { for: 'version' }, 'Version number'), version, error), plan,
    make('div', { class: 'buttons' }, go, make('button', { type: 'button', class: 'plain', onclick: closePanel }, 'Cancel')))];
}

function addForm() {
  const place = make('input', { id: 'place', autocomplete: 'off', placeholder: '~/graphs/laravel' });
  const error = make('p', { class: 'alert why', role: 'alert' }), go = make('button', { type: 'submit', class: 'main' }, 'Add project');
  const send = async (event) => {
    event.preventDefault();
    error.textContent = '';
    go.disabled = true;
    try {
      const path = await ask('/add', { place: place.value });
      await load();
      Object.assign(view, { project: path, panel: '' });
      say('Added ' + title(find(path).name) + '.');
      draw();
      drawPanel();
    } catch (e) { error.textContent = e.message; }
    go.disabled = false;
  };
  return [make('form', { onsubmit: send }, make('h2', {}, 'Add a project'),
    make('div', { class: 'field' }, make('label', { for: 'place' }, 'Folder or https:// address'), place, error),
    make('p', {}, 'A project is a git repository with a ', make('code', {}, 'sources.toml'), ' that lists what to read.'),
    view.data.here && make('p', {}, 'From an address, Leopold first makes a copy in ', make('code', {}, shown(view.data.here)), '.'),
    make('div', { class: 'buttons' }, go, make('button', { type: 'button', class: 'plain', onclick: closePanel }, 'Cancel')))];
}

/** Imports a version. Throws only when it has no row to show the reason in. */
async function run(project, version) {
  const name = title(find(project).name) + ' ' + version;
  say('');
  const work = ask('/import', { project, version }).then((changed) => ({ changed }), (error) => ({ error }));
  view.data.running.push({ project, version });
  draw();
  if (view.panel === 'detail') drawPanel();
  const { changed, error } = await work;
  await load();
  const listed = find(project)?.imports.some((i) => i.version === version);
  if (!error) say(changed ? 'Imported ' + name + '.' : 'Nothing changed in ' + name + ', so nothing was added to its history.');
  const waiting = view.panel === 'import' && $('version')?.value.trim() === version;
  if (listed && waiting) openDetail(project, version);
  else { draw(); if (view.panel === 'detail') drawPanel(); }
  if (error && !listed) throw error;
}
async function keep(r) {
  try {
    await ask('/keep', { project: r.project.path, version: r.version });
    await refresh();
    say('Kept the recorded commit for ' + title(r.project.name) + ' ' + r.version + '.');
  } catch (e) { fail(e); }
}
async function forget(project) {
  try {
    await ask('/remove', { project: project.path });
    await load();
    view.project = '';
    closePanel();
    say('Removed ' + title(project.name) + ' from this list. Its folder was not touched.');
  } catch (e) { fail(e); }
}
async function copy(text) {
  try {
    await navigator.clipboard.writeText(text);
    say('Copied ' + text);
  } catch { say('Could not copy. The folder is ' + text); }
}

$('open-add').onclick = () => openPanel('add');
$('open-import').onclick = () => openPanel(view.data.projects.length ? 'import' : 'add');
$('find').oninput = (event) => { view.find = event.target.value; draw(); };
load().then(() => {
  const first = rows().sort((a, b) => (b.imported ?? 0) - (a.imported ?? 0))[0];
  if (first && matchMedia('(min-width: 1200px)').matches) openDetail(first.project.path, first.version); else draw();
}).catch((error) => { $('summary').textContent = error.message; $('open-add').disabled = $('open-import').disabled = true; });
