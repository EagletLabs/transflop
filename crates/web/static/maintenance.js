// The canvas may be deployed separately. Native date controls use the administrator's local time.
const strings = {
  title: ["Maintenance notice", "Onderhoudsbericht", "Wartungshinweis", "Avis de maintenance", "Aviso de mantenimiento"],
  schedule: ["Schedule notice", "Bericht plannen", "Hinweis planen", "Planifier un avis", "Programar aviso"],
  edit: ["Edit notice", "Bericht wijzigen", "Hinweis ändern", "Modifier l’avis", "Editar aviso"],
  help: ["Visible to everyone, including visitors with a link. Transfers stay available.",
    "Zichtbaar voor iedereen, ook voor bezoekers met een link. Transfers blijven beschikbaar.",
    "Für alle sichtbar, auch für Besucher mit Link. Transfers bleiben verfügbar.",
    "Visible par tous, y compris les visiteurs avec un lien. Les transferts restent disponibles.",
    "Visible para todos, incluso para visitantes con enlace. Las transferencias seguirán disponibles."],
  message: ["Message", "Bericht", "Nachricht", "Message", "Mensaje"],
  start: ["Starts", "Begint", "Beginn", "Début", "Inicio"],
  end: ["Ends", "Eindigt", "Ende", "Fin", "Fin"],
  now: ["Now", "Nu", "Jetzt", "Maintenant", "Ahora"],
  today: ["Today 17:00", "Vandaag 17:00", "Heute 17:00", "Aujourd’hui 17 h", "Hoy 17:00"],
  days: ["3 days after start", "3 dagen na begin", "3 Tage nach Beginn", "3 jours après le début", "3 días desde el inicio"],
  save: ["Save", "Opslaan", "Speichern", "Enregistrer", "Guardar"],
  cancel: ["Cancel", "Annuleren", "Abbrechen", "Annuler", "Cancelar"],
  clear: ["Remove notice", "Bericht verwijderen", "Hinweis entfernen", "Supprimer l’avis", "Eliminar aviso"],
  confirm: ["Remove this notice?", "Dit bericht verwijderen?", "Diesen Hinweis entfernen?", "Supprimer cet avis ?", "¿Eliminar este aviso?"],
  invalid: ["Enter a message and valid times. The end must be after the start and in the future.",
    "Vul een bericht en geldige tijden in. Het einde moet na het begin en in de toekomst liggen.",
    "Nachricht und gültige Zeiten eingeben. Das Ende muss nach dem Beginn und in der Zukunft liegen.",
    "Saisissez un message et des heures valides. La fin doit être à venir et postérieure au début.",
    "Escribe un mensaje y horas válidas. El fin debe ser posterior al inicio y estar en el futuro."],
  failed: ["Couldn’t update the notice. Try again.", "Bijwerken mislukt. Probeer het opnieuw.",
    "Änderung fehlgeschlagen. Bitte erneut versuchen.", "Échec de la modification. Réessayez.", "No se pudo actualizar el aviso. Inténtalo de nuevo."],
};
const language = () => document.documentElement.lang;
const t = key => strings[key][["en", "nl", "de", "fr", "es"].indexOf(language())] || strings[key][0];
const format = seconds => new Date(seconds * 1000).toLocaleString(language(), {dateStyle:"medium", timeStyle:"short"});

const css = document.createElement("style");
css.textContent = `
  canvas#page { top: var(--notice-height, 0px) !important; height: calc(100% - var(--notice-height, 0px)) !important; }
  #notice-bar, #notice-editor { font: 15px/1.45 system-ui, sans-serif; color: #172f49; }
  #notice-bar:not([hidden]) { display:flex; align-items:center; justify-content:center; gap:12px;
    flex-wrap:wrap; padding:8px 16px; background:#edf4fc; border-bottom:1px solid #c9d9eb;
    max-height:26vh; overflow:auto; position:relative; z-index:1; }
  #notice-bar.active { background:#fff1cf; border-color:#daa447; color:#56370a; }
  #notice-info { max-width:1100px; white-space:pre-line; overflow-wrap:anywhere; }
  #notice-info strong { margin-right:12px; }
  #notice-bar small { display:block; font-size:13px; margin-top:2px; }
  #notice-editor { width:min(530px, 92vw); max-height:90dvh; padding:clamp(16px,4vw,28px); box-sizing:border-box;
    background:white; border:0; border-radius:14px; box-shadow:0 12px 64px #0e223748; }
  #notice-editor::backdrop { background:#10253d80; }
  #notice-editor h2 { font-size:22px; line-height:1.2; margin:0; }
  #notice-editor p { color:#52677a; margin:8px 0 16px; }
  #notice-editor label { display:block; margin-top:14px; font-weight:600; }
  #notice-editor textarea, #notice-editor input { display:block; color:inherit; font:400 16px/1.4 system-ui;
    background:transparent; box-sizing:border-box; width:100%; min-width:0; margin-top:5px; padding:9px;
    border:1px solid #94a8bc; border-radius:7px; resize:vertical; }
  #notice-editor footer, #notice-editor .shortcuts { display:flex; align-items:center; flex-wrap:wrap; gap:8px; }
  #notice-editor footer { justify-content:flex-end; margin-top:22px; }
  #notice-editor button, #notice-bar button { cursor:pointer; padding:7px 13px; background:#fff; font:600 14px/1.4 system-ui;
    color:#174f85; border:1px solid #99b3ce; border-radius:7px; }
  #notice-editor .shortcuts button { font-size:13px; border:none; padding:5px 0; margin-right:8px; background:transparent; }
  #notice-editor button:hover, #notice-bar button:hover { text-decoration:underline; }
  #notice-editor button[type=submit] { color:white; background:#145c9e; border-color:#145c9e; }
  #notice-editor #remove-notice { margin-right:auto; border-color:transparent; color:#ae2c26; }
  #notice-editor [role=alert] { color:#ae2c26; }
  #notice-editor :focus-visible, #notice-bar button:focus-visible { outline:3px solid #397abd; outline-offset:2px; }
`;
document.head.append(css);

const bar = document.createElement("aside");
bar.id = "notice-bar";
bar.hidden = true;
const info = document.createElement("div");
info.id = "notice-info";
info.setAttribute("role", "status");
const edit = document.createElement("button");
bar.append(info, edit);
document.body.prepend(bar);
new ResizeObserver(() => {
  document.documentElement.style.setProperty("--notice-height", bar.offsetHeight + "px");
}).observe(bar);

const dialog = document.createElement("dialog");
dialog.id = "notice-editor";
dialog.setAttribute("aria-labelledby", "notice-heading");
document.body.append(dialog);
// Keep keyboard and clipboard events inside the editor, away from canvas shortcuts.
for (const name of ["keydown", "keyup", "copy", "cut", "paste"]) dialog.addEventListener(name, e => e.stopPropagation());

function local(date) {
  const pad = n => String(n).padStart(2, "0");
  return date.getFullYear() + "-" + pad(date.getMonth()+1) + "-" + pad(date.getDate()) +
    "T" + pad(date.getHours()) + ":" + pad(date.getMinutes());
}

async function admin(action, fields = {}) {
  const result = await fetch("/api/admin/maintenance", {
    method:"POST", headers:{"X-Transfer-Request":"1", "Content-Type":"application/json"},
    body:JSON.stringify({ action, ...fields }), signal:AbortSignal.timeout(10000),
  });
  if (!result.ok) throw new Error(String(result.status));
  return result.json();
}

let managed, active;
let lastDrawn;
function render() {
  const state = JSON.stringify([language(), active, !!managed, managed?.notice]);
  if (state === lastDrawn) return;
  lastDrawn = state;
  const notice = active || managed?.notice;
  info.replaceChildren();
  const heading = document.createElement("strong");
  heading.textContent = t("title");
  info.append(heading);
  if (notice) {
    // Admin text is always plain text, including when it looks like markup.
    info.append(notice.message);
    const times = document.createElement("small");
    times.textContent = active ? t("end") + " " + format(notice.end) : format(notice.start) + " – " + format(notice.end);
    info.append(times);
  }
  edit.hidden = !managed;
  edit.textContent = t(managed?.notice ? "edit" : "schedule");
  bar.hidden = !active && !managed;
  bar.classList.toggle("active", !!active);
}

function openEditor({notice, now}) {
  // Only built-in labels are interpolated. The message is assigned to the textarea below.
  dialog.innerHTML = `<form>
    <h2 id="notice-heading">${t("title")}</h2><p>${t("help")}</p>
    <label>${t("message")}<textarea name="message" rows="3" maxlength="500" required autofocus></textarea></label>
    <label>${t("start")} · ${Intl.DateTimeFormat().resolvedOptions().timeZone}
      <input type="datetime-local" name="start" required></label>
    <div class="shortcuts"><button type="button" id="now">${t("now")}</button>
      <button type="button" id="today">${t("today")}</button></div>
    <label>${t("end")}<input type="datetime-local" name="end" required></label>
    <div class="shortcuts"><button type="button" id="days">${t("days")}</button></div>
    <p role="alert"></p>
    <footer><button type="button" id="remove-notice">${t("clear")}</button>
      <button type="button" id="cancel-notice">${t("cancel")}</button>
      <button type="submit">${t("save")}</button></footer>
    </form>`;
  const form = dialog.querySelector("form");
  const {message, start, end} = form.elements;
  const error = form.querySelector("[role=alert]");
  const opened = performance.now();
  const clock = () => now * 1000 + performance.now() - opened;
  let follow = !notice;
  function threeDays() {
    const date = new Date(start.value);
    if (!Number.isFinite(date.getTime())) return;
    date.setDate(date.getDate() + 3);
    end.value = local(date);
    follow = true;
  }
  function begin(date) {
    start.value = local(date);
    if (follow) threeDays();
  }
  begin(new Date((notice?.start ?? now) * 1000));
  if (notice) {
    message.value = notice.message;
    end.value = local(new Date(notice.end * 1000));
  }
  start.onchange = () => { if (follow) threeDays(); };
  end.oninput = () => { follow = false; };
  form.querySelector("#now").onclick = () => begin(new Date(clock()));
  form.querySelector("#today").onclick = () => {
    const date = new Date(clock());
    date.setHours(17, 0, 0, 0);
    begin(date);
  };
  form.querySelector("#days").onclick = threeDays;
  form.querySelector("#cancel-notice").onclick = () => dialog.close();
  async function submit(action, fields) {
    const buttons = form.querySelectorAll("button");
    buttons.forEach(b => b.disabled = true);
    try {
      await admin(action, fields);
      dialog.close();
      refresh();
    } catch (e) {
      error.textContent = t(e.message === "400" ? "invalid" : "failed");
      buttons.forEach(b => b.disabled = false);
    }
  }
  const remove = form.querySelector("#remove-notice");
  remove.hidden = !notice;
  remove.onclick = () => { if (confirm(t("confirm"))) submit("clear"); };
  form.onsubmit = e => {
    e.preventDefault();
    const a = new Date(start.value), b = new Date(end.value);
    // Reject nonexistent local times during the spring clock change.
    if (!message.value.trim() || local(a) !== start.value || local(b) !== end.value || b <= a || b <= clock()) {
      error.textContent = t("invalid");
      return;
    }
    submit("set", { message:message.value.trim(), start:a.getTime()/1000, end:b.getTime()/1000 });
  };
  dialog.showModal();
}

const isAdminPage = () => location.pathname.replace(/\/+$/, "") === "/admin";
edit.onclick = async () => {
  edit.disabled = true;
  try {
    const current = await admin("get");
    if (isAdminPage()) openEditor(current);
  } catch {
    alert(t("failed"));
    refresh();
  } finally {
    edit.disabled = false;
  }
};

let timer, expiry, generation = 0;
async function refresh() {
  const request = ++generation;
  clearTimeout(timer);
  if (!isAdminPage() && (managed || dialog.open)) {
    managed = null;
    if (dialog.open) dialog.close();
    render();
  }
  if (document.hidden) return;
  if (isAdminPage()) {
    admin("get").catch(() => null).then(result => {
      if (request !== generation || !isAdminPage()) return;
      managed = result;
      if (!managed && dialog.open) dialog.close();
      render();
    });
  }
  let delay = 30;
  try {
    const response = await fetch("/api/maintenance", {signal:AbortSignal.timeout(10000)});
    if (!response.ok) throw new Error();
    const data = await response.json();
    if (request !== generation) return;
    active = data.notice;
    delay = data.refresh;
    clearTimeout(expiry);
    if (active) {
      expiry = setTimeout(() => {
        active = null;
        if (managed?.notice?.end <= data.notice.end) managed = null;
        render();
      }, Math.min((active.end - data.now) * 1000, 2147483647));
    }
    render();
  } catch {
    // A transient network failure should not interrupt transfers or extend a notice past its end.
    delay = 10;
  }
  if (request === generation) timer = setTimeout(refresh, delay * 1000);
}

// The canvas app updates the page title on client-side navigation and language changes.
new MutationObserver(refresh).observe(document.querySelector("title"), {childList:true, subtree:true, characterData:true});
document.addEventListener("visibilitychange", refresh);
window.addEventListener("pageshow", event => { if (event.persisted) refresh(); });
refresh();
