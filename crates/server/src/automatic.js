// Only the open upload page loads this module. Keep its URL (including the fragment)
// and let the normal /api/me lookup see the session before accepting any files.
const controller = new AbortController();
const timeout = setTimeout(() => controller.abort(), 4000);
const { signal } = controller;

async function step(state) {
  const response = await fetch("/api/automatic-sign-in", {
    method: "POST", headers: { "X-Transfer-Request": "1" },
    body: JSON.stringify(state), redirect: "error", signal,
  });
  return response.json();
}

// ADFS posts to Dex. The frame cannot open windows, navigate the parent,
// show modal dialogs or access the page. A form that submits immediately may
// skip its load event, so only the browser-bound server reply proves success.
async function passive(url, state) {
  const frame = document.createElement("iframe");
  frame.hidden = true;
  frame.sandbox = "allow-forms allow-scripts";
  frame.referrerPolicy = "no-referrer";
  frame.src = url;
  let loads = 0;
  frame.onload = () => { loads++; };
  document.body.append(frame);
  try {
    for (const delay of [200, 300, 500, 700, 800, 900]) {
      await new Promise((resolve, reject) => {
        signal.throwIfAborted();
        const timer = setTimeout(resolve, delay);
        signal.addEventListener("abort", () => { clearTimeout(timer); reject(); }, { once: true });
      });
      if (await step(state) !== "pending" || loads >= 2) break;
    }
  } finally {
    frame.remove();
  }
}

let worker;
try {
  const next = await step(null);
  if (Array.isArray(next)) {
    const [url, state, kind] = next;
    if (kind === "passive") {
      await passive(url, state);
    } else {
      worker = new Worker("/automatic-worker.js");
      await new Promise((resolve, reject) => {
        signal.throwIfAborted();
        signal.addEventListener("abort", reject, { once: true });
        worker.onmessage = resolve;
        worker.onerror = reject;
        worker.postMessage(url);
      });
      await step(state);
    }
  }
} catch {
  // A blocked worker, timeout or provider failure leaves manual sign-in available.
} finally {
  clearTimeout(timeout);
  worker?.terminate();
}
await import("./start.js" + new URL(import.meta.url).search);
