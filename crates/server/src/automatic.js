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

let worker;
try {
  const next = await step(null);
  if (Array.isArray(next)) {
    const [url, state] = next;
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
} catch {
  // A blocked worker, timeout or provider failure leaves manual sign-in available.
} finally {
  clearTimeout(timeout);
  worker?.terminate();
}
await import("./start.js" + new URL(import.meta.url).search);
