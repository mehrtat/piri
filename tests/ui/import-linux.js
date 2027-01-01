// parity: macos windows linux
// Settings → Import on Linux is about Docker Engine: it is not told of OrbStack, a Docker that is
// not installed is no source, and one this account may not read says what to do about it.
const R = [];
const t = (name, fn) => { try { fn(); R.push("PASS " + name); } catch (e) { R.push("FAIL " + name + ": " + e.message); } };
const eq = (a, b, m) => { if (JSON.stringify(a) !== JSON.stringify(b)) throw new Error(m + ": got " + JSON.stringify(a) + " want " + JSON.stringify(b)); };
const has = (text, part, m) => { if (!text.includes(part)) throw new Error(m + ": " + JSON.stringify(part) + " is not in " + JSON.stringify(text)); };
const linux = window.KIRI_OS === "linux";
const fresh = () => Object.assign(ui.imp, { sources: null, source: "", inv: null, running: false });
const docker = (more) => ({ id: "default", label: "Docker Engine", running: true, ...more });

t("while looking", () => {
  fresh();
  eq(importPane().includes("OrbStack"), !linux, "OrbStack is named");
});
t("no Docker here", () => {
  fresh();
  kiri.on({ type: "importsources", sources: [docker({ running: false, absent: true })] });
  eq(ui.imp.sources, [], "sources");
  eq(importPane().includes("OrbStack"), !linux, "OrbStack is named");
  if (linux) has(importPane(), "Docker Engine isn't running", "what it says");
});
t("a Docker with containers", () => {
  fresh();
  kiri.on({ type: "importsources", sources: [docker()] });
  eq(sent.filter((m) => m.type === "inventory").pop()?.name, "default", "it is read");
  kiri.on({ type: "inventory", source: "default", images: [], volumes: [], containers: [{ name: "legacy-db", image: "postgres:16", state: "running", have: false }] });
  has(importPane(), "legacy-db", "the pane");
});
t("a Docker this account may not read", () => {
  fresh();
  kiri.on({ type: "importsources", sources: [docker({ denied: true })] });
  kiri.on({ type: "inventory", source: "default", error: "this account may not read Docker Engine" });
  has(importPane(), "this account may not read Docker Engine", "the pane");
});
report(R);
