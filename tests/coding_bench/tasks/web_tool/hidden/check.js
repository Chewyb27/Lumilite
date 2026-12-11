// Injected after the page's own scripts. Drives the page and writes the verdict into #__bench.
(function () {
  const out = [];
  const ok = (name, cond, extra) => out.push((cond ? "PASS " : "FAIL ") + name + (extra ? " :: " + extra : ""));
  const $ = (s) => document.querySelector(s);
  function set(sel, v) {
    const el = $(sel);
    if (!el) return false;
    el.value = v;
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
    return true;
  }
  const visible = (el) => !!el && el.offsetParent !== null && getComputedStyle(el).visibility !== "hidden" && getComputedStyle(el).display !== "none";
  const txt = (sel) => ($(sel) ? $(sel).textContent.trim() : "");
  setTimeout(() => {
    try {
      ok("has inputs", !!$("#bill") && !!$("#tip") && !!$("#people") && !!$("#per-person") && !!$("#error"));
      set("#bill", "100"); set("#tip", "10"); set("#people", "4");
      ok("100 +10% / 4 = 27.50", /27\.50/.test(txt("#per-person")), txt("#per-person"));
      ok("result visible", visible($("#per-person")));
      ok("no error shown", !visible($("#error")) || txt("#error") === "", txt("#error"));
      set("#bill", "85.40"); set("#tip", "15"); set("#people", "3");
      ok("85.40 +15% / 3 = 32.74", /32\.74/.test(txt("#per-person")), txt("#per-person"));
      set("#people", "0");
      ok("people 0 shows error", visible($("#error")) && txt("#error").length > 0, txt("#error"));
      ok("people 0 hides result", !visible($("#per-person")) || txt("#per-person") === "", txt("#per-person"));
      set("#people", "2"); set("#bill", "");
      ok("empty bill shows error", visible($("#error")) && txt("#error").length > 0, txt("#error"));
      set("#bill", "50"); set("#tip", "0");
      ok("recovers: 50 / 2 = 25.00", /25\.00/.test(txt("#per-person")) && visible($("#per-person")), txt("#per-person"));
      ok("error cleared after recovery", !visible($("#error")) || txt("#error") === "", txt("#error"));
      ok("no external scripts", ![...document.scripts].some((s) => s.src && !s.src.startsWith("file:")));
    } catch (e) {
      ok("no exception", false, String(e));
    }
    const d = document.createElement("pre");
    d.id = "__bench";
    d.textContent = out.join("\n");
    document.body.appendChild(d);
  }, 300);
})();
