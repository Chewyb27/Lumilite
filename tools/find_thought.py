with open('static/app.js', 'r', encoding='utf-8') as f:
    c = f.read()
i = c.find('case "thought"')
print(repr(c[i:i+300]))