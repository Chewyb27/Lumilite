// First run (or "Run setup again"): storage -> name -> avatar -> voice -> personality -> this PC -> keys, in stages you can move
// back and forth through freely. Only the name and keys are needed to finish; the rest can be skipped and done later.

import { get, post, toast, esc } from "./api.js";
import { afterSettingsChange, ui } from "./app.js";
import { storageForm, nameForm, avatarForm, voiceForm, personalityForm, keysForm } from "./forms.js";
import { localConfigForm } from "./local_config.js";

const STAGES = [
  ["storage", "Storage", (el, st) => storageForm(el, st, { setup: true })],
  ["name", "Name", nameForm],
  ["avatar", "Avatar", avatarForm],
  ["voice", "Voice", voiceForm],
  ["personality", "Personality", personalityForm],
  ["local", "This PC", (el, st) => localConfigForm(el, st, { setup: true })],
  ["keys", "Brain", keysForm],
];

export async function openSetup(startAt = 0) {
  const modal = document.querySelector(".modal.setup");
  modal.hidden = false;
  let i = startAt, form = null, st = await get("/api/state");

  async function show() {
    const done = st.settings.setup_done || [];
    modal.innerHTML = `
      <div class="sheet">
        <header><h2>${st.settings.name ? `Set up ${esc(st.settings.name)}` : "Make your AI"}</h2><div class="spacer"></div>
          <div class="stages">${STAGES.map(([k, t], n) => `<button data-n="${n}" class="${n === i ? "on" : ""} ${done.includes(k) ? "done" : ""}">${n + 1}. ${t}</button>`).join("")}</div>
        </header>
        <div class="pane"></div>
        <footer>
          <button class="back" ${i === 0 ? "disabled" : ""}>Back</button>
          <span class="hint">${i === 2 || i === 3 || i === 5 ? "Optional -- skip it if you like." : ""}</span>
          <div class="spacer"></div>
          ${st.setup_complete ? '<button class="close">Close</button>' : ""}
          <button class="primary next">${i === STAGES.length - 1 ? "Finish" : "Next"}</button>
        </footer>
      </div>`;
    form = (await STAGES[i][2](modal.querySelector(".pane"), st)) || {};
    modal.querySelector(".back").addEventListener("click", () => go(i - 1));
    modal.querySelector(".next").addEventListener("click", () => go(i + 1));
    modal.querySelector(".close")?.addEventListener("click", () => go(-1, true));
    modal.querySelectorAll(".stages button").forEach((b) => b.addEventListener("click", () => go(+b.dataset.n)));
  }

  async function go(to, closing = false) {
    try {
      await form.save?.();
      await post("/api/setup/stage", { stage: STAGES[i][0] });
    } catch (e) { toast(e.message); return; }
    st = await get("/api/state");
    await afterSettingsChange();
    if (closing || to >= STAGES.length) {
      if (!st.setup_complete) {
        toast("Your AI needs a name (stage 1) and a working brain (the last stage) before you can start.");
        i = st.settings.setup_done.includes("name") ? STAGES.length - 1 : 1;
        return show();
      }
      modal.hidden = true;
      modal.innerHTML = "";
      ui.loadHistory();
      return;
    }
    i = Math.max(0, to);
    show();
  }

  show();
}
