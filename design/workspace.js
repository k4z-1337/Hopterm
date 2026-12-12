// Offline design study. All sessions, plots and actions are synthetic.
"use strict";
const $ = (s) => document.querySelector(s);
const esc = (s) =>
  String(s)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
const paths = {
  sun: "M16 12a4 4 0 1 0-8 0 4 4 0 0 0 8 0ZM12 2v2m0 16v2M2 12h2m16 0h2M5 5l1 1m12 12 1 1M5 19l1-1M18 6l1-1",
  moon: "M20 15A8.5 8.5 0 0 1 9 4a8.5 8.5 0 1 0 11 11Z",
  shield: "M12 2l8 3v6c0 5-4 9-8 11-4-2-8-6-8-11V5ZM8 12l3 3 5-6",
  server:
    "M4 3h16a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1ZM4 14h16a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-5a1 1 0 0 1 1-1ZM7 6.5h.2M7 17.5h.2",
  db: "M4 6c0-5 16-5 16 0s-16 5-16 0v12c0 5 16 5 16 0V6M4 12c0 5 16 5 16 0",
  laptop: "M4 16V5h16v11M2 19h20",
  folder: "M2 7V5a1 1 0 0 1 1-1h6l2 2h9a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V7Z",
  terminal: "M5 5l7 7-7 7M13 19h7",
  add: "M5 12h14M12 5v14",
  close: "M6 6l12 12M6 18L18 6",
  command: "M9 9H6a3 3 0 1 1 3-3v12a3 3 0 1 1-3-3h12a3 3 0 1 1-3 3V6a3 3 0 1 1 3 3H9Z",
  search: "M18 10a7.5 7.5 0 1 1-15 0 7.5 7.5 0 0 1 15 0Zm-2 5.5 5 5",
  rail: "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM9 4v16",
  split: "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM12 4v16",
  settings:
    "M10 2h4l.7 2.6 2.2 1.3 2.7-.7 2 3.6-1.9 1.9v2.6l1.9 1.9-2 3.6-2.7-.7-2.2 1.3L14 22h-4l-.7-2.6-2.2-1.3-2.7.7-2-3.6 1.9-1.9v-2.6L2.4 8.8l2-3.6 2.7.7 2.2-1.3L10 2Zm5.5 10a3.5 3.5 0 1 1-7 0 3.5 3.5 0 0 1 7 0Z",
  cloud: "M6 19A5 5 0 0 1 5 9a7 7 0 0 1 13-1 5.5 5.5 0 0 1 0 11Z",
  pulse: "M2 12h5l4-9 4 18 3-9h4",
  down: "M6 9l6 6 6-6",
  up: "M6 15l6-6 6 6",
  right: "M9 6l6 6-6 6",
  file: "M5 3h9l5 5v13H5ZM14 3v6h5",
  files: "M5 3h9l5 5v13H5ZM14 3v6h5",
  back: "M20 12H4l7-7M4 12l7 7",
  arrow: "M4 12h16l-7-7m7 7-7 7",
  upload: "M12 16V3l-5 5m5-5 5 5M3 15v5h18v-5",
  download: "M12 3v12l-5-5m5 5 5-5M3 15v5h18v-5",
  check: "M4 12l5 5L20 6",
  refresh: "M20 12a8 8 0 1 1-2.5-6L20 8m0-5v5h-5",
  pause: "M8 5v14M16 5v14",
  play: "M6 4v16l13-8Z",
  trash: "M3 6h18M9 3h6M5 6l1 15h12l1-15M10 10v7m4-7v7",
  branch: "M6 3v13a2.5 2.5 0 1 0 .1 0M17 8a2.5 2.5 0 1 0-.1 0M17 8c0 7-11 2-11 8",
  lock: "M5 10h14v11H5ZM8 10V7a4 4 0 0 1 8 0v3m-4 4v3",
  cpu: "M5 5h14v14H5ZM9 9h6v6H9ZM9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3m14-6h3m-3 6h3",
  ram: "M2 6h20v11H2ZM5 10v3m4-3v3m4-3v3m4-3v3M5 17v2m4-2v2m4-2v2m4-2v2",
  disk: "M2 14l3-9h14l3 9v5H2Zm0 0h20m-16 2.5h1",
  net: "M6 20V4L2 8m4-4 4 4m8-4v16l-4-4m4 4 4-4",
  bars: "M4 19v-3m5 3v-7m5 7V8m5 11V4",
};
function icon(name) {
  return `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="${paths[name]}"/></svg>`;
}
function action(id, name, label) {
  return `<button data-act="${id}" aria-label="${esc(label)}" title="${esc(label)}">${icon(name)}</button>`;
}
const hosts = [
  ["atlas-01", "Production", "server", 18, 3.2, 8, 42, 1.8, 24],
  ["atlas-db", "Production", "db", 36, 10.6, 16, 58, 3.5, 41],
  ["edge-02", "Production", "server", 12, 1.9, 4, 37, 6.8, 38],
  ["relay-dev", "Development", "server", 48, 4.4, 8, 67, 2.4, 13],
  ["sandbox", "Development", "server", 4, 1.1, 4, 18, 0.5, 32],
  ["homelab", "Personal", "server", 24, 5.2, 16, 44, 3.2, 4],
  ["Local", "Personal", "laptop", 0, 0, 0, 0, 0, 0],
].map(([id, group, symbol, cpu, used, ram, disk, net, latency], i) => ({
  id,
  name: id,
  group,
  symbol,
  cpu,
  used,
  ram,
  disk,
  net,
  latency,
  local: id === "Local",
  user: "mira",
  i,
}));
const get = (id) => hosts.find((h) => h.id === id);
const folded = new Set();
const state = {
  current: "atlas-01",
  tabs: ["atlas-01", "relay-dev", "Local"],
  split: null,
  files: true,
  expanded: innerHeight >= 670,
  paused: new Set(),
};
const mac = /Mac/.test(navigator.platform);
const mod = mac ? "⌘" : "Ctrl ";
const dot = '<i class="dot" aria-hidden="true"></i>';
const dialog = $("dialog");
const byAction = (name) => document.querySelector(`[data-act="${name}"]`);
document
  .querySelectorAll("[data-icon]")
  .forEach((b) => b.insertAdjacentHTML("afterbegin", icon(b.dataset.icon)));
document.querySelectorAll("[data-shortcut]").forEach((k) => (k.textContent = mod + k.dataset.shortcut));
if (innerWidth <= 850) document.body.classList.add("closed");
function renderHosts(filter = "") {
  const found = hosts.filter((h) => h.id.toLowerCase().includes(filter.trim().toLowerCase()));
  $("#groups").innerHTML =
    [...new Set(found.map((h) => h.group))]
      .map(
        (g) =>
          `<button class="group" data-act="fold:${g}" aria-expanded="${!!filter || !folded.has(g)}"><span class="toggle">${!filter && folded.has(g) ? "+" : "−"}</span>${icon("folder")}${g}</button>` +
          found
            .filter((h) => h.group === g && (filter || !folded.has(g)))
            .map(
              (h) =>
                `<button class="host ${state.current === h.id ? "active" : ""}" data-act="open:${h.id}" aria-pressed="${state.current === h.id}">${icon(h.symbol)}${h.name}${state.tabs.includes(h.id) ? dot : ""}</button>`,
            )
            .join(""),
      )
      .join("") || '<div class="hint">No matching hosts</div>';
}
$("#browser").innerHTML =
  `<label class="search">${icon("search")}<input type="search" placeholder="Find a host" aria-label="Find a host"><kbd>/</kbd></label><div id="groups"></div>`;
const filter = $("#browser input");
filter.oninput = () => renderHosts(filter.value);
filter.onkeydown = (e) => {
  if (e.key === "Enter") $(".host")?.click();
  if (e.key === "Escape") {
    filter.value = "";
    renderHosts();
    filter.blur();
  }
};

function terminal(h) {
  const location = h.local ? "~/hopterm" : "/srv/app";
  const session = h.local ? null : Remote.open(h);
  const shell = h.local ? "laptop" : h.name;
  const cmd = (text, dir = location) =>
    `<div class="line"><span class="mint">mira@${shell}</span>:<span class="blue">${dir}</span>$ ${text}</div>`;
  const history =
    session?.history
      .map((r) => cmd(esc(r.text), esc(r.dir)) + (r.output ? `<div class="line">${esc(r.output)}</div>` : ""))
      .join("") || "";
  const prompt = session
    ? `<div class="commandline"><span><span class="mint">mira@${h.id}</span>:<span class="blue">${esc(Remote.path(session.cwd))}</span>$</span><input autocomplete="off" autocapitalize="off" spellcheck="false" aria-label="Preview command on ${h.id}" maxlength="1024" placeholder="${session.history.length || session.cleared ? "" : "Try cd logs"}" title="Offline commands: cd, ls, pwd, clear"></div>`
    : cmd('<span class="caret"></span>');
  const remote = `<div class="line muted">Last login: Sat Dec 12 08:45:01 2026 from 192.0.2.14</div>
${cmd("cd /srv/app", "~")}
${cmd("ls -lh")}
<div class="line">total 28K
drwxr-xr-x  2 mira ops 4.0K Dec 12 02:00 <span class="blue">backups</span>
-rw-r--r--  1 mira ops   13 Dec  9 16:21 compose.yaml
-rw-r-----  1 mira ops   13 Dec 11 21:36 config.toml
drwxr-xr-x  2 mira ops 4.0K Dec 12 00:00 <span class="blue">logs</span>
drwxr-xr-x  3 mira ops 4.0K Dec 11 21:36 <span class="blue">public</span>
-rw-r-----  1 mira ops  135 Dec 12 08:49 server.log
-rw-r--r--  1 mira ops    6 Dec 11 21:36 version.txt</div>
${cmd("tail -n 3 server.log")}
<div class="line"><span class="dim">08:48:51</span>  GET  /assets/map.svg    <span class="mint">200</span>    4ms
<span class="dim">08:49:07</span>  GET  /api/v2/stations   <span class="mint">200</span>   17ms
<span class="dim">08:49:09</span>  GET  /favicon.ico       <span class="sand">304</span>    1ms</div>
${cmd("uptime")}
<div class="line"> 08:49:12 up ${12 + h.i} days,  3:22,  2 users,  load average: 0.${31 + h.i}, 0.24, 0.19</div>`;
  const local = `${cmd("cargo test --quiet")}
<div class="line">running 9 tests
<span class="mint">.........</span>
test result: <span class="mint">ok.</span> 9 passed; 0 failed</div>`;
  return `<section tabindex="0" class="pane ${h.id === state.current ? "active" : ""}" data-host="${h.id}" aria-label="${h.name} sample terminal">${h.local ? local : session.cleared ? "" : remote}${history}${prompt}</section>`;
}
const ticks = new Map(hosts.map((h) => [h.id, 0]));
function metrics(h) {
  const t = ticks.get(h.id);
  const rate = (x, n) => (Math.sin(x * 43 + n * 5 + h.i * 33) * 1424.5) % 1;
  const values = [h.cpu, h.used, h.disk, h.net];
  return ["CPU", "RAM", "Disk /", "eth0"].map((label, i) => {
    const series = Array.from({ length: 31 }, (_, j) => {
      const x = j + t;
      const v = rate(x, i),
        wave = Math.sin((x + h.i * 7) * 0.46 + i);
      return Math.max(
        0.1,
        values[i] +
          [
            5 * wave + 6 * v + (v > 0.71 ? 11 : 0),
            0.2 * wave + 0.11 * v,
            0,
            0.32 * wave + 0.6 * v + (v > 0.6 ? 1 : 0),
          ][i],
      );
    });
    const v = series.at(-1);
    const display = [Math.round(v) + "%", v.toFixed(1) + " GiB", v + "%", "↓ " + v.toFixed(1)][i];
    const extra = [
      "",
      " / " + h.ram + " GiB",
      " of 80 GiB",
      " MiB/s  ↑ " + Math.round(60 + v * 17) + " KiB/s",
    ][i];
    return {
      label,
      display,
      extra,
      series,
      color: ["mint", "blue", "violet", "sand"][i],
      glyph: ["cpu", "ram", "disk", "net"][i],
    };
  });
}
function plot(m, i) {
  const min = 0,
    span = i === 0 ? 100 : i === 1 ? get(state.current).ram : i === 2 ? 100 : Math.max(3, ...m.series) * 1.2;
  const points = m.series.map((y, x) => [x * 10, 46 - ((y - min) / span) * 44]);
  if (i === 2)
    return `<svg class="plot meter" viewBox="0 0 300 48" preserveAspectRatio="none" aria-hidden="true">${Array.from({ length: 40 }, (_, j) => `<rect fill="${j / 40 < m.series[0] / 100 ? "var(--ink)" : "var(--edge)"}" x="${4 + j * 7.35}" width="5" y="8" height="32"/>`).join("")}</svg>`;
  const line = points
    .map(([x, y], j) => {
      return j ? `L${x} ${y}` : `M0 ${y}`;
    })
    .join(" ");
  return `<svg class="plot" viewBox="0 0 300 48" preserveAspectRatio="none" aria-hidden="true">
  <defs><linearGradient id="fade${i}" x2="0" y2="1"><stop stop-color="var(--ink)" stop-opacity=".23"/><stop offset="1" stop-color="var(--ink)" stop-opacity=".008"/></linearGradient></defs>
  <path d="M0 12H300M0 24H300M0 36H300M30 0V48M60 0V48M90 0V48M120 0V48M150 0V48M180 0V48M210 0V48M240 0V48M270 0V48" class="gridlines" stroke="var(--edge)" fill="none"/>
  <path d="${line}V48H0Z" fill="url(#fade${i})"/>
  <path d="${line}" fill="none" stroke="var(--ink)" stroke-width="1.65" stroke-linejoin="round" vector-effect="non-scaling-stroke"/></svg>`;
}
function renderMonitor(update = false) {
  const h = get(state.current),
    paused = state.paused.has(h.id);
  const el = $("#monitor");
  if (h.local) {
    el.innerHTML = "";
    return;
  }
  const stats = metrics(h);
  if (!state.expanded) {
    const summary = stats
      .map(
        (m, i) =>
          `<span>${["CPU", "RAM", "Disk", "Network"][i]}<b>${m.display}${i === 3 ? " MiB/s" : ""}</b></span>`,
      )
      .join("");
    if (update) {
      el.querySelector(".compact-values").innerHTML = summary;
      return;
    }
    el.innerHTML = `<button class="compact" data-act="expand" title="Show live resources" aria-label="Show live resources">${icon("pulse")}<span>${h.name}${paused ? " · Paused" : ""}</span><span class="compact-values" style="display:contents">${summary}</span>${icon("up")}</button>`;
    return;
  }
  const content = stats
    .map(
      (m, i) => `<div class="stat" style="--ink:var(--${m.color})">
    <div class="measure"><div class="flex label">${m.label}</div><div class="num"><strong>${m.display}</strong><span>${m.extra}</span></div></div>
    ${plot(m, i)}</div>`,
    )
    .join("");
  if (update) {
    el.querySelector(".stats").innerHTML = content;
    return;
  }
  el.innerHTML = `<header><button class="title" data-act="collapse">${icon("pulse")} Live resources</button>
    <span class="muted">${h.name}</span><span class="detail">${paused ? "Paused" : "Last 60 s"}</span>
    ${action("pause", paused ? "play" : "pause", paused ? "Resume monitoring" : "Pause monitoring")}
    ${action("collapse", "down", "Collapse resources")}</header><div class="stats">${content}</div>`;
}
function renderChrome() {
  $("#window-title").textContent =
    "—   " +
    (state.current === "Local" ? "Local shell" : "mira@" + state.current) +
    (state.files ? "   /   Files" : "");
  const h = get(state.current);
  renderHosts(filter.value);
  $("#tabs").innerHTML = state.tabs
    .map(
      (id) =>
        `<div class="tab ${id === h.id ? "current" : ""}"><button data-act="open:${id}" aria-pressed="${id === h.id}">${get(id).local ? icon("terminal") : dot}${id}</button><span class="close">${action("close:" + id, "close", "Close " + id)}</span></div>`,
    )
    .join("");
  $("#tabs .current").scrollIntoView({ inline: "nearest", block: "nearest" });
  $("#browser").hidden = state.files;
  document.body.classList.toggle("show-files", state.files);
  $(".rail-label").textContent = state.files ? "Server files" : "Sessions";
  Files.show(h, state.files);
  byAction("files").setAttribute("aria-pressed", state.files);
  byAction("hosts").setAttribute("aria-pressed", !state.files);
  byAction("split").setAttribute("aria-pressed", !!state.split);
  $("#status").innerHTML =
    (h.local
      ? `<span>${icon("laptop")} Local shell</span>`
      : `<span>${icon("lock")} SSH · mira@${h.name}</span><span class="extra">${icon("bars")} ${h.latency} ms</span>`) +
    `<span class="right">${h.local ? "zsh" : "bash"} &nbsp; · &nbsp; UTF-8</span><span class="demo">Offline preview</span>`;
  renderMonitor();
}
function render() {
  $("#panes").innerHTML = (state.split || [state.current]).map((id) => terminal(get(id))).join("");
  renderChrome();
  document.querySelectorAll(".pane").forEach((p) => (p.scrollTop = p.scrollHeight));
}
function openHost(id) {
  folded.delete(get(id).group);
  if (!state.tabs.includes(id)) state.tabs.push(id);
  if (state.split && !state.split.includes(id)) state.split = null;
  state.current = id;
  if (innerWidth <= 850 && !state.files) document.body.classList.add("closed");
  filter.value = "";
  render();
}
function modal(title, html) {
  $("#sheet").innerHTML =
    `<div class="flex"><h2 id="dialog-title">${title}</h2>${action("dismiss", "close", "Close dialog")}</div>${html}`;
  if (!dialog.open) dialog.showModal();
  (dialog.querySelector("input[type=search]") || dialog.querySelector("button")).focus();
}
const option = (id, symbol, label, after = "") =>
  `<button class="option" data-act="${id}">${icon(symbol)}${label}<span class="end">${after}</span></button>`;
function picker(full) {
  modal(
    full ? "Command palette" : "Open a session",
    `
    <label class="search">${icon("search")}<input type="search" aria-label="Search actions" placeholder="Search ${full ? "commands and " : ""}hosts…"></label>
    <div class="choices">${full ? option("files", "folder", "File explorer") + option("split", "split", state.split ? "Close split" : "Split terminal") + option("backups", "cloud", "Backups") + option("settings", "settings", "Settings") : ""}
    ${hosts.map((h) => option("open:" + h.id, h.symbol, h.name, h.group)).join("")}</div>
    <div class="hint">Sample hosts only. This preview never connects.</div>`,
  );
  const input = dialog.querySelector("input");
  input.oninput = () =>
    dialog
      .querySelectorAll(".option")
      .forEach(
        (b) =>
          (b.style.display = b.textContent.toLowerCase().includes(input.value.toLowerCase()) ? "" : "none"),
      );
  input.onkeydown = (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      Array.from(dialog.querySelectorAll(".option"))
        .find((b) => b.style.display !== "none")
        ?.click();
    }
  };
}

function applyTheme(name) {
  const theme = ["Dark", "Light", "Classic"].includes(name) ? name : "Dark";
  document.body.dataset.theme = theme;
  document.body.classList.toggle("dark", theme === "Dark");
  document.body.classList.toggle("light", theme === "Light");
  const next = theme === "Dark" ? "Light" : "Dark";
  const b = $("#theme-toggle");
  b.title = "Switch to " + next.toLowerCase() + " mode";
  b.setAttribute("aria-label", b.title);
  b.innerHTML = icon(theme === "Dark" ? "sun" : "moon") + `<span>${next}</span>`;
}
function setTheme(name) {
  applyTheme(name);
  try {
    localStorage.setItem("hopterm.theme", name);
  } catch {}
}
try {
  applyTheme(localStorage.getItem("hopterm.theme"));
} catch {
  applyTheme("Dark");
}
let storageMode = "prompt";
function security() {
  modal(
    "Saved passwords",
    `<p>Use an SSH agent or sign in each time without setting up a vault.</p>
    <div class="security-modes">
    ${[
      [
        "vault",
        "Master password",
        "Recommended for saved passwords. Lock after 5 minutes of inactivity, when the device locks, or on sleep.",
      ],
      ["prompt", "Don’t save passwords", "Use an agent or enter your password each time."],
      [
        "system",
        "System credential store",
        "Use the secure store on this device. If unavailable, prompt each time.",
      ],
    ]
      .map(
        ([value, label, description]) =>
          `<label><input name="mode" type="radio" value="${value}" ${storageMode === value ? "checked" : ""}><span><strong>${label}</strong><small>${description}</small></span></label>`,
      )
      .join("")}
    </div><p>Backups need separate approval. Agents have no access to the vault.</p>
    <div class="note">Preview only. No credentials are collected or stored.</div><div class="buttons"><button data-act="dismiss">Cancel</button><button class="primary" data-act="security-choice">Apply to preview</button></div>`,
  );
}
function settings() {
  modal(
    "Settings",
    `<p>The preview remembers your theme when local storage is available.</p>
    <div class="row"><label for="theme">Theme</label><select id="theme">${["Dark", "Light", "Classic"].map((t) => `<option ${document.body.dataset.theme === t ? "selected" : ""}>${t}</option>`).join("")}</select></div>
    <div class="row"><label for="size">Terminal font size</label><select id="size">${[13, 14, 15, 16, 17, 18].map((n) => `<option ${getComputedStyle(document.body).getPropertyValue("--size").trim() === n + "px" ? "selected" : ""}>${n}px</option>`).join("")}</select></div>
    <div class="row"><label for="expanded">Expanded resource charts</label><input id="expanded" type="checkbox" ${state.expanded ? "checked" : ""}></div>
    ${option("security", "shield", "Saved passwords", { prompt: "Ask each time", vault: "Master password", system: "System store" }[storageMode])}
    ${option("backups", "cloud", "Backups", icon("right"))}
    ${option("palette", "command", "Command palette", mod + "K")}`,
  );
  $("#theme").onchange = (e) => setTheme(e.target.value);
  $("#size").onchange = (e) => document.body.style.setProperty("--size", e.target.value);
  $("#expanded").onchange = (e) => {
    state.expanded = e.target.checked;
    renderMonitor();
  };
}
function backups() {
  modal(
    "Backups",
    `<p>Keep an encrypted copy of your workspace on a server you control. Save your recovery code separately.</p>
    <div class="row"><label for="dest">Backup server</label><select id="dest"><option>homelab</option><option>sandbox</option></select></div>
    <div class="row"><span>Settings and host profiles</span><span class="mint">Included</span></div>
    <div class="row"><label for="secrets">Include saved passwords</label><input id="secrets" type="checkbox"></div>
    <div id="profiles"></div>
    <p>Private keys and trust records stay on this device.</p>
    <div class="note">Design preview only. All data is simulated. Nothing is saved or sent.</div>
    <div class="buttons"><button data-act="dismiss">Cancel</button><button class="primary" data-act="review">Review backup</button></div>`,
  );
  $("#secrets").onchange = (e) =>
    ($("#profiles").innerHTML = e.target.checked
      ? ["atlas-01", "relay-dev"]
          .map(
            (id) =>
              `<div class="row"><label for="${id}">${id}</label><input type="checkbox" id="${id}"></div>`,
          )
          .join("")
      : "");
}

function dispatch(key) {
  const [act, id] = key.split(":");
  if (act === "security") {
    security();
    return;
  }
  if (act === "security-choice") {
    storageMode = $("input[name=mode]:checked").value;
    settings();
    return;
  }
  if (act === "theme") {
    setTheme(document.body.classList.contains("dark") ? "Light" : "Dark");
    return;
  }
  if (act === "menu") {
    displayMenu(id);
    return;
  }
  if (act === "close-current") return dispatch("close:" + state.current);
  if (act === "review") {
    const count = $("#profiles").querySelectorAll(":checked").length;
    modal(
      "Review backup",
      `<p>Destination · ${esc($("#dest").value)}</p><div class="row"><span>Settings and profiles</span>6 hosts</div><div class="row"><span>Saved passwords</span>${count} selected</div><p>During setup, you’ll verify a recovery code before the first upload. The preview skips pairing and encryption.</p><div class="buttons"><button data-act="backups">Start over</button><button class="primary" data-act="simulate">Simulate backup</button></div>`,
    );
    return;
  }
  if (act === "simulate") {
    modal(
      "Backup preview complete",
      '<p>A real backup would now be downloaded and verified on this computer. No data was sent.</p><div class="buttons"><button data-act="dismiss" class="primary">Done</button></div>',
    );
    return;
  }
  if (["settings", "palette", "backups", "switch"].includes(act)) {
    if (act === "settings") settings();
    else if (act === "backups") backups();
    else picker(act === "palette");
    return;
  }
  if (dialog.open) dialog.close();
  switch (act) {
    case "fold":
      folded.has(id) ? folded.delete(id) : folded.add(id);
      filter.value = "";
      renderHosts();
      break;
    case "help":
      modal(
        "Explore HopTerm",
        '<p>In Files, run cd logs in the sample terminal. Turn off Follow terminal to pin the folder. Drop files from your desktop or paste into the file list. Downloads use your browser.</p><p>Press / to find a host. Use Ctrl or ⌘ with K for commands. Open Settings to switch between Dark, Light and Classic.</p><div class="note">This design study has no live shell, real transfers or network access.</div>',
      );
      break;
    case "rail":
      document.body.classList.toggle("closed");
      break;
    case "open":
      openHost(id);
      break;
    case "close":
      state.tabs = state.tabs.filter((t) => t !== id);
      if (!state.tabs.length) state.tabs.push("Local");
      if (state.split?.includes(id)) state.split = null;
      if (id === state.current) state.current = state.tabs.at(-1);
      render();
      break;
    case "split": {
      const other =
        state.tabs.find((t) => t !== state.current) || (state.current === "Local" ? "atlas-01" : "Local");
      if (!state.tabs.includes(other)) state.tabs.push(other);
      state.split = state.split ? null : [state.current, other];
      render();
      break;
    }
    case "files":
    case "hosts":
      state.files = act === "files";
      document.body.classList.remove("closed");
      renderChrome();
      if (state.files) Files.focus();
      break;
    case "pause":
      if (!state.paused.delete(state.current)) state.paused.add(state.current);
      renderMonitor();
      break;
    case "collapse":
      state.expanded = false;
      renderMonitor();
      break;
    case "expand":
      state.expanded = true;
      renderMonitor();
      break;
  }
}
function focusPane(e) {
  const p = e.target.closest(".pane");
  if (!p || p.dataset.host === state.current) return;
  state.current = p.dataset.host;
  document.querySelectorAll(".pane").forEach((x) => x.classList.toggle("active", x === p));
  renderChrome();
}
document.addEventListener("focusin", focusPane);
$("#panes").addEventListener("keydown", (e) => {
  if (!e.target.matches(".commandline input") || e.key !== "Enter" || e.isComposing) return;
  e.preventDefault();
  const pane = e.target.closest(".pane");
  const h = get(pane.dataset.host);
  const session = Remote.open(h);
  const before = session.version;
  Remote.command(session, e.target.value);
  pane.outerHTML = terminal(h);
  const next = document.querySelector(`.pane[data-host="${h.id}"]`);
  next.querySelector("input").focus({ preventScroll: true });
  next.scrollTop = next.scrollHeight;
  if (state.files && h.id === state.current && before !== session.version) Files.show(h, true);
});
// Never hand an external desktop drop to the browser's file navigation.
for (const event of ["dragover", "drop"]) document.addEventListener(event, (e) => e.preventDefault());

const menus = {
  Session: [
    ["switch", "add", "Open session…"],
    ["open:Local", "terminal", "Local terminal"],
    ["close-current", "close", "Close tab"],
  ],
  View: [
    ["hosts", "server", "Hosts"],
    ["files", "folder", "File explorer"],
    ["rail", "rail", "Toggle sidebar"],
    ["split", "split", "Toggle split"],
  ],
  Tools: [
    ["palette", "command", "Commands…"],
    ["security", "shield", "Saved passwords…"],
    ["backups", "cloud", "Backups…"],
    ["settings", "settings", "Settings…"],
  ],
  Help: [["help", "terminal", "Explore HopTerm"]],
};
$("#menus").innerHTML = Object.keys(menus)
  .map((k) => `<div class="menubox"><button aria-expanded="false" data-act="menu:${k}">${k}</button></div>`)
  .join("");
function closeMenu() {
  $("#menu")?.remove();
  document.querySelectorAll(".menubox>button").forEach((b) => b.setAttribute("aria-expanded", "false"));
}
function displayMenu(id) {
  const b = byAction("menu:" + id);
  const active = b.getAttribute("aria-expanded") === "true";
  closeMenu();
  if (active) return;
  b.setAttribute("aria-expanded", "true");
  b.insertAdjacentHTML(
    "afterend",
    `<div id="menu">${menus[id].map((entry) => option(...entry)).join("")}</div>`,
  );
}
document.addEventListener("click", (e) => {
  if (!e.target.closest(".menubox>button")) closeMenu();

  const button = e.target.closest("[data-act]");
  if (button) dispatch(button.dataset.act);
  else if (e.target === dialog) dialog.close();
  else focusPane(e);
});
document.addEventListener("keydown", (e) => {
  if (dialog.open) return;
  if (e.key === "Escape" && $("#menu")) {
    closeMenu();
    return;
  }
  if ((e.metaKey || e.ctrlKey) && ["k", ","].includes(e.key.toLowerCase())) {
    e.preventDefault();
    dispatch(e.key === "," ? "settings" : "palette");
  } else if (e.key === "/" && e.target.tagName !== "INPUT") {
    e.preventDefault();
    dispatch("hosts");
    filter.focus();
  } else if (e.key === "Escape" && innerWidth <= 850) document.body.classList.add("closed");
});
render();
setInterval(() => {
  const h = get(state.current);
  if (h.local || state.paused.has(h.id) || document.hidden) return;
  ticks.set(h.id, ticks.get(h.id) + 1);
  renderMonitor(true);
}, 2000);
