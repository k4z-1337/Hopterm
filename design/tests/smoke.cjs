"use strict";

// See docs/releases.md to run the offline preview checks. No server or credentials required.
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const path = require("node:path");
const { pathToFileURL } = require("node:url");

const entry = pathToFileURL(path.resolve(__dirname, "../index.html")).href;
const chrome = process.env.CHROME_PATH;

async function exercise(page) {
  const loc = (selector) => page.locator(selector);
  const item = (name) => loc('#remote .file[data-name="' + name + '"]');
  const tab = (id) => loc('#tabs [data-act="open:' + id + '"]');
  const job = (action) => loc('[data-job="' + action + '"]');
  const jobs = loc("#remote .job"),
    pathBox = loc(".address input"),
    follow = loc("#follow");
  const field = loc(".commandline input");
  const advance = (ms) => page.clock.runFor(ms);
  async function pathIs(value) {
    assert.equal(await pathBox.inputValue(), value);
  }
  async function command(text) {
    await field.fill(text);
    await field.press("Enter");
  }
  async function clearJobs() {
    await loc("[data-clear]").click();
    assert.equal(await jobs.count(), 0);
  }
  // A DataTransfer payload emulates the browser/OS handoff without touching the user's clipboard.
  async function event(selector, name, files = [], text = "") {
    return loc(selector).evaluate(
      (el, { name, files, text }) => {
        const data = new DataTransfer();
        if (text) data.setData("text/plain", text);
        for (const [filename, bytes] of files) data.items.add(new File([new Uint8Array(bytes)], filename));
        const ev =
          name === "paste"
            ? new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true })
            : new DragEvent(name, { dataTransfer: data, bubbles: true, cancelable: true });
        el.dispatchEvent(ev);
        return data.getData("DownloadURL");
      },
      { name, files, text },
    );
  }
  await page.clock.install();
  await page.goto(entry);
  assert.equal(await loc("#remote .items").count(), 1);
  assert.equal(await loc('[data-side="local"]').count(), 0);
  assert.equal(await follow.isChecked(), true);
  await pathIs("/srv/app");
  await command("cd logs");
  await pathIs("/srv/app/logs");
  await follow.uncheck();
  await command("cd ..");
  await pathIs("/srv/app/logs");
  await follow.check();
  await pathIs("/srv/app");
  await item("public").click();
  assert.equal(await follow.isChecked(), false);
  await command("cd /srv/releases");
  await pathIs("/srv/app/public");
  await follow.check();
  await pathIs("/srv/releases");
  await tab("relay-dev").click();
  await pathIs("/srv/app");
  await tab("atlas-01").click();
  await pathIs("/srv/releases");
  await command("cd /srv/app");
  await pathIs("/srv/app");
  await command("cd /no-such-directory");
  await pathIs("/srv/app");
  await pathBox.fill("/srv/app/logs");
  await pathBox.press("Enter");
  await pathIs("/srv/app/logs");
  assert.equal(await follow.isChecked(), false);
  await loc("[data-up]").click();
  await pathIs("/srv/app");
  await follow.check();
  console.log("PASS one remote list, follow, pin, resume, navigation and per-host state");

  const bytes = [0, 255, 10, 13, 42, 127];
  await event(".items", "dragover", [["release.bin", bytes]]);
  assert.equal(await loc(".dropping").count(), 1);
  await event(".items", "drop", [["release.bin", bytes]]);
  assert.equal(await jobs.count(), 1);
  await advance(280);
  await job("pause").click();
  const progress = () => loc(".job progress").evaluate((p) => p.value);
  const paused = await progress();
  assert.ok(paused > 0 && paused < 100);
  await advance(2000);
  assert.equal(await progress(), paused);
  await job("resume").click();
  await advance(150);
  assert.ok((await progress()) > paused);
  await job("cancel").click();
  assert.equal(await item("release.bin").count(), 0);
  await job("retry").click();
  await command("cd logs");
  await tab("relay-dev").click();
  await advance(1800);
  assert.equal(await item("release.bin").count(), 0);
  assert.equal(await jobs.count(), 0);
  await tab("atlas-01").click();
  assert.equal(await item("release.bin").count(), 0);
  await command("cd ..");
  await item("release.bin").click();
  const download = page.waitForEvent("download");
  await loc("[data-download]").click();
  const saved = await download;
  assert.equal(saved.suggestedFilename(), "release.bin");
  assert.deepEqual(Array.from(await require("node:fs/promises").readFile(await saved.path())), bytes);
  await saved.delete();
  const outbound = await event('[data-name="release.bin"]', "dragstart");
  assert.match(outbound, /^application\/octet-stream:release\.bin:blob:/);
  await clearJobs();
  console.log("PASS file drop, queue controls, stable destination, exact downloaded bytes and drag metadata");

  await field.focus();
  await event(".commandline input", "paste", [["shell.bin", bytes]]);
  await event(".address input", "paste", [["input.bin", bytes]]);
  await loc(".items").focus();
  await event(".items", "paste", [], "file:///sample.txt");
  assert.equal(await jobs.count(), 0);
  await event(".items", "paste", [["config.toml", bytes]]);
  await job("skip").click();
  await job("retry").click();
  await job("both").click();
  await advance(1800);
  assert.equal(await item("config.toml").count(), 1);
  assert.equal(await item("config (2).toml").count(), 1);
  await clearJobs();
  await event('[data-name="public"]', "drop", [
    ["report <&>.txt", bytes],
    ["empty.txt", []],
  ]);
  await advance(3000);
  assert.equal(await item("empty.txt").count(), 0);
  await item("public").click();
  assert.equal(await item("empty.txt").count(), 1);
  assert.equal(await item("report <&>.txt").count(), 1);
  await clearJobs();
  await follow.check();
  console.log("PASS focused file paste, text rejection, conflict handling, multi-file folder target");

  const chooser = page.waitForEvent("filechooser");
  await loc("[data-upload]").click();
  await (
    await chooser
  ).setFiles({ name: "picked.dat", mimeType: "application/octet-stream", buffer: Buffer.from(bytes) });
  await advance(2000);
  assert.equal(await item("picked.dat").count(), 1);
  await clearJobs();
  await event(".items", "dragover", [["stale.txt", bytes]]);
  await command("cd logs");
  await event(".items", "drop", [["stale.txt", bytes]]);
  assert.equal(await jobs.count(), 0);
  await event(".items", "dragover", [["stale.txt", bytes]]);
  await tab("relay-dev").click();
  await event(".items", "drop", [["stale.txt", bytes]]);
  assert.equal(await jobs.count(), 0);
  await tab("Local").click();
  assert.equal(await loc("#remote .items").count(), 0);
  await page.reload();
  assert.equal(await item("picked.dat").count(), 0);
  console.log("PASS file chooser, stale gestures denied across path/host changes and local shell");
}
async function checkWorkspace(page) {
  const $ = (s) => page.locator(s),
    click = (s) => $(s).first().click(),
    act = (s) => click('[data-act="' + s + '"]');
  await page.clock.install();
  await page.goto(entry);
  assert.equal(await $(".stat").count(), 4);
  assert.equal(await $("body").getAttribute("data-theme"), "Dark");
  await act("theme");
  assert.equal(await $("body").getAttribute("data-theme"), "Light");
  await page.reload();
  assert.equal(await $("body").getAttribute("data-theme"), "Light");
  await act("theme");
  await act("pause");
  const text = await $(".stats").innerText();
  await page.clock.runFor(2200);
  assert.equal(text, await $(".stats").innerText());
  await act("pause");
  await page.clock.runFor(2120);
  assert.notEqual(text, await $(".stats").innerText());
  console.log("metrics pause and resume OK");
  await act("split");
  assert.equal(await $(".pane").count(), 2);
  await click('.pane[data-host="relay-dev"]');
  assert.match(await $("#monitor header").innerText(), /relay-dev/);
  await act("split");
  assert.equal(await $(".pane").count(), 1);
  await act("collapse");
  await act("expand");
  await click('#tabs [data-act="open:Local"]');
  assert.equal(await $(".stat").count(), 0);
  await act("files");
  assert.equal(await $("#remote .items").count(), 0);
  await act("hosts");
  await act("close:Local");
  await act("fold:Production");
  assert.equal(await $(".host").count(), 4);
  await page.keyboard.press("/");
  await page.keyboard.type("atlas-db");
  await page.keyboard.press("Enter");
  assert.match(await $("#status").innerText(), /atlas-db/);
  console.log("pane focus, split, tabs, tree, filter OK");
  await act("menu:Tools");
  await click('#menu [data-act="settings"]');
  for (const theme of ["Classic", "Light", "Dark"]) {
    await $("#theme").selectOption(theme);
    assert.equal(await $("body").getAttribute("data-theme"), theme);
  }
  await act("security");
  assert.equal(await $("input[name=mode]:checked").getAttribute("value"), "prompt");
  assert.equal(await $("input[type=password]").count(), 0);
  await $("input[value=vault]").check();
  await act("security-choice");
  assert.match(await $("dialog").innerText(), /Master password/);
  await $("#size").selectOption("16px");
  await act("dismiss");
  await page.keyboard.press("Control+k");
  await $("dialog input").fill("backup");
  await page.keyboard.press("Enter");
  assert.equal(await $("#secrets").isChecked(), false);
  await $("#secrets").check();
  await $("#profiles input").first().check();
  await act("review");
  assert.match(await $("dialog").innerText(), /1 selected/);
  await act("simulate");
  await page.keyboard.press("Escape");
  await act("rail");
  await click("#show");
  assert(await $("#rail").isVisible());
  console.log("menus, palette, themes, backup defaults + opt-in review, sidebar OK");
  for (const width of [320, 390, 650, 665, 768, 851, 920, 1060, 1181, 1280, 1536]) {
    await page.setViewportSize({ width, height: 780 });
    await page.reload();
    for (const view of ["term", "files"]) {
      if (view === "term" && width > 850) await click("nav [data-act=hosts]");
      if (view === "files") {
        if (width <= 850) await click("#show");
        await click("nav [data-act=files]");
      }
      const bad = await page.evaluate(() => {
        const elems = document.querySelectorAll(
          "body, #status, .stat, #monitor, .measure,#remote,.filehead,.filebar,.address,.contents,.compact,.caption,.filebar,.topbar",
        );
        return Array.from(elems)
          .filter((e) => e.scrollWidth > e.clientWidth + 1)
          .map((e) => [e.id || e.className, e.scrollWidth, e.clientWidth]);
      });
      assert.deepEqual(bad, [], width + " px " + view + " overflow " + JSON.stringify(bad));
    }
  }

  console.log("PASS terminal and file explorer at 11 widths");
}
// Exercise Chromium's external drop path as well as in-page DataTransfer mocks.
// The fixtures contain no user data and exist only for this test.
async function checkExternalDirectory(context) {
  const fs = require("node:fs/promises");
  // System temp folders can be inside protected application-data directories.
  const tmp = await fs.mkdtemp(path.join(process.env.HOPTERM_TEST_TMP || __dirname, "hopterm-drop-"));
  const page = await context.newPage();
  page.setDefaultTimeout(10000);
  try {
    const root = path.join(tmp, "example");
    const folder = path.join(root, "folder with spaces");
    const bytes = Buffer.from([0, 1, 127, 128, 222, 255, 0, 10]);
    await fs.mkdir(folder, { recursive: true });
    await fs.writeFile(path.join(folder, "file £.bin"), bytes);
    await fs.writeFile(path.join(root, "zero.txt"), "");
    await page.goto(entry);
    const client = await context.newCDPSession(page);
    const box = await page.locator(".items").boundingBox();
    for (const type of ["dragEnter", "dragOver", "drop"]) {
      await client.send("Input.dispatchDragEvent", {
        type,
        x: box.x + 80,
        y: box.y + box.height - 12,
        data: { items: [], files: [root], dragOperationsMask: 1 },
      });
    }
    await page.locator('[data-name="example"]').click();
    assert.equal(await page.locator('[data-name="zero.txt"]').count(), 1);
    await page.locator('[data-name="folder with spaces"]').click();
    await page.locator('[data-name="file £.bin"]').click();
    const pending = page.waitForEvent("download");
    await page.locator("[data-download]").click();
    const file = await pending;
    assert.deepEqual(await fs.readFile(await file.path()), bytes);
    await file.delete();
    console.log("PASS external directory drop, nested and empty files, Unicode and downloaded bytes");
  } finally {
    await page.close();
    await fs.rm(tmp, { recursive: true, force: true, maxRetries: 3 });
  }
}
async function main() {
  const browser = await chromium.launch({
    ...(chrome ? { executablePath: chrome } : { channel: "chrome" }),
    headless: true,
  });
  try {
    const context = await browser.newContext({
      offline: true,
      serviceWorkers: "block",
      viewport: { width: 1360, height: 850 },
    });
    const errors = [];
    const network = [];
    context.on("request", (request) => {
      if (!/^(file|blob):/.test(request.url())) network.push(request.url());
    });
    context.on("requestfailed", (request) => errors.push("Failed request " + request.url()));
    context.on("page", (page) => {
      page.on("pageerror", (error) => errors.push(error.stack || error.message));
      page.on("websocket", (socket) => network.push(socket.url()));
      page.on("console", (msg) => {
        if (msg.type() === "error") errors.push(msg.text());
      });
    });
    const page = await context.newPage();
    page.setDefaultTimeout(4500);
    try {
      await exercise(page);
      await page.close();
      await checkExternalDirectory(context);
      const workspace = await context.newPage();
      workspace.setDefaultTimeout(5500);
      await checkWorkspace(workspace);
    } finally {
      if (network.length || errors.length) console.error({ network, errors });
    }
    assert.deepEqual(network, [], "unexpected network activity");
    assert.deepEqual(errors, [], "browser errors");
    assert.equal(context.pages().length, 1, "unexpected new window");
    console.log("PASS no network requests, browser errors or unexpected windows");
  } finally {
    await browser.close();
  }
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
