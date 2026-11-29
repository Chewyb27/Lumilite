with open('static/app.js', 'r', encoding='utf-8') as f:
    c = f.read()

old = '''case "thought": {
          if (!bubble) bubble = addMsg("ai", said);
          const t = document.createElement("div");
          t.className = "thought";
          t.textContent = ev.text;
          bubble.appendChild(t);
          break;
        }'''

new = '''case "thought": {
          if (!bubble) bubble = addMsg("ai", said);
          const t = document.createElement("div");
          t.className = "thought";
          t.textContent = ev.text;
          bubble.appendChild(t);
          scrollDown();
          break;
        }'''

if old in c:
    c = c.replace(old, new)
    with open('static/app.js', 'w', encoding='utf-8') as f:
        f.write(c)
    print("Done")
else:
    print("Not found")