// Fallback: if the app script fails to load (syntax error, bad import), say so in the chat log.
window.addEventListener("error", (e) => {
  if (window.__appLoaded) return;
  const log = document.querySelector(".log");
  if (!log) return;
  const d = document.createElement("div");
  d.className = "msg error";
  d.textContent = "App failed to load: " + (e.message || "script error") + (e.filename ? " (" + e.filename.split("/").pop() + ":" + e.lineno + ")" : "");
  log.appendChild(d);
});
