const choices = document.querySelectorAll(".choices a");
const screen = document.querySelector(".screen");
const screenshot = screen.querySelector("img");

for (const choice of choices) {
  choice.addEventListener("click", event => {
    if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
    event.preventDefault();
    for (const item of choices) item.removeAttribute("aria-current");
    choice.setAttribute("aria-current", "true");
    screen.href = screenshot.src = choice.href;
    screenshot.alt = choice.querySelector("strong").textContent + " — open full screenshot";
  });
}

const copy = document.querySelector("#copy-command");
if (navigator.clipboard) {
  copy.hidden = false;
  const label = copy.querySelector("span");
  let reset;
  copy.addEventListener("click", async () => {
    const code = document.querySelector("code");
    try {
      await navigator.clipboard.writeText(code.textContent);
      label.textContent = "Copied!";
    } catch {
      window.getSelection().selectAllChildren(code);
      label.textContent = "Copy manually";
    }
    clearTimeout(reset);
    reset = setTimeout(() => { label.textContent = "Copy"; }, 2500);
  });
}
