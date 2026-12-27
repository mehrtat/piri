// parity: macos windows linux
// On Linux the update is a package, downloaded and installed in one go behind the system's
// password prompt: the card, About and What's new have one button for it, the card says first
// that containers stop, and a failure is the installer's own words. The others download first.
const R = [];
const t = (name, fn) => { try { fn(); R.push("PASS " + name); } catch (e) { R.push("FAIL " + name + ": " + e.message); } };
const eq = (a, b, m) => { if (JSON.stringify(a) !== JSON.stringify(b)) throw new Error(m + ": got " + JSON.stringify(a) + " want " + JSON.stringify(b)); };
const has = (text, part, m) => { if (!text.includes(part)) throw new Error(m + ": " + JSON.stringify(part) + " is not in " + JSON.stringify(text)); };
const linux = window.KIRI_OS === "linux";
const card = () => document.querySelector("#updcard .updcard");
const asked = (type) => sent.filter((m) => m.type === type).length;
const offer = () => {
  ui.upd = null; ui.restarting = null; ui.engineStale = null;
  kiri.on({ type: "updatestate", state: linux ? "package" : "available", current: "0.7.1", latest: "0.8.0", checked: Date.now() });
  kiri.on({ type: "update", manual: true, current: "0.7.1", release: { version: "0.8.0", notes: "## New\n- a line", notes_url: "" } });
};
const STOPS = "Running containers stop, and those with a restart policy start again.";

t("the card's button", () => {
  offer();
  const go = card().querySelector(".row .primary, .row button");
  eq(go.textContent.trim(), linux ? "Restart to update" : "Download", "its words");
  eq(card().textContent.includes(STOPS), linux, "says that containers stop");
  const before = [asked("updaterestart"), asked("updatedownload")];
  go.click();
  eq([asked("updaterestart") - before[0], asked("updatedownload") - before[1]], linux ? [1, 0] : [0, 1], "what it asks for");
  eq(ui.restarting?.step, linux ? "Installing…" : undefined, "the overlay");
});
t("a failure brings the card back", () => {
  offer();
  if (linux) updateAction("restart"); else updateAction("download");
  kiri.on({ type: "updateerror", error: "Not changed: the password prompt was cancelled" });
  eq(ui.restarting, null, "the overlay is gone");
  has(card().querySelector(".err").textContent, "Not changed: the password prompt was cancelled", "the reason");
  eq(card().querySelector(".err").textContent.startsWith("Couldn't download it"), !linux, "how it begins");
  has(card().querySelector(".row").textContent, "Try again", "the button");
});
t("About and What's new have the same button", () => {
  offer();
  has(aboutUpdate("0.7.1"), linux ? 'data-upd="restart"' : 'data-upd="download"', "About");
  has(notesGo(), linux ? 'data-wn="restart"' : 'data-wn="download"', "What's new");
});
t("a Linux Piri of no package links to the releases", () => {
  ui.upd = null;
  kiri.on({ type: "updatestate", state: "package", current: "0.7.1", latest: "0.8.0", checked: Date.now() });
  has(aboutUpdate("0.7.1"), "https://github.com/mehrtat/piri/releases/latest", "About");
});
report(R);
