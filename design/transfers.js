// File references live only for this page. No upload ever leaves the browser.
"use strict";
const Files = (() => {
  const panel = document.querySelector("#remote");
  let current = null,
    serial = 0,
    dragView = null;
  const path = Remote.path;
  const finished = (j) => ["done", "cancelled", "skipped"].includes(j.status);
  const collision = (dest, name) => dest.children.some((e) => e.name === name);
  const validName = (name) =>
    name && name !== "." && name !== ".." && !/[\\/\x00-\x1f\x7f\u202a-\u202e\u2066-\u2069]/u.test(name);
  const size = (bytes) =>
    bytes < 1024
      ? bytes + " B"
      : bytes < 1048576
        ? Math.ceil(bytes / 1024) + " KB"
        : (bytes / 1048576).toFixed(1) + " MB";
  function button(op, glyph, label) {
    return `<button data-job="${op}" title="${label}" aria-label="${label}">${glyph ? icon(glyph) : label}</button>`;
  }
  function note(text) {
    const status = panel.querySelector(".notice");
    if (status) status.textContent = text;
  }
  function drawQueue(view) {
    if (current !== view) return;
    const jobs = view.s.jobs;
    const queue = panel.querySelector(".transfers");
    queue.hidden = !jobs.length;
    if (queue.hidden) {
      queue.replaceChildren();
      return;
    }
    const header = `<div class="flex"><strong>Uploads</strong>${jobs.some(finished) ? '<button class="end" data-clear>Clear finished</button>' : ""}</div>`;
    queue.innerHTML =
      header +
      jobs
        .map((j) => {
          const label = j.status === "done" ? "In preview" : j.status === "skipped" ? "Skipped" : "Cancelled";
          let controls;
          if (j.status === "conflict") {
            controls =
              '<span class="sand">Already exists</span>' +
              button("both", "", "Keep both") +
              button("skip", "", "Skip");
          } else if (finished(j)) {
            controls =
              `<span class="${j.status === "done" ? "mint" : "dim"}">${label}</span>` +
              (j.status === "done" ? "" : button("retry", "", "Retry"));
          } else {
            controls =
              `<progress aria-label="Preview upload" max="100" value="${j.percent}"></progress><span data-percent>${j.percent}%</span>` +
              (j.status === "paused"
                ? button("resume", "play", "Resume")
                : button("pause", "pause", "Pause")) +
              button("cancel", "close", "Cancel");
          }
          return `<div class="job" data-id="${j.id}"><div>${esc(j.name)} <span class="dim">→ ${esc(j.path)}</span></div><div class="flex">${controls}</div></div>`;
        })
        .join("");
  }
  function advance(s) {
    const j = s.jobs.find((j) => j.status === "copy");
    if (!j) {
      clearInterval(s.timer);
      s.timer = null;
      return;
    }
    j.percent += 10;
    const here = current?.s === s;
    if (j.percent < 100) {
      const row = here && panel.querySelector(`[data-id="${j.id}"]`);
      if (row) {
        row.querySelector("progress").value = j.percent;
        row.querySelector("[data-percent]").textContent = j.percent + "%";
      }
      return;
    }
    if (collision(j.dest, j.name)) j.status = "conflict";
    else {
      j.dest.children.push({ ...j.entry, name: j.name });
      j.status = "done";
      if (here && s.trail.at(-1) === j.dest) drawList(current);
    }
    if (here) drawQueue(current);
  }
  function update(view) {
    const s = view.s;
    if (!s.timer && s.jobs.some((j) => j.status === "copy")) s.timer = setInterval(() => advance(s), 120);
    drawQueue(view);
  }
  function changeJob(view, j, command) {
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
        } while (collision(j.dest, j.name));
        j.status = "copy";
        j.percent = 0;
        break;
      }
      case "retry":
        j.status = collision(j.dest, j.name) ? "conflict" : "copy";
        j.percent = 0;
        break;
    }
    update(view);
  }
  // Capture browser-provided handles synchronously during drop/paste. A drag
  // cannot be resumed against a different host, folder or connection view.
  function offer(data) {
    if (!data) return [];
    const items = Array.from(data.items || []).filter((i) => i.kind === "file");
    if (!items.length) return Array.from(data.files || []).map((file) => ({ file }));
    return items.map((item) => {
      const entry = item.webkitGetAsEntry?.();
      // Request the handle before leaving the drop event. File URLs can
      // reject legacy directory reads even when a modern handle works.
      if (entry?.isDirectory) {
        const handle = item.getAsFileSystemHandle?.().catch(() => null);
        return { entry, handle };
      }
      return { file: item.getAsFile() };
    });
  }
  async function collect(entries, valid) {
    // Directory readers may return only a batch. Preserve empty subdirectories.
    let remaining = 1000;
    async function read(item, depth = 0) {
      if (!valid()) throw Error("Destination changed. Try again.");
      if (--remaining < 0 || depth > 24) throw Error("Preview limit reached. Choose fewer files.");
      const entry = item.entry;
      const handle = item.handle && (await item.handle);
      const name = handle?.name ?? entry?.name ?? item.file?.name;
      if (!validName(name)) throw Error("Unsupported filename or clipboard item.");
      if (handle?.kind === "directory") {
        const result = Remote.folder(name);
        for await (const child of handle.values()) {
          result.children.push(await read({ handle: child }, depth + 1));
        }
        return result;
      }
      if (handle?.kind === "file") return { name, blob: await handle.getFile() };
      if (!entry?.isDirectory) {
        const blob = item.file || (await new Promise((ok, fail) => entry.file(ok, fail)));
        return { name, blob };
      }
      const result = Remote.folder(name);
      const reader = entry.createReader();
      while (true) {
        const batch = await new Promise((ok, fail) => reader.readEntries(ok, fail));
        if (!batch.length) break;
        for (const child of batch) result.children.push(await read({ entry: child }, depth + 1));
      }
      return result;
    }
    const results = [];
    for (const entry of entries) results.push(await read(entry));
    return results;
  }
  function live(view) {
    return (
      view === current &&
      view.version === view.s.version &&
      !panel.hidden &&
      !document.body.classList.contains("closed")
    );
  }
  async function enqueue(view, entries, folder) {
    if (!live(view)) return;
    if (!entries.length) {
      note("No files received. Use Upload or drop files from your desktop.");
      return;
    }
    const trail = folder ? [...view.s.trail, folder] : view.s.trail;
    const dest = trail.at(-1);
    try {
      const results = await collect(entries, () => live(view));
      if (!live(view)) return;
      for (const entry of results) {
        view.s.jobs.push({
          id: ++serial,
          dest,
          path: path(trail),
          entry,
          name: entry.name,
          status: collision(dest, entry.name) ? "conflict" : "copy",
          percent: 0,
        });
      }
      update(view);
      note("Preview only. Files stay in this tab until reload.");
      const q = panel.querySelector(".transfers");
      q.scrollTop = q.scrollHeight;
    } catch (e) {
      if (live(view))
        note(e instanceof DOMException ? "Could not read that selection. Try Upload." : e.message);
    }
  }
  function selectFiles(view) {
    const input = document.createElement("input");
    input.type = "file";
    input.multiple = true;
    input.onchange = () =>
      enqueue(
        view,
        Array.from(input.files).map((file) => ({ file })),
      );
    input.click();
  }
  function fileURL(entry) {
    // Force download semantics even for HTML or SVG dropped by the user.
    const url = URL.createObjectURL(entry.blob.slice(0, entry.blob.size, "application/octet-stream"));
    setTimeout(() => URL.revokeObjectURL(url), 120000);
    return url;
  }
  function download(item) {
    if (!item?.blob) return;
    const a = document.createElement("a");
    a.href = fileURL(item);
    a.download = item.name;
    a.click();
    note("Download handed to your browser.");
  }
  function drawList(view) {
    const s = view.s;
    const items = panel.querySelector(".items");
    const keep = items.scrollTop;
    const focused = items.contains(document.activeElement);
    view.list = [...s.trail.at(-1).children].sort(
      (a, b) => Number(!!b.children) - Number(!!a.children) || a.name.localeCompare(b.name),
    );
    items.innerHTML =
      view.list
        .map(
          (
            entry,
            i,
          ) => `<button class="file" data-name="${esc(entry.name)}" data-index="${i}" title="${esc(entry.name)}"
       ${entry.children ? "data-folder" : 'draggable="true"'}>
       ${icon(entry.children ? "folder" : "file")}<span class="fname">${esc(entry.name)}</span>
       <span class="end">${entry.children ? icon("right") : size(entry.blob.size)}</span></button>`,
        )
        .join("") || '<div class="hint">Empty folder</div>';
    highlight(view);
    items.scrollTop = keep;
    if (focused) items.focus({ preventScroll: true });
  }
  function highlight(view) {
    const selected = view.s.selection;
    panel.querySelectorAll(".file:not([data-folder])").forEach((row) => {
      const marked = selected.has(row.dataset.name);
      row.classList.toggle("chosen", marked);
      row.setAttribute("aria-pressed", String(marked));
    });
    panel.querySelector("[data-download]").disabled = selected.size !== 1;
  }

  function show(h, visible) {
    current = null;
    panel.hidden = !visible;
    panel.replaceChildren();
    if (!visible) return;
    if (h.local) {
      panel.innerHTML =
        '<p class="hint">Open a server tab to browse its files.</p><button class="secondary" data-act="hosts">Show hosts</button>';
      return;
    }
    const s = Remote.open(h);
    const view = (current = { s, version: s.version });
    panel.innerHTML = `<div class="remote-host">${icon("lock")}<strong>${esc(s.host)}</strong><span class="end">SFTP</span></div>
     <div class="address"><button data-up title="Parent folder" aria-label="Parent folder" ${s.trail.length === 1 ? "disabled" : ""}>${icon("up")}</button>
       <input aria-label="Server path" spellcheck="false" autocomplete="off" value="${esc(path(s.trail))}">
       <button data-go title="Go to path" aria-label="Go to path">${icon("arrow")}</button></div>
     <label class="follow" title="Browsing another folder pins it. Turn Follow terminal back on to return."><input type="checkbox" id="follow" ${s.follow ? "checked" : ""}>Follow terminal<span class="end">${s.follow ? "" : "Pinned"}</span></label>
     <div class="filebar"><button class="secondary" data-upload>${icon("upload")}Upload</button>
       <button class="secondary" data-download disabled>${icon("download")}Download</button></div>
     <div class="contents"><div class="filehead">Name<span class="end">Size</span></div>
        <div class="items" tabindex="0" aria-label="Files in ${esc(path(s.trail))}"></div>
        <div class="drop-tip">Drop here or paste files <kbd>${mod}V</kbd></div></div>
     <div class="transfers" hidden></div>
     <div class="notice" role="status">Preview only. Files stay in this tab until reload.</div>`;
    drawList(view);
    drawQueue(view);
    const input = panel.querySelector(".address input");
    const go = (trail) => {
      if (!trail) {
        note("Folder unavailable in this preview.");
        return;
      }
      Remote.setView(s, trail, false);
      show(h, true);
      focus();
    };
    view.go = go;
    input.onkeydown = (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        go(Remote.resolve(s, input.value, s.trail));
      }
      if (e.key === "Escape") {
        e.stopPropagation();
        input.value = path(s.trail);
        focus();
      }
    };
    panel.querySelector("[data-go]").onclick = () => go(Remote.resolve(s, input.value, s.trail));
    panel.querySelector("[data-up]").onclick = () => go(s.trail.slice(0, -1));
    panel.querySelector("#follow").onchange = (e) => {
      const on = e.target.checked;
      Remote.setView(s, on ? s.cwd : s.trail, on);
      show(h, true);
      panel.querySelector("#follow").focus();
    };
    panel.querySelector("[data-upload]").onclick = () => selectFiles(view);
    panel.querySelector("[data-download]").onclick = () =>
      download(view.list.find((e) => s.selection.has(e.name)));
    panel.querySelector(".drop-tip").onclick = focus;
    panel.querySelector(".items").onclick = (e) => {
      if (!e.target.closest(".file")) {
        s.selection.clear();
        highlight(view);
        focus();
      }
    };
  }
  function focus() {
    panel.querySelector(".items")?.focus({ preventScroll: true });
  }
  panel.addEventListener("click", (e) => {
    const b = e.target.closest("button");
    if (!b || !current || !panel.contains(b)) return;
    const { s, list } = current;
    if (b.dataset.job) {
      const id = Number(b.closest(".job").dataset.id);
      changeJob(
        current,
        s.jobs.find((j) => j.id === id),
        b.dataset.job,
      );
    } else if (b.hasAttribute("data-clear")) {
      s.jobs = s.jobs.filter((j) => !finished(j));
      drawQueue(current);
    } else if (b.matches(".file")) {
      const entry = list[b.dataset.index];
      if (entry.children) current.go([...s.trail, entry]);
      else {
        s.selection.clear();
        s.selection.add(entry.name);
        highlight(current);
      }
    }
  });
  panel.addEventListener("keydown", (e) => {
    if (!current || !e.target.closest(".items")) return;
    const rows = Array.from(panel.querySelectorAll(".file"));
    const index = rows.indexOf(e.target.closest(".file"));
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      rows[Math.max(0, Math.min(rows.length - 1, index + (e.key === "ArrowDown" ? 1 : -1)))]?.focus();
    }
    if (e.key === "Backspace") {
      e.preventDefault();
      panel.querySelector("[data-up]").click();
    }
  });
  panel.addEventListener("paste", (e) => {
    if (!current || !live(current) || !e.target.closest(".items") || document.querySelector("dialog[open]"))
      return;
    e.preventDefault();
    enqueue(current, offer(e.clipboardData));
  });
  function target(e) {
    const row = e.target.closest("[data-folder]");
    const folder = row && current?.list[row.dataset.index];
    return { row, folder };
  }
  function clear() {
    panel.querySelector(".contents")?.classList.remove("dropping");
    panel.querySelector("[data-target]")?.removeAttribute("data-target");
    const tip = panel.querySelector(".drop-tip");
    if (tip && tip.dataset.previous) {
      tip.innerHTML = tip.dataset.previous;
      delete tip.dataset.previous;
    }
  }
  function inbound(e) {
    return (
      Array.from(e.dataTransfer.types).includes("Files") &&
      !Array.from(e.dataTransfer.types).includes("application/x-hopterm-outbound")
    );
  }
  panel.addEventListener("dragover", (e) => {
    e.preventDefault();
    if (!current || !live(current) || !inbound(e) || !e.target.closest(".contents")) {
      clear();
      e.dataTransfer.dropEffect = "none";
      return;
    }
    if (!dragView) dragView = current;
    if (dragView !== current) {
      e.dataTransfer.dropEffect = "none";
      return;
    }
    e.dataTransfer.dropEffect = "copy";
    const { row, folder } = target(e);
    panel.querySelector(".contents").classList.add("dropping");
    panel.querySelector("[data-target]")?.removeAttribute("data-target");
    if (row) row.setAttribute("data-target", "");
    const tip = panel.querySelector(".drop-tip");
    if (!tip.dataset.previous) tip.dataset.previous = tip.innerHTML;
    tip.textContent = "Copy to " + path(folder ? [...current.s.trail, folder] : current.s.trail);
  });
  panel.addEventListener("dragleave", (e) => {
    if (!panel.contains(e.relatedTarget)) clear();
  });
  document.addEventListener("dragleave", (e) => {
    if (!e.relatedTarget && e.clientX === 0 && e.clientY === 0) dragView = null;
  });
  document.addEventListener("drop", (e) => {
    const original = dragView;
    dragView = null;
    clear();
    if (
      !current ||
      !live(current) ||
      !inbound(e) ||
      !panel.contains(e.target) ||
      !e.target.closest(".contents")
    )
      return;
    if (original && original !== current) {
      note("Folder changed. Drop again to confirm.");
      return;
    }
    e.preventDefault();
    focus();
    enqueue(current, offer(e.dataTransfer), target(e).folder);
  });
  // Chromium can offer one named file to a desktop drag target. The Download
  // button uses a normal browser download when that extension is unavailable.
  panel.addEventListener("dragstart", (e) => {
    const row = e.target.closest('.file[draggable="true"]');
    if (!row || !current || !live(current)) {
      e.preventDefault();
      return;
    }
    const file = current.list[row.dataset.index];
    if (!file?.blob) {
      e.preventDefault();
      return;
    }
    e.dataTransfer.effectAllowed = "copy";
    e.dataTransfer.setData("application/x-hopterm-outbound", "1");
    e.dataTransfer.setData(
      "DownloadURL",
      "application/octet-stream:" + file.name.replaceAll(":", "_") + ":" + fileURL(file),
    );
    note("If your desktop declines the drop, use Download.");
  });
  document.addEventListener("dragend", () => {
    dragView = null;
    clear();
  });
  return { show, focus };
})();
