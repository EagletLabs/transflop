// A dedicated worker has no browsing context for HTTP authentication prompts.
// Fetch follows redirects with available cookies but never displays or runs a
// provider's HTML. Only our server can consume the answer at /oidc-callback.
self.onmessage = async ({ data }) => {
  try {
    await fetch(data, { mode: "no-cors", credentials: "include", cache: "no-store", referrerPolicy: "no-referrer" });
  } catch {
    // Includes an unreachable provider and a blocked redirect.
  }
  self.postMessage(null);
};
