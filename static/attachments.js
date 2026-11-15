// Attaching images and text files to a chat message: the paperclip, paste, and drag-and-drop all end up here.
// Each file is uploaded on its own as soon as it is picked (POST /api/uploads, raw bytes), so the chat message
// itself only carries ids. Big photos are shrunk in the browser first; the server checks everything again.

import { api, esc } from "./api.js";

const MAX_FILES = 6;
const MAX_IMAGE_BYTES = 6 * 1024 * 1024, MAX_DOC_BYTES = 2 * 1024 * 1024;
const MAX_SIDE = 1600;            // a screenshot stays readable at this size and costs far less to send

// A large image as a JPEG no bigger than MAX_SIDE on its long side. GIFs and small images go as they are.
async function shrink(file) {
  if (!file.type.startsWith("image/") || file.type === "image/gif") return file;
  let bmp;
  try { bmp = await createImageBitmap(file); } catch { return file; }   // not a real image: the server will say so
  const scale = Math.min(1, MAX_SIDE / Math.max(bmp.width, bmp.height));
  if (scale === 1 && file.size <= 1.5 * 1024 * 1024) return file;
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(bmp.width * scale);
  canvas.height = Math.round(bmp.height * scale);
  canvas.getContext("2d").drawImage(bmp, 0, 0, canvas.width, canvas.height);
  const blob = await new Promise((done) => canvas.toBlob(done, "image/jpeg", 0.85));
  if (!blob) return file;
  return new File([blob], file.name.replace(/\.[^.]*$/, "") + ".jpg", { type: "image/jpeg" });
}

export function createAttachments({ button, input, tray, dropTarget, pasteTarget }) {
  let items = [];      // { id, name, kind, url? }  (url: a local preview for images)
  let pending = 0;
  const note = (text) => { tray.dataset.note = text || ""; render(); };

  function render() {
    tray.hidden = !items.length && !pending && !tray.dataset.note;
    tray.innerHTML = items.map((f, i) => `<span class="chip" title="${esc(f.name)}">
        ${f.url ? `<img src="${f.url}" alt="">` : "📄"} <span class="chip-name">${esc(f.name)}</span>
        <button type="button" class="chip-x" data-i="${i}" aria-label="Remove ${esc(f.name)}">×</button></span>`).join("")
      + (pending ? `<span class="hint">Adding ${pending} file${pending > 1 ? "s" : ""}…</span>` : "")
      + (tray.dataset.note ? `<span class="bad-text attach-note">${esc(tray.dataset.note)}</span>` : "");
    tray.querySelectorAll(".chip-x").forEach((b) => b.addEventListener("click", () => {
      const [gone] = items.splice(+b.dataset.i, 1);
      if (gone?.url) URL.revokeObjectURL(gone.url);
      note("");
    }));
  }

  async function add(fileList) {
    const files = [...fileList];
    if (!files.length) return;
    note("");
    for (const raw of files) {
      if (items.length + pending >= MAX_FILES) { note(`You can attach up to ${MAX_FILES} files.`); break; }
      pending++;
      render();
      try {
        const file = await shrink(raw);
        const isImage = file.type.startsWith("image/");
        if (file.size > (isImage ? MAX_IMAGE_BYTES : MAX_DOC_BYTES)) {
          throw new Error(isImage ? `${raw.name} is over 6 MB even after shrinking.` : `${raw.name} is over 2 MB.`);
        }
        const r = await api(`/api/uploads?name=${encodeURIComponent(file.name)}&type=${encodeURIComponent(file.type)}`,
          { method: "POST", body: file, raw: true });
        const data = await r.json().catch(() => ({}));
        if (!r.ok) throw new Error(`${raw.name}: ${data.detail || `the upload failed (HTTP ${r.status})`}`);
        items.push({ ...data, url: data.kind === "image" ? URL.createObjectURL(file) : null });
      } catch (e) {
        tray.dataset.note = e.message || String(e);
      } finally {
        pending--;
        render();
      }
    }
  }

  button.addEventListener("click", () => input.click());
  input.addEventListener("change", () => { add(input.files); input.value = ""; });
  pasteTarget?.addEventListener("paste", (e) => {
    const files = [...(e.clipboardData?.files || [])];
    if (files.length) { e.preventDefault(); add(files); }      // a pasted screenshot; plain text pastes as usual
  });
  if (dropTarget) {
    const over = (on) => dropTarget.classList.toggle("attach-drop", on);
    dropTarget.addEventListener("dragover", (e) => { if (e.dataTransfer?.types?.includes("Files")) { e.preventDefault(); over(true); } });
    dropTarget.addEventListener("dragleave", () => over(false));
    dropTarget.addEventListener("drop", (e) => {
      if (!e.dataTransfer?.files?.length) return;
      e.preventDefault();
      over(false);
      add(e.dataTransfer.files);
    });
  }
  render();
  return {
    get count() { return items.length; },
    get busy() { return pending > 0; },
    // The files for the message being sent; the tray empties (previews stay alive for the chat bubble).
    take() { const out = items; items = []; note(""); return out; },
  };
}

// The attachments shown under a message: image thumbnails and file names. Images without a local preview
// (history after a restart) are fetched with the window's token, since an <img src> can't send it.
export function renderAttachments(el, files) {
  if (!files?.length) return;
  const box = document.createElement("div");
  box.className = "msg-attachments";
  for (const f of files) {
    if (f.kind === "image") {
      const img = document.createElement("img");
      img.alt = f.name;
      img.title = f.name;
      if (f.url) img.src = f.url;
      else api(`/api/uploads/${encodeURIComponent(f.id)}`, { raw: true }).then(async (r) => { if (r.ok) img.src = URL.createObjectURL(await r.blob()); }).catch(() => {});
      box.appendChild(img);
    } else {
      const chip = document.createElement("span");
      chip.className = "chip";
      chip.textContent = `📄 ${f.name}`;
      box.appendChild(chip);
    }
  }
  el.appendChild(box);
}
