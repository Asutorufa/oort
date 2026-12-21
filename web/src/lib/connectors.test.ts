import assert from "node:assert/strict";
import test from "node:test";
import { CONNECTORS, HEADLESS_BROWSER_ARGS, browserArgs, connectNeeds, connectedCount, connectorRuntime, connectorStatus, serverInput, type Connector } from "./connectors.ts";

const byId = (id: string) => CONNECTORS.find((c) => c.id === id) as Connector;

test("every card has a unique server name and at least one permission", () => {
  const names = CONNECTORS.map((c) => c.serverName);
  assert.equal(new Set(names).size, names.length);
  for (const c of CONNECTORS) assert.ok(c.permissions.length > 0, c.id);
});

test("status follows the MCP server it created", () => {
  const notion = byId("notion");
  assert.deepEqual(connectorStatus(notion, [], []), { state: "disconnected" });
  const oauth = { id: "s1", name: "notion", is_enabled: true, auth: { type: "oauth" } };
  assert.deepEqual(connectorStatus(notion, [oauth], []), { state: "needs_auth", serverId: "s1" });
  assert.deepEqual(connectorStatus(notion, [{ ...oauth, oauth: { status: "connected" } }], []), { state: "connected", serverId: "s1", detail: undefined });
  assert.deepEqual(connectorStatus(notion, [{ ...oauth, is_enabled: false }], []), { state: "paused", serverId: "s1" });
  // Another server of the same kind under another name is not this card.
  assert.deepEqual(connectorStatus(notion, [{ ...oauth, name: "notion-work" }], []), { state: "disconnected" });
});

test("documents show their folder; telegram follows its channel", () => {
  const docs = byId("documents");
  const s = { id: "d", name: "documents", is_enabled: true, auth: { type: "none" }, args: ["-y", "pkg", "/home/me/Docs"] };
  assert.deepEqual(connectorStatus(docs, [s], []), { state: "connected", serverId: "d", detail: "/home/me/Docs" });
  const tg = byId("telegram");
  assert.equal(connectorStatus(tg, [], [{ id: "c", kind: "slack", enabled: true }]).state, "disconnected");
  assert.equal(connectorStatus(tg, [], [{ id: "c", kind: "telegram", enabled: false }]).state, "paused");
  assert.equal(connectorStatus(tg, [], [{ id: "c", kind: "telegram", enabled: true }]).state, "connected");
});

test("server input: known link, pasted link with token, folder", () => {
  const notion = serverInput(byId("notion"), {});
  assert.ok(notion.ok);
  assert.equal(notion.ok && notion.body.url, "https://mcp.notion.com/mcp");
  assert.equal(notion.ok && notion.oauth, true);

  const gmail = byId("gmail");
  assert.deepEqual(connectNeeds(gmail), { url: true, token: true, folder: false, browser: false });
  assert.deepEqual(serverInput(gmail, { url: "not a link" }), { ok: false, error: "apps.err.url" });
  const withToken = serverInput(gmail, { url: " https://mail.example/mcp ", token: " t0k " });
  assert.ok(withToken.ok);
  assert.deepEqual(withToken.ok && withToken.body.auth, { type: "bearer", token: "t0k" });
  assert.equal(withToken.ok && withToken.oauth, false);

  const docs = byId("documents");
  assert.deepEqual(serverInput(docs, { folder: "  " }), { ok: false, error: "apps.err.folder" });
  const d = serverInput(docs, { folder: "/srv/docs" });
  assert.ok(d.ok);
  assert.deepEqual(d.ok && d.body.args, ["-y", "@modelcontextprotocol/server-filesystem", "/srv/docs"]);
  assert.deepEqual(serverInput(byId("telegram"), {}), { ok: false, error: "apps.err.channel" });
});

test("counts connected cards", () => {
  assert.equal(connectedCount([{ state: "connected", serverId: "a" }, { state: "paused", serverId: "b" }, { state: "disconnected" }]), 1);
});

test("browser card: headless by default, the running Chrome, or a remote one", () => {
  const browser = byId("browser");
  assert.equal(connectNeeds(browser).browser, true);
  const base = ["-y", "chrome-devtools-mcp@latest"];
  const args = (input: Parameters<typeof serverInput>[1]) => {
    const r = serverInput(browser, input);
    assert.ok(r.ok);
    return r.ok ? r.body.args : [];
  };
  assert.deepEqual(args({}), [...base, ...HEADLESS_BROWSER_ARGS]);
  assert.deepEqual(args({ autoConnect: true }), [...base, "--autoConnect"]);
  // A browser URL wins over autoConnect, and needs no local Chrome.
  assert.deepEqual(args({ browserUrl: " http://10.0.0.5:9222 ", autoConnect: true }), [...base, "--browserUrl", "http://10.0.0.5:9222"]);
  assert.deepEqual(serverInput(browser, { browserUrl: "chrome" }), { ok: false, error: "apps.err.browserUrl" });
  assert.deepEqual(browserArgs({ browserUrl: "ws://host:9222/devtools" }), ["--browserUrl", "ws://host:9222/devtools"]);
  assert.deepEqual(connectorRuntime(browser), { command: "npx", chrome: true });
  assert.deepEqual(connectorRuntime(browser, { browserUrl: "http://h:9222" }), { command: "npx", chrome: false });
  assert.deepEqual(connectorRuntime(byId("web_reader")), { command: "uvx", chrome: false });
  assert.equal(connectorRuntime(byId("notion")), null);
});
