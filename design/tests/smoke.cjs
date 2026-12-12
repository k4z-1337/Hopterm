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
  const tree = (side) => loc('[data-side="' + side + '"]');
  const item = (side, name) => tree(side).locator('[data-name="' + name + '"]');
  const local = (name) => item("local", name);
  const remote = (name) => item("remote", name);
  const copy = (side) => loc('[data-copy="' + side + '"]');
  const tab = (id) => loc('#tabs [data-act="open:' + id + '"]');
  const job = (action) => loc('[data-job="' + action + '"]');
  const jobs = loc("#panes [data-id]");
  const progress = loc("#panes progress");
  const percent = () => progress.evaluate((p) => p.value);
  const advance = (ms) => page.clock.runFor(ms);
  async function count(locator, n = 1) {
    assert.equal(await locator.count(), n, locator.toString() + " expected " + n);
  }
  async function switchTo(id) {
    await tab(id).click();
    assert.equal(await tab(id).getAttribute("aria-pressed"), "true");
    if (id !== "Local") assert.equal(await tree("remote").getAttribute("aria-label"), "mira@" + id);
  }
  async function clearFinished() {
    await loc("[data-clear]").click();
    await count(jobs, 0);
  }

  // Run the actual preview timers, advancing simulated time without fixed wall-clock sleeps.
  await page.clock.install();
  await page.goto(entry);
  await loc('#rail [data-act="files"]').click();
  await count(tree("local"));
  await count(tree("remote"));
  await count(jobs, 0);
  await count(remote("release.zip"), 0);
  await count(local("server.log"), 0);

  await local("release.zip").dragTo(tree("remote").locator(".path"));
  await count(jobs);
  await advance(300);
  await job("pause").click();
  const paused = await percent();
  assert.ok(paused > 0 && paused < 100);
  await advance(3200);
  assert.equal(await percent(), paused, "paused transfer advanced");
  await job("resume").click();
  await advance(300);
  assert.ok((await percent()) > paused, "resumed transfer failed to advance");
  await job("cancel").click();
  await advance(3200);
  await count(progress, 0);
  await count(remote("release.zip"), 0);
  await count(local("release.zip"));
  await job("retry").click();
  await count(progress);
  await switchTo("relay-dev");
  await advance(3200);
  await count(remote("release.zip"), 0);
  await count(jobs, 0);
  await switchTo("atlas-01");
  await count(remote("release.zip"));
  await count(local("release.zip"));
  await clearFinished();
  console.log("PASS upload drag, pause/resume, cancel, retry and in-flight host switch");

  await remote("server.log").dragTo(tree("local").locator(".path"));
  await advance(3200);
  await count(local("server.log"));
  await count(remote("server.log"));
  await clearFinished();
  await remote("logs").click();
  await count(remote("access.log"));
  assert.equal(await copy("remote").isDisabled(), true);
  await remote("access.log").click();
  await copy("remote").click();
  await advance(3200);
  await count(local("access.log"));
  await clearFinished();
  await tree("remote").locator("[data-up]").click();
  await count(remote("logs"));
  console.log("PASS download drag, nested folder navigation and download button");

  await local("config.toml").click();
  await copy("local").click();
  await count(job("both"));
  await advance(3200);
  await count(remote("config.toml"));
  await count(remote("config (2).toml"), 0);
  await job("skip").click();
  await job("retry").click();
  await job("both").click();
  await advance(3200);
  await count(remote("config.toml"));
  await count(remote("config (2).toml"));
  await clearFinished();
  await local("README.md").click();
  await local("status.json").click({ modifiers: ["Control"] });
  await count(tree("local").locator("[aria-pressed=true]"), 2);
  await copy("local").click();
  await count(jobs, 2);
  await advance(6000);
  await count(remote("README.md"));
  await count(remote("status.json"));
  await clearFinished();
  console.log("PASS upload button, conflict, skip, keep both and multiple selection");

  await local("Assets").dragTo(remote("public"));
  await advance(3200);
  await count(remote("Assets"), 0);
  await remote("public").click();
  await remote("Assets").click();
  await count(remote("logo.svg"));
  await count(remote("banner.png"));
  await count(local("Assets"));
  await clearFinished();
  await switchTo("relay-dev");
  await count(remote("public"));
  await count(remote("README.md"), 0);
  await count(local("server.log"));
  await switchTo("atlas-01");
  await count(remote("logo.svg"));
  console.log("PASS folder drag into a subfolder, host-specific paths and shared local files");

  // Dispatch a stale drop from the previous view. Real drags above use the browser pointer.
  const payload = await page.evaluateHandle(() => new DataTransfer());
  try {
    await local("release.zip").dispatchEvent("dragstart", { dataTransfer: payload });
    await switchTo("relay-dev");
    await tree("remote").dispatchEvent("drop", { dataTransfer: payload });
    await advance(3200);
    await count(jobs, 0);
    await count(remote("release.zip"), 0);
  } finally {
    await payload.dispose();
  }
  await local("release.zip").dragTo(local("Reports"));
  await count(jobs, 0);
  await switchTo("Local");
  await count(loc("#panes [data-side]"), 0);
  await count(loc("#panes [data-copy]"), 0);
  await count(jobs, 0);
  await loc('#panes [data-act="hosts"]').click();
  await count(loc('#panes [data-host="Local"]'));
  await tab("atlas-01").click();
  await count(loc('#panes [data-host="atlas-01"]'));
  await page.reload();
  await loc('#rail [data-act="files"]').click();
  await count(remote("release.zip"), 0);
  await count(local("server.log"), 0);
  await count(jobs, 0);
  console.log("PASS stale and same-side drops rejected, local shell, return to terminal and reload reset");
}

async function checkWorkspace(page) {
  const $ = (s) => page.locator(s),
    click = (s) => $(s).first().click(),
    act = (s) => click('[data-act="' + s + '"]');
  await page.clock.install();
  await page.goto(entry);
  assert.equal(await $(".stat").count(), 4);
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
  await act("open:Local");
  assert.equal(await $(".stat").count(), 0);
  await act("files");
  assert.equal(await $(".tree").count(), 0);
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
  for (const theme of ["Midnight", "Light", "Classic"]) {
    await $("#theme").selectOption(theme);
    assert.match(await $("body").getAttribute("class"), new RegExp(theme.toLowerCase()));
  }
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
      if (view === "files") {
        if (width <= 850) await click("#show");
        await click("nav [data-act=files]");
      }
      const bad = await page.evaluate(() => {
        const elems = document.querySelectorAll(
          "body, #status, .stat, #monitor, .measure,.trees,.explorer,.tree-head,.compact,.caption,.filebar,.topbar",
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
      if (!request.url().startsWith("file:")) network.push(request.url());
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
