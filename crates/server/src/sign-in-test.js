// No provider response, cookie, state or authorization URL is displayed or logged.
window.addEventListener("pageshow", event => { if (event.persisted) location.reload(); });
const main = document.querySelector("main");
const result = document.getElementById("result");
const controller = new AbortController();
const { signal } = controller;
const timer = setTimeout(() => controller.abort(), 4000);
const frame = document.createElement("iframe");
frame.hidden = true;
frame.sandbox = "allow-forms allow-scripts";
frame.referrerPolicy = "no-referrer";
let loads = 0;
frame.onload = () => loads++;

// Opaque responses only establish network reachability. They cannot tell
// us which cookies were sent or whether the provider accepted the login.
let blocked = false;
for (const origin of new Set([main.dataset.adfs, main.dataset.provider])) {
  fetch(origin + "/", { mode: "no-cors", credentials: "omit", method: "HEAD",
    cache: "no-store", referrerPolicy: "no-referrer", signal })
    .catch(() => { if (!signal.aborted) blocked = true; });
}

async function step(state) {
  const response = await fetch("/api/sign-in-test", {
    method: "POST", headers: { "X-Transfer-Request": "1" },
    body: JSON.stringify(state), redirect: "error", signal,
  });
  if (!response.ok) throw new Error();
  return response.json();
}

async function check() {
  const start = await step(null);
  if (!Array.isArray(start)) return start;
  const [url, state] = start;
  frame.src = url;
  document.body.append(frame);
  while (!signal.aborted) {
    await new Promise(resolve => setTimeout(resolve, 300));
    const reply = await step(state);
    if (reply !== "pending") return reply;
    if (loads >= 2) break;
  }
  return "unknown";
}

let outcome;
try {
  outcome = await check();
} catch {
  outcome = signal.aborted ? "timeout" : "transfer";
} finally {
  clearTimeout(timer);
  controller.abort();
  frame.remove();
}
if (typeof outcome === "object" && outcome?.name !== undefined) {
  result.dataset.ok = "";
  result.textContent = [words.success, "", words.name + " · " + (outcome.name || "—"),
    words.email + " · " + (outcome.email || "—"), words.admin + " · " + (outcome.admin ? words.yes : words.no)].join("\n");
} else {
  if (outcome === "timeout" && loads) outcome = "unknown";
  if (blocked && ["unknown", "timeout"].includes(outcome)) outcome = "network";
  result.textContent = words[outcome] || words.unknown;
  document.getElementById("hint").hidden = !["unknown", "refused", "timeout"].includes(outcome);
  document.getElementById("login").hidden = false;
}
