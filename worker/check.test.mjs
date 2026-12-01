import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { initSync, check_updates } from "./pkg/geoip_refresh_worker.js";

initSync({ module: await readFile(new URL("./pkg/geoip_refresh_worker_bg.wasm", import.meta.url)) });
const ipv4 = "a".repeat(64), ipv6 = "b".repeat(64);
const inputs = { ipv4, ipv6 };
const assets = Object.entries(inputs).map(([family, hash]) => ({
  name: `dbip-city-${family}.csv.gz`, state: "uploaded", digest: "sha256:" + hash,
}));
const title = `city-ip62-${ipv4}-${ipv6}`;
const secret = "local-test-only";
function fixture(t, { feed = assets, receipt, receiptStatus, runs = [], dispatchStatus = 204 } = {}) {
  const calls = [];
  t.mock.method(globalThis, "fetch", async req => {
    const url = new URL(req.url);
    calls.push([req.method, url.pathname]);
    assert.equal(url.host, "api.github.com");
    if (url.pathname.includes("/sapics/")) {
      assert.equal(req.headers.has("authorization"), false);
      return Response.json({ assets: feed });
    }
    assert.equal(req.headers.get("authorization"), "Bearer " + secret);
    if (url.pathname.includes("/contents/")) return Response.json(receipt ?? {}, { status: receiptStatus ?? (receipt ? 200 : 404) });
    if (url.pathname.endsWith("/runs")) return Response.json({ workflow_runs: runs });
    assert.equal(url.pathname, "/repos/codixor/rs-geoip/actions/workflows/city-data.yml/dispatches");
    assert.equal(req.method, "POST");
    assert.deepEqual(await req.json(), { ref: "main", inputs });
    return new Response(null, { status: dispatchStatus });
  });
  return calls;
}
const check = () => check_updates({ GITHUB_DISPATCH_TOKEN: secret });
for (const status of ["published", "oversize", "identical"]) {
  test("no CI for a previously " + status + " source pair", async t => {
    const calls = fixture(t, {receipt: {inputs, status}});
    assert.match(await check(), /already processed/);
    assert.deepEqual(calls.map(c => c[0]), ["GET", "GET"]);
  });
}
test("first check of the published source pair uses no CI", async t => {
  const baseline = [
    "d7420a58a685067028aea93614d99c5d1f3fc3b18538d556142f3e1898f8e325",
    "b37caaac7e2f52f4e8dd97ce1d69fb827826f5c9c548d9bd2b31476e5507b898",
  ];
  const feed = assets.map((a, i) => ({ ...a, digest: "sha256:" + baseline[i] }));
  const calls = fixture(t, { feed });
  assert.match(await check(), /published baseline/);
  assert.deepEqual(calls.map(c => c[0]), ["GET", "GET"]);
});
for (const family of ["ipv4", "ipv6"]) {
  test("a change to " + family + " alone starts exactly one build", async t => {
    const receipt = { inputs: { ...inputs, [family]: "c".repeat(64) }, status: "published" };
    const calls = fixture(t, { receipt });
    assert.match(await check(), /Dispatched/);
    assert.equal(calls.filter(c => c[0] === "POST").length, 1);
  });
}
test("an active build is not dispatched again", async t => {
  const calls = fixture(t, {runs: [{display_title: title, status: "queued"}]});
  assert.match(await check(), /already in progress/);
  assert.equal(calls.some(c => c[0] === "POST"), false);
});
test("failed build can retry", async t => {
  fixture(t, {runs: [{display_title: title, status: "completed", conclusion: "failure"}]});
  assert.match(await check(), /Dispatched/);
});
test("upstream missing an address family stops before dispatch", async t => {
  const calls = fixture(t, {feed: assets.slice(0, 1)});
  await assert.rejects(check());
  assert.equal(calls.length, 1);
});
test("state read error fails closed", async t => {
  const calls = fixture(t, {receiptStatus: 503});
  await assert.rejects(check());
  assert.equal(calls.some(c => c[0] === "POST"), false);
});
test("GitHub rejecting dispatch marks check failed", async t => {
  fixture(t, {dispatchStatus: 403});
  await assert.rejects(check());
});
