// Per-host filesystem for the offline study. Files supplied by the user stay in memory.
"use strict";
const Remote = (() => {
  const sessions = new Map();
  const folder = (name, ...children) => ({ name, children });
  const localPath = (trail) => trail.map((entry) => entry.name).join("/") || "/";
  const sample = (name, data) => ({ name, blob: new Blob([data], { type: "text/plain" }) });
  function open(h) {
    if (sessions.has(h.id)) return sessions.get(h.id);
    const home = folder(h.user);
    const app = folder(
      "app",
      folder("backups", sample("manifest.txt", "Offline sample\n")),
      folder("logs", sample("access.log", "GET /api/v2/stations 200\n"), sample("error.log", "")),
      folder(
        "public",
        sample("index.html", "<!doctype html><title>Sample</title>"),
        sample("style.css", "body { margin: 0; }"),
      ),
      sample("compose.yaml", "services: {}\n"),
      sample("config.toml", "port = 8000\n"),
      sample(
        "server.log",
        "08:48:51  GET  /assets/map.svg    200    4ms\n08:49:07  GET  /api/v2/stations   200   17ms\n08:49:09  GET  /favicon.ico       304    1ms\n",
      ),
      sample("version.txt", "1.4.2\n"),
    );
    const srv = folder("srv", app, folder("releases"));
    const root = folder("", folder("home", home), srv, folder("tmp"), folder("var", folder("log")));
    const cwd = [root, srv, app];
    const s = {
      host: h.user + "@" + h.id,
      home: "/home/" + h.user,
      root,
      cwd,
      trail: cwd,
      follow: true,
      version: 0,
      jobs: [],
      timer: null,
      selection: new Set(),
      history: [],
      previous: null,
    };
    sessions.set(h.id, s);
    return s;
  }
  function resolve(s, input, base) {
    if (!input) return null;
    if (input === "~" || input.startsWith("~/")) input = s.home + input.slice(1);
    const trail = input.startsWith("/") ? [s.root] : [...base];
    for (const part of input.split("/")) {
      if (!part || part === ".") continue;
      if (part === "..") {
        if (trail.length > 1) trail.pop();
        continue;
      }
      const next = trail.at(-1).children.find((x) => x.children && x.name === part);
      if (!next) return null;
      trail.push(next);
    }
    return trail;
  }
  function setView(s, trail, follow) {
    s.follow = follow;
    s.version++;
    s.trail = trail;
    s.selection.clear();
  }
  function command(s, raw) {
    const text = raw.trim();
    const dir = localPath(s.cwd);
    let output = "";
    if (text === "clear") {
      s.history.length = 0;
      s.cleared = true;
      return;
    }
    if (text === "pwd") output = dir;
    else if (text === "ls" || text === "ls -lh")
      output = s.cwd
        .at(-1)
        .children.map((x) => x.name + (x.children ? "/" : ""))
        .join("  ");
    else if (text === "cd" || text.startsWith("cd ")) {
      const name = text.slice(2).trim() || "~";
      const next = name === "-" ? s.previous : resolve(s, name, s.cwd);
      if (next) {
        s.previous = s.cwd;
        s.cwd = next;
        if (s.follow) setView(s, next, true);
        if (name === "-") output = localPath(next);
      } else output = "cd: no such directory in this preview";
    } else if (text) output = "Offline preview · Try cd logs, cd .., cd /srv/app, pwd, ls or clear.";
    s.history.push({ dir, text, output });
    if (s.history.length > 80) s.history.shift();
  }
  return { open, resolve, path: localPath, setView, command, folder };
})();
