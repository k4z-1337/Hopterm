// Offline preview. Entries describe sample rows only. No filesystem, shell or network access.
(() => {
  "use strict";
  const file = (name, size) => ({ name, size });
  const folder = (name, ...children) => ({ name, children });
  const local = folder(
    "~",
    folder("Desktop", file("notes.txt", "2 KB")),
    folder("Documents", folder("Projects"), file("layout.pdf", "820 KB")),
    folder(
      "Downloads",
      folder("Assets", file("logo.svg", "6 KB"), file("banner.png", "250 KB")),
      folder("Reports", file("weekly.csv", "82 KB")),
      file("release.zip", "14.2 MB"),
      file("config.toml", "3 KB"),
      file("README.md", "4 KB"),
      file("status.json", "7 KB"),
    ),
  );
  const states = new Map();
  const opposite = (side) => (side === "local" ? "remote" : "local");
  const path = (trail) => trail.map((f) => f.name).join("/") || "/";
  const items = (state, side) => state[side].trail.at(-1).children;
  const collides = (dest, name) => dest.children.some((e) => e.name === name);
  const finished = (j) => ["done", "cancelled", "skipped"].includes(j.status);
  let active = null;
  let nextId = 0;

  function newState(h) {
    const app = folder(
      "app",
      folder("backups", file("daily.tar.gz", "31.4 MB")),
      folder("logs", file("access.log", "1.4 MB"), file("error.log", "14 KB")),
      folder("public", file("index.html", "9 KB"), file("style.css", "5 KB")),
      file("server.log", "386 KB"),
      file("config.toml", "6 KB"),
      file("compose.yaml", "2 KB"),
      file("version.txt", "48 B"),
    );
    const srv = folder("srv", app, folder("releases"));
    const root = folder("", folder("home", folder(h.user)), srv, folder("tmp"));
    return {
      host: h.user + "@" + h.name,
      local: { trail: [local, local.children[2]], selected: new Set(["release.zip"]) },
      remote: { trail: [root, srv, app], selected: new Set(["server.log"]) },
      jobs: [],
      timer: null,
    };
  }

  function button(act, glyph, title) {
    return (
      '<button data-job="' +
      act +
      '" title="' +
      title +
      '" aria-label="' +
      title +
      '">' +
      (glyph ? icon(glyph) : title) +
      "</button>"
    );
  }

  function drawQueue(view) {
    const { root, state } = view;
    const jobs = state.jobs;
    const queue = root.querySelector(".transfers");
    queue.innerHTML =
      '<div class="flex"><h3>Transfers</h3><span class="dim">Simulated</span>' +
      (jobs.some(finished) ? '<button class="end" data-clear>Clear finished</button>' : "") +
      "</div>" +
      (jobs.length
        ? ""
        : '<div class="muted" style="margin-top:5px">Drag sample files or folders between panes, or select a file and use Upload or Download.</div>');
    for (const j of jobs) {
      const label = j.side === "local" ? "Upload" : "Download";
      const target = j.side === "local" ? state.host + " " + j.path : j.path;
      let controls;
      if (j.status === "conflict") {
        controls =
          '<span class="sand">Already exists</span>' +
          button("both", "", "Keep both") +
          button("skip", "", "Skip");
      } else if (finished(j)) {
        controls =
          j.status === "done"
            ? '<span class="mint">' + icon("check") + " Copied</span>"
            : '<span class="dim">' +
              (j.status === "cancelled" ? "Cancelled" : "Skipped") +
              "</span>" +
              button("retry", "", "Retry");
      } else {
        controls =
          '<progress aria-label="Transfer progress" max="100" value="' +
          j.percent +
          '"></progress>' +
          "<span data-percent>" +
          j.percent +
          "%</span>" +
          (j.status === "paused" ? button("resume", "play", "Resume") : button("pause", "pause", "Pause")) +
          button("cancel", "close", "Cancel transfer");
      }
      queue.insertAdjacentHTML(
        "beforeend",
        '<div class="job" data-id="' +
          j.id +
          '">' +
          '<span class="mint" title="' +
          label +
          '">' +
          icon(label.toLowerCase()) +
          "</span>" +
          "<span>" +
          esc(j.name) +
          '</span><span class="dim" style="margin-right:auto">→ ' +
          esc(target) +
          "</span>" +
          controls +
          "</div>",
      );
    }
  }

  function tick(state) {
    const j = state.jobs.find((job) => job.status === "copy");
    if (!j) {
      clearInterval(state.timer);
      state.timer = null;
      return;
    }
    const here = active?.root.isConnected && active.state === state;
    j.percent += 5;
    if (j.percent < 100) {
      const row = here && active.root.querySelector('[data-id="' + j.id + '"]');
      if (row) {
        row.querySelector("progress").value = j.percent;
        row.querySelector("[data-percent]").textContent = j.percent + "%";
      }
      return;
    }
    // Check again at commit. A second tab may have copied the same local name.
    if (collides(j.dest, j.name)) {
      j.status = "conflict";
    } else {
      j.dest.children.push({ ...j.entry, name: j.name });
      j.status = "done";
      const target = opposite(j.side);
      if (active?.root.isConnected && active.state[target].trail.at(-1) === j.dest) {
        active.drawTree(target);
      }
    }
    if (here) drawQueue(active);
  }

  function update(view) {
    const s = view.state;
    if (!s.timer && s.jobs.some((j) => j.status === "copy")) {
      s.timer = setInterval(() => tick(s), 125);
    }
    drawQueue(view);
  }

  function queueCopies(view, side, entries, folderTarget) {
    const s = view.state;
    const trail = s[opposite(side)].trail.slice();
    if (folderTarget) trail.push(folderTarget);
    const dest = trail.at(-1);
    for (const entry of entries) {
      s.jobs.push({
        id: ++nextId,
        side,
        dest,
        path: path(trail),
        entry: structuredClone(entry),
        name: entry.name,
        status: collides(dest, entry.name) ? "conflict" : "copy",
        percent: 0,
      });
    }
    update(view);
    const panel = view.root.querySelector(".transfers");
    panel.scrollTop = panel.scrollHeight;
  }

  function changeJob(view, id, command) {
    const j = view.state.jobs.find((job) => job.id === id);
    if (!j) return;
    switch (command) {
      case "pause":
        j.status = "paused";
        break;
      case "resume":
        j.status = "copy";
        break;
      case "cancel":
        j.status = "cancelled";
        break;
      case "skip":
        j.status = "skipped";
        break;
      case "both": {
        const dot = j.entry.children ? -1 : j.entry.name.lastIndexOf(".");
        const stem = dot > 0 ? j.entry.name.slice(0, dot) : j.entry.name;
        const suffix = dot > 0 ? j.entry.name.slice(dot) : "";
        let n = 2;
        do {
          j.name = stem + " (" + n++ + ")" + suffix;
        } while (collides(j.dest, j.name));
        j.status = "copy";
        j.percent = 0;
        break;
      }
      case "retry":
        j.status = collides(j.dest, j.name) ? "conflict" : "copy";
        j.percent = 0;
        break;
    }
    update(view);
  }

  window.renderFiles = function renderFiles(h) {
    const panes = document.getElementById("panes");
    active = null;
    const root = document.createElement("section");
    root.className = "explorer";
    root.setAttribute("aria-label", "File explorer");
    panes.replaceChildren(root);
    root.innerHTML =
      '<div class="filebar"><h2>Files</h2>' +
      (h.local ? "" : '<span class="flex mint" style="font-size:12px">' + icon("lock") + " SFTP</span>") +
      '<button class="secondary" data-act="hosts">' +
      icon("terminal") +
      "<span>Back to terminal</span></button></div>";
    if (h.local) {
      root.insertAdjacentHTML("beforeend", "<p>Select a remote session to open its files.</p>");
      return;
    }
    const key = JSON.stringify([h.id, h.name, h.user]);
    if (!states.has(key)) states.set(key, newState(h));
    const state = states.get(key);
    const view = (active = { root, state, drawTree });
    let drag;
    root.insertAdjacentHTML(
      "beforeend",
      '<div class="trees"><section class="tree" data-side="local"></section>' +
        '<section class="tree" data-side="remote"></section></div>' +
        '<section class="transfers" aria-label="Simulated transfers"></section>',
    );
    const tree = (side) => root.querySelector('[data-side="' + side + '"]');
    const selected = (side) => items(state, side).filter((e) => state[side].selected.has(e.name));
    function drawTree(side) {
      const isLocal = side === "local";
      const pane = tree(side);
      const { trail } = state[side];
      const action = isLocal ? "Upload" : "Download";
      const title = isLocal ? "This computer" : state.host;
      const scroll = pane.querySelector(".items")?.scrollTop || 0;
      pane.setAttribute("aria-label", title);
      pane.innerHTML =
        '<div class="tree-head"><span class="flex" style="min-width:0">' +
        '<span class="' +
        (isLocal ? "blue" : "mint") +
        '">' +
        icon(isLocal ? "laptop" : "server") +
        "</span>" +
        '<span style="overflow-wrap:anywhere">' +
        esc(title) +
        "</span></span>" +
        '<button class="secondary" data-copy="' +
        side +
        '">' +
        icon(action.toLowerCase()) +
        "<span>" +
        action +
        "</span></button></div>" +
        '<div class="path"><button data-up aria-label="Parent folder" title="Parent folder" ' +
        (trail.length === 1 ? "disabled" : "") +
        ">" +
        icon("up") +
        "</button>" +
        '<span style="overflow-wrap:anywhere">' +
        esc(path(trail)) +
        "</span></div>" +
        '<div class="items">' +
        (items(state, side)
          .map(
            (e, i) =>
              '<button class="file" draggable="true" data-index="' +
              i +
              '" data-name="' +
              esc(e.name) +
              '" ' +
              (e.children ? 'data-folder title="Open folder or drag to copy"' : "") +
              ">" +
              '<span class="' +
              (e.children ? "blue" : "dim") +
              '">' +
              icon(e.children ? "folder" : "file") +
              "</span>" +
              '<span class="fname">' +
              esc(e.name) +
              '</span><span class="end">' +
              (e.children ? icon("right") : esc(e.size)) +
              "</span></button>",
          )
          .join("") || '<div class="hint">Empty folder · Drop here</div>') +
        "</div>";
      pane.querySelector(".items").scrollTop = scroll;
      highlight(side);
    }

    function highlight(side) {
      const pane = tree(side);
      pane.querySelectorAll(".file").forEach((row) => {
        const marked = state[side].selected.has(row.dataset.name);
        row.classList.toggle("chosen", marked);
        if (!row.hasAttribute("data-folder")) row.setAttribute("aria-pressed", String(marked));
      });
      pane.querySelector("[data-copy]").disabled = !selected(side).length;
    }

    root.addEventListener("click", (e) => {
      const b = e.target.closest("button");
      if (!b || active !== view) return;
      if (b.hasAttribute("data-job")) {
        changeJob(view, Number(b.closest(".job").dataset.id), b.dataset.job);
        return;
      }
      if (b.hasAttribute("data-clear")) {
        state.jobs = state.jobs.filter((j) => !finished(j));
        drawQueue(view);
        return;
      }
      const side = b.closest(".tree")?.dataset.side;
      if (!side) return;
      const { trail, selected: selection } = state[side];
      if (b.dataset.copy) {
        queueCopies(view, side, selected(side));
        return;
      }
      if (b.hasAttribute("data-up")) {
        if (trail.length > 1) trail.pop();
      } else if (b.matches(".file")) {
        const entry = items(state, side)[b.dataset.index];
        if (entry.children) trail.push(entry);
        else {
          if (!e.ctrlKey && !e.metaKey) selection.clear();
          if (selection.has(entry.name)) selection.delete(entry.name);
          else selection.add(entry.name);
          highlight(side);
          return;
        }
      } else return;
      selection.clear();
      drawTree(side);
      tree(side).querySelector(".items").scrollTop = 0;
    });

    function clearTargets() {
      root.querySelectorAll(".tree.over").forEach((p) => p.classList.remove("over"));
      root.querySelectorAll("[data-target]").forEach((b) => {
        b.removeAttribute("data-target");
        b.style.outline = "";
      });
    }
    root.addEventListener("dragstart", (e) => {
      const row = e.target.closest(".file");
      if (!row || active !== view) return;
      const side = row.closest(".tree").dataset.side;
      const entry = items(state, side)[row.dataset.index];
      drag = { side, entries: state[side].selected.has(entry.name) ? selected(side) : [entry] };
      e.dataTransfer.effectAllowed = "copy";
      e.dataTransfer.setData("application/x-hopterm-preview", "sample");
    });
    root.addEventListener("dragover", (e) => {
      e.preventDefault();
      clearTargets();
      const pane = e.target.closest(".tree");
      const valid = drag && active === view && pane?.dataset.side === opposite(drag.side);
      e.dataTransfer.dropEffect = valid ? "copy" : "none";
      if (!valid) return;
      pane.classList.add("over");
      const folderRow = e.target.closest("[data-folder]");
      if (folderRow) {
        folderRow.dataset.target = "";
        folderRow.style.outline = "1px solid var(--mint)";
      }
    });
    root.addEventListener("dragleave", (e) => {
      if (!root.contains(e.relatedTarget)) clearTargets();
    });
    root.addEventListener("dragend", () => {
      drag = null;
      clearTargets();
    });
    root.addEventListener("drop", (e) => {
      e.preventDefault();
      clearTargets();
      const side = e.target.closest(".tree")?.dataset.side;
      if (active === view && drag && side === opposite(drag.side)) {
        const row = e.target.closest("[data-folder]");
        queueCopies(view, drag.side, drag.entries, row && items(state, side)[row.dataset.index]);
      }
      drag = null;
    });
    drawTree("local");
    drawTree("remote");
    drawQueue(view);
  };
})();
