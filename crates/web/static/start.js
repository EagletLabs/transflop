// Starts the page: loads the WebAssembly and hands it the canvas.

// This version's mark ("?v=…", put in the page by the server): the script and the WebAssembly only work as a pair,
// so a browser that kept an older script never brings the two together.
const VERSION = new URL(import.meta.url).search;

// Leave the saved choice intact while this installation pins a language.
const languages = ["nl", "en", "de", "fr", "es"];
const pinned = document.documentElement.dataset.pinnedLanguage;
window.transferLanguagePinned = () => languages.includes(pinned);
window.transferLanguage = () => window.transferLanguagePinned() ? pinned : document.cookie.split("; ").find((c) => c.startsWith("lang="))?.slice(5) || "";
window.transferKeepLanguage = (code) => {
  if (window.transferLanguagePinned()) return;
  const secure = location.protocol === "https:" ? "; Secure" : "";
  document.cookie = `lang=${code}; Max-Age=31536000; Path=/; SameSite=Lax${secure}`;
  document.documentElement.lang = code;
};
const language = () => Math.max(0, languages.indexOf(window.transferLanguage()));
document.documentElement.lang = languages[language()];

// Storage can be blocked in a private window. The choice still works for this page.
window.transferTheme = () => {
  try { return localStorage.getItem("transflop.theme") || ""; } catch { return ""; }
};
window.transferKeepTheme = (id) => {
  try { localStorage.setItem("transflop.theme", id); } catch { /* session only */ }
};
const dark = window.matchMedia("(prefers-color-scheme: dark)");
window.transferDark = () => dark.matches;

const loading = document.getElementById("loading");
const say = (text) => { document.getElementById("loading-text").textContent = text; loading.style.display = "flex"; };

const brand = document.title;
say([`${brand} wordt geladen…`, `${brand} is loading…`, `${brand} wird geladen…`,
  `Chargement de ${brand}…`, `Cargando ${brand}…`][language()]);

// A picture's pixels, read by the browser's own decoder: [width, height, RGBA], at most `most` wide or high.
window.transferDecode = async (from, most) => {
  const whole = await createImageBitmap(from instanceof Blob ? from : new Blob([from]));
  const scale = Math.min(1, most / Math.max(whole.width, whole.height));
  const [w, h] = [Math.max(1, Math.round(whole.width * scale)), Math.max(1, Math.round(whole.height * scale))];
  const canvas = Object.assign(document.createElement("canvas"), { width: w, height: h });
  const draw = canvas.getContext("2d");
  draw.imageSmoothingQuality = "high";
  draw.drawImage(whole, 0, 0, w, h);
  whole.close();
  return [w, h, new Uint8Array(draw.getImageData(0, 0, w, h).data.buffer)];
};

// Asks the server; gives [status, answer], status 0 when it couldn't be reached. With XMLHttpRequest, which (unlike
// fetch) tells how much has been sent. Without a body (undefined) it is a GET.
window.transferSend = (url, headers, body, progress) => new Promise((done) => {
  const x = new XMLHttpRequest();
  x.open(body === undefined ? "GET" : "POST", url);
  for (const [k, v] of Object.entries(headers)) x.setRequestHeader(k, v);
  if (typeof body === "string") x.setRequestHeader("Content-Type", "application/json");
  if (progress) {
    // (A connection that nothing goes over for a minute is given up, and tried again.)
    let quiet = setTimeout(() => x.abort(), 60000);
    x.upload.onprogress = (e) => { clearTimeout(quiet); quiet = setTimeout(() => x.abort(), 60000); if (!progress(e.loaded)) x.abort(); };
    x.onloadend = () => clearTimeout(quiet);
  }
  x.onload = () => done([x.status, x.responseText]);
  x.onerror = x.onabort = () => done([0, ""]);
  x.send(body);
});

// Puts a text on the clipboard; the old way too, as the new one is only there over https.
window.transferCopy = async (text) => {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch (_) {
    const el = Object.assign(document.createElement("textarea"), { value: text });
    el.style.cssText = "position:fixed;left:-200%";
    const before = document.activeElement;
    document.body.appendChild(el);
    el.select();
    let ok = false;
    try { ok = document.execCommand("copy"); } catch (_) { /* then not */ }
    el.remove();
    if (before) before.focus();
    // (Then the person can still copy it.)
    if (!ok) prompt("", text);
    return ok;
  }
};

// What the page wants to hear about: files (as {file, path, pasted}), another address (back and forward), and that it
// came back into view.
let [take, moved, back] = [() => {}, () => {}, () => {}];
window.transferListen = (files, address, returned) => { [take, moved, back] = [files, address, returned]; };

const NOT_MEANT = [".DS_Store", "Thumbs.db", "desktop.ini"];
const give = (found, pasted = false) => {
  const meant = found.filter((f) => !NOT_MEANT.includes(f.file.name)).map((f) => ({ ...f, pasted }));
  if (meant.length) take(meant);
};
// ("/Photos/2026/a.jpg" and "Photos/2026/a.jpg" are in "Photos/2026".)
const folder = (path) => path.replace(/^\//, "").split("/").slice(0, -1).join("/");

const chooser = (more) => {
  const el = Object.assign(document.createElement("input"), { type: "file", multiple: true, ...more });
  el.style.display = "none";
  el.addEventListener("change", () => {
    give(Array.from(el.files, (file) => ({ file, path: folder(file.webkitRelativePath || "") })));
    el.value = "";
  });
  document.body.appendChild(el);
  return el;
};
const [files, folders] = [chooser({}), chooser({ webkitdirectory: true })];
window.transferPick = (whole) => (whole ? folders : files).click();

window.addEventListener("dragover", (e) => e.preventDefault());
window.addEventListener("drop", async (e) => {
  e.preventDefault();
  e.stopImmediatePropagation();
  // (The page was shown files hovering; it never sees this drop, so it is told they left.)
  document.getElementById("page").dispatchEvent(new DragEvent("dragleave", { bubbles: true }));
  // (All asked for now: once this waits for something, the browser takes them away.)
  const items = Array.from(e.dataTransfer?.items || []).filter((i) => i.kind === "file");
  const entries = items.map((i) => (i.webkitGetAsEntry && i.webkitGetAsEntry()) || i.getAsFile()).filter(Boolean);
  const found = [];
  const read = async (entry) => {
    if (entry instanceof File) return void found.push({ file: entry, path: "" });
    if (entry.isFile) {
      const file = await new Promise((ok, no) => entry.file(ok, no));
      return void found.push({ file, path: folder(entry.fullPath) });
    }
    const reader = entry.createReader();
    for (;;) {
      const some = await new Promise((ok, no) => reader.readEntries(ok, no));
      if (!some.length) return;
      for (const inside of some) await read(inside).catch((why) => console.warn("a dropped file can't be read:", why));
    }
  };
  for (const entry of entries) await read(entry).catch((why) => console.warn("a dropped file can't be read:", why));
  give(found);
}, true);

// Pasted files. (Cells of a spreadsheet and words from a document come with a picture of themselves: those are
// pasted as text, by the page itself.)
window.addEventListener("paste", (e) => {
  const found = Array.from(e.clipboardData?.files || []);
  if (!found.length || e.clipboardData.types.includes("text/html") && e.clipboardData.types.includes("text/plain")) return;
  e.preventDefault();
  e.stopImmediatePropagation();
  give(found.map((file) => ({ file, path: "" })), true);
}, true);

// Some bytes of a file, and a file made of bytes and pieces of others.
window.transferRead = async (file, from, to) => new Uint8Array(await file.slice(from, to).arrayBuffer());
window.transferMake = (pieces, name, type) => new File(pieces, name, { type });

// Gives the person a file: from an address, or bytes made in the page. (Following the address itself would make the
// browser ask whether to leave the page while files are on their way.)
window.transferDownload = (url, name = "") => {
  const a = Object.assign(document.createElement("a"), { href: url, download: name });
  a.style.display = "none";
  document.body.appendChild(a);
  a.click();
  a.remove();
};
window.transferSave = (name, type, bytes) => {
  const url = URL.createObjectURL(new Blob([bytes], { type }));
  window.transferDownload(url, name);
  setTimeout(() => URL.revokeObjectURL(url), 60000);
};

// A moment in words, in the language of the page.
const HOW = {
  when: { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit", hourCycle: "h23" },
  day: { day: "numeric", month: "long", year: "numeric" },
  time: { hour: "2-digit", minute: "2-digit", hourCycle: "h23" },
};
window.transferSaid = (seconds, language, how) =>
  new Date(seconds * 1000).toLocaleString(language === "en" ? "en-GB" : language, HOW[how]);

// Addresses.
window.transferPush = (path) => { if (path !== location.pathname) history.pushState(null, "", path); };
window.addEventListener("popstate", () => moved());
window.transferTitle = (title) => { document.title = title; };

// While something isn't finished, the browser asks before the page is left.
let busy = false;
window.transferBusy = (on) => { busy = on; };
window.addEventListener("beforeunload", (e) => { if (busy) e.preventDefault(); });

// Signing in. Beside the page when something in it isn't finished: that window carries a mark, which stays with it
// on its way past the sign-in, so it knows to tell the page and close itself once it is back here.
const MARK = "transfer signs in";
const told = "BroadcastChannel" in window ? new BroadcastChannel(MARK) : null;
if (told) told.onmessage = () => back();
const LEFT = "transfer signed out";
window.transferSignedOut = () => sessionStorage.getItem(LEFT) !== null;
window.transferKeepSignedOut = (on) => { if (on) sessionStorage.setItem(LEFT, "1"); else sessionStorage.removeItem(LEFT); };
window.transferSignIn = (path, aside) => {
  sessionStorage.removeItem(LEFT);
  const url = `/sign-in?to=${encodeURIComponent(path)}`;
  if (!aside) return void location.replace(url);
  sessionStorage.setItem(MARK, "1");
  const beside = window.open(url, "_blank");
  sessionStorage.removeItem(MARK);
  if (!beside) console.warn("the browser didn't allow a window to sign in with");
};
document.addEventListener("visibilitychange", () => { if (!document.hidden) back(); });
if (sessionStorage.getItem(MARK)) {
  sessionStorage.removeItem(MARK);
  told?.postMessage("");
  window.close();
}

try {
  const [page, branding] = await Promise.all([
    import(`./transflop_web.js${VERSION}`),
    fetch("/branding.json").then(response => {
      if (!response.ok) throw new Error("Cannot load branding");
      return response.text();
    }),
  ]);
  // (From the root: this one is looked for beside the page, and that can be "/ask/…".)
  await page.default({ module_or_path: `/transflop_web_bg.wasm${VERSION}` });
  const handle = new page.WebHandle();
  await handle.start(document.getElementById("page"), branding);
  loading.style.display = "none";
  const watch = setInterval(() => {
    const wrong = handle.panic_message();
    if (wrong) {
      clearInterval(watch);
      console.error(wrong);
      say(["Er ging iets mis op deze pagina. Laad de pagina opnieuw.", "Something went wrong on this page. Load it again.",
        "Etwas ist schiefgegangen. Laden Sie die Seite neu.", "Une erreur est survenue. Rechargez la page.",
        "Algo ha salido mal. Vuelva a cargar la página."][language()]);
    }
  }, 1000);
} catch (e) {
  console.error(e);
  say(brand + [" heeft een recente browser met WebGL nodig.", " needs a recent browser with WebGL.",
    " benötigt einen aktuellen Browser mit WebGL.", " nécessite un navigateur récent avec WebGL.",
    " necesita un navegador reciente con WebGL."][language()]);
}
