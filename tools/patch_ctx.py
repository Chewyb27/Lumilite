import io
p = "src/agent.rs"
d = io.open(p, encoding="utf-8").read()
old = '    if s(st, &["provider", "kind"]) == "local" {\n        if let Some(c) = st["local"]["chat"]["ctx"].as_u64().filter(|c| *c >= 2048) {\n            return c;\n        }\n    }\n    DEFAULT_WINDOW'
new = '    // a local server\'s own context setting only applies to that server; cloud models get DEFAULT_WINDOW\n    if settings::LOCAL_PROVIDERS.contains(&s(st, &["provider", "kind"]).as_str()) {\n        if let Some(c) = st["local"]["chat"]["ctx"].as_u64().filter(|c| *c >= 2048) {\n            return c;\n        }\n    }\n    DEFAULT_WINDOW'
assert d.count(old) == 1, d.count(old)
io.open(p, "w", encoding="utf-8", newline="").write(d.replace(old, new))
print("patched")
