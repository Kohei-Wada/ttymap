"""Fails when the front page's Lua example differs from the first plugin in docs/plugin-api.md."""
import html, re, sys
page = open("site/index.html", encoding="utf-8").read()
shown = html.unescape(re.sub(r"<[^>]+>", "", re.search(r'<code class="language-lua" id="lua">(.*?)</code>', page, re.S).group(1)))
docs = open("docs/plugin-api.md", encoding="utf-8").read()
first = re.search(r"## A first plugin.*?```lua\n(.*?)```", docs, re.S).group(1)
if shown.strip() != first.strip():
    sys.exit("site/index.html: the Lua example is not the first plugin in docs/plugin-api.md")
