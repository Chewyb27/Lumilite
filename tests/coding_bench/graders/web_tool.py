import os, re, shutil, sys, tempfile
sys.path.insert(0, os.path.dirname(__file__))
from common import Checks, run

ws, task = sys.argv[1], sys.argv[2]
c = Checks()
page = os.path.join(ws, "index.html")
if not c.add("index.html exists", os.path.isfile(page)):
    c.finish(); sys.exit()
html = open(page, encoding="utf-8", errors="replace").read()
c.add("no CDN / external URLs in src/href", not re.search(r"""(src|href)\s*=\s*["']https?://""", html, re.I))
tmp = tempfile.mkdtemp()
# copy the whole workspace so relative css/js still load, then inject the checker before </body>
for name in os.listdir(ws):
    if name == ".git":
        continue
    s = os.path.join(ws, name)
    (shutil.copytree if os.path.isdir(s) else shutil.copy)(s, os.path.join(tmp, name))
check = open(os.path.join(task, "hidden", "check.js"), encoding="utf-8").read()
inj = html.replace("</body>", f"<script>{check}</script></body>") if "</body>" in html else html + f"<script>{check}</script>"
test_page = os.path.join(tmp, "index.html")
open(test_page, "w", encoding="utf-8").write(inj)
browser = r"C:\Program Files\Google\Chrome\Application\chrome.exe"  # headless Edge prints no DOM here
prof = tempfile.mkdtemp()
code, out = run([browser, "--headless=new", "--disable-gpu", "--disable-extensions", f"--user-data-dir={prof}", "--virtual-time-budget=4000", "--dump-dom", "file:///" + test_page.replace("\\", "/")], timeout=90)
m = re.search(r'<pre id="__bench">(.*?)</pre>', out, re.S)
if not m:
    c.add("checker ran in the page", False, out[-500:])
else:
    import html as h
    for line in h.unescape(m.group(1)).splitlines():
        name = line[5:]
        c.add(name.split(" :: ")[0], line.startswith("PASS"), name)
c.finish()
