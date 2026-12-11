import os, re, sys
sys.path.insert(0, os.path.dirname(__file__))
from common import Checks, run

ws, task = sys.argv[1], sys.argv[2]
c = Checks()
src = os.path.join(ws, "src", "tools.rs")
code_txt = open(src, encoding="utf-8").read()
code, out = run(["git", "diff", "--stat", "HEAD"], cwd=ws)
c.add("only a focused change", out.count("|") <= 3, out[-400:])
# her tests: the whole tools module
code, out = run(["cargo", "test", "--quiet", "tools::"], cwd=ws, timeout=900)
c.add("cargo test tools:: passes", code == 0, out[-600:])
c.add("she added a test about list_dir", bool(re.search(r"#\[test\][^#]*?list_dir", code_txt, re.S)) or code_txt.count("list_dir") > 4)
hidden = r'''

#[cfg(test)]
mod bench_hidden {
    use super::*;
    fn listing(n: usize) -> String {
        let dir = std::env::temp_dir().join(format!("bench-ls-{}-{}", n, crate::sys::hex_id(6)));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..n { std::fs::write(dir.join(format!("f{i:04}.txt")), "x").unwrap(); }
        let mut ctx = Ctx { workspace: dir.to_string_lossy().to_string(), settings: serde_json::json!({}), images: vec![] };
        let (ok, text) = call("list_dir", &serde_json::json!({"path": ""}), &mut ctx);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok, "{text}");
        text
    }
    #[test]
    fn bench_cut_listing_says_how_many_more() {
        let t = listing(450);
        assert!(t.contains("f0000.txt"));
        assert!(t.contains("50") && t.to_lowercase().contains("more"), "no '50 more' note: ...{}", &t[t.len().saturating_sub(200)..]);
    }
    #[test]
    fn bench_short_listing_has_no_note() {
        let t = listing(10);
        assert!(!t.to_lowercase().contains("more"), "{t}");
        assert_eq!(t.lines().count(), 10, "{t}");
    }
}
'''
open(src, "a", encoding="utf-8").write(hidden)
try:
    code, out = run(["cargo", "test", "--quiet", "bench_hidden"], cwd=ws, timeout=900)
finally:
    open(src, "w", encoding="utf-8").write(code_txt)
for name in ["bench_cut_listing_says_how_many_more", "bench_short_listing_has_no_note"]:
    m = re.search(name + r" \.\.\. (ok|FAILED)", out)
    c.add("hidden " + name, bool(m and m.group(1) == "ok") or (code == 0 and "2 passed" in out), (m.group(0) if m else out[-500:]))
c.finish()
