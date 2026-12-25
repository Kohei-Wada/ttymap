"""The plugins page's cards for the ttymap organization's other plugins.

  python3 site/org.py fetch DIR   asks GitHub, writes DIR/org.json and the media (needs ffmpeg for films)
  python3 site/org.py page DIR SITE   puts DIR's cards in SITE/plugins.html (site/build.sh does, with ORG_DIR)

A plugin is a public, not archived repository of github.com/ttymap with the topic ttymap-plugin.
Its picture is assets/cover.png; its film, cover.mp4 in its release site-media. A card written by
hand in plugins.html, linking a repository of github.com/ttymap, plays that repository's film the
same way, over its own picture. Any failure to ask GitHub, or a broken answer, ends fetch with
an error. GH_TOKEN, if set, is sent.
"""
import html, http.client, json, os, re, shutil, subprocess, sys, time, urllib.error, urllib.request
from PIL import Image

ORG, TOPIC = "ttymap", "ttymap-plugin"
MARK = "<!-- site/org.py adds the organization's other plugins here -->"
WIDTH = 1280
TRIES = 3


def pick(repos):
    return sorted((r for r in repos if not r["private"] and not r["archived"] and TOPIC in r["topics"]),
                  key=lambda r: r["name"])


def shown(text):
    return set(re.findall(rf'href="https://github.com/{ORG}/([^"/]+)"', text))


def with_media(repos, hand_written):
    return sorted((r for r in repos if not r["private"] and not r["archived"]
                   and (TOPIC in r["topics"] or r["name"] in hand_written)), key=lambda r: r["name"])


def get(url):
    req = urllib.request.Request(url, headers={"Accept": "application/vnd.github+json"})
    if os.environ.get("GH_TOKEN") and url.startswith("https://api.github.com/"):
        req.add_header("Authorization", f"Bearer {os.environ['GH_TOKEN']}")
    for attempt in range(1, TRIES + 1):
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                return r.read()
        except urllib.error.HTTPError as e:
            if attempt == TRIES or not (e.code == 429 or e.code >= 500):
                raise
        except (urllib.error.URLError, http.client.HTTPException, OSError):
            if attempt == TRIES:
                raise
        time.sleep(5 * attempt)


def maybe(url):
    try:
        return get(url)
    except urllib.error.HTTPError as e:
        if e.code == 404:
            return None
        raise


def fetch(out):
    os.makedirs(out, exist_ok=True)
    repos, n = [], 1
    while True:
        batch = json.loads(get(f"https://api.github.com/orgs/{ORG}/repos?type=public&per_page=100&page={n}"))
        repos += batch
        if len(batch) < 100:
            break
        n += 1
    chosen = pick(repos)
    if not chosen:
        sys.exit(f"no public repository of {ORG} has the topic {TOPIC}")
    with open(f"{os.path.dirname(os.path.abspath(__file__))}/plugins.html", encoding="utf-8") as f:
        hand_written = shown(f.read())
    for r in with_media(repos, hand_written):
        name = r["name"]
        picture = maybe(f"https://raw.githubusercontent.com/{ORG}/{name}/{r['default_branch']}/assets/cover.png")
        if picture is not None:
            with open(f"{out}/{name}.png", "wb") as f:
                f.write(picture)
            with Image.open(f"{out}/{name}.png") as im:
                im.load()
        release = maybe(f"https://api.github.com/repos/{ORG}/{name}/releases/tags/site-media")
        cover = [a for a in json.loads(release)["assets"] if a["name"] == "cover.mp4"] if release else []
        if cover:
            with open(f"{out}/{name}-cover.mp4", "wb") as f:
                f.write(get(cover[0]["browser_download_url"]))
            subprocess.run([f"{os.path.dirname(os.path.abspath(__file__))}/film.sh",
                            f"{out}/{name}-cover.mp4", name, "", out], check=True, stdout=subprocess.DEVNULL)
            os.remove(f"{out}/{name}-cover.mp4")
            os.remove(f"{out}/{name}.txt")
        print(name, "picture" if picture is not None else "-", "film" if cover else "-")
    with open(f"{out}/org.json", "w", encoding="utf-8") as f:
        json.dump([{"repo": r["name"], "description": r["description"] or ""} for r in chosen], f, indent=1)


def film(org, site, repo, img):
    """The picture whose attributes are img, playing the repository's film if it has one."""
    if not os.path.exists(f"{org}/{repo}.mp4"):
        return f"<img {img}>"
    for f in [f"{repo}.mp4", f"{repo}-small.mp4"]:
        shutil.copy(f"{org}/{f}", f"{site}/img/org-{f}")
    e = html.escape
    return (f'<figure class="film" data-film="img/org-{e(repo)}" data-label="the {e(repo.removeprefix("ttymap-"))} film">'
            f'<img class="still" {img}><button class="pause" hidden>Pause</button></figure>')


def card(org, site, repo, description):
    name = repo.removeprefix("ttymap-")
    e, top = html.escape, ""
    moving = os.path.exists(f"{org}/{repo}.mp4")
    still = f"{repo}.png" if os.path.exists(f"{org}/{repo}.png") else f"{repo}.jpg" if moving else None
    if still:
        ext = still.rsplit(".", 1)[1]
        with Image.open(f"{org}/{still}") as im:
            if im.width > WIDTH:
                im = im.resize((WIDTH, round(im.height * WIDTH / im.width)), Image.LANCZOS)
            if ext == "png":
                im = im.convert("RGB").quantize(256)
            im.save(f"{site}/img/org-{repo}.{ext}", optimize=True)
        img = (f'src="img/org-{e(repo)}.{ext}" width="{im.width}" height="{im.height}" '
               f'alt="{e(name)} in ttymap" loading="lazy"')
        top = film(org, site, repo, img)
    about = f"<p>{e(description)}</p>" if description else ""
    return (f'<article id="{e(name)}">{top}\n<h3><code>{e(name)}</code></h3>{about}\n'
            f'<pre><code>{{ "{ORG}/{e(repo)}" }},</code></pre>\n'
            f'<a href="https://github.com/{ORG}/{e(repo)}">{ORG}/{e(repo)}</a></article>')


def page(org, site):
    path = f"{site}/plugins.html"
    with open(path, encoding="utf-8") as f:
        text = f.read()
    assert MARK in text, f"{path}: no {MARK}"
    hand_written = shown(text)
    for repo in sorted(hand_written):
        link = text.index(f'href="https://github.com/{ORG}/{repo}"')
        start = text.rindex("<article ", 0, link)
        i = text.find("<img ", start, link)
        if i >= 0:
            j = text.index(">", i)
            text = text[:i] + film(org, site, repo, text[i + 5:j]) + text[j + 1:]
    with open(f"{org}/org.json", encoding="utf-8") as f:
        plugins = json.load(f)
    cards = [card(org, site, p["repo"], p["description"]) for p in plugins if p["repo"] not in hand_written]
    section = ""
    if cards:
        section = ('<section class="plugins" aria-labelledby="add">\n<h2 id="add">To add yourself</h2>\n'
                   f'<p class="from">Also in <a href="https://github.com/{ORG}">github.com/{ORG}</a>, '
                   'and loaded only once you add their line.</p>\n<div class="plugs">\n'
                   + "\n".join(cards) + "\n</div>\n</section>")
    with open(path, "w", encoding="utf-8") as f:
        f.write(text.replace(MARK, section))


if __name__ == "__main__":
    if sys.argv[1:2] == ["fetch"] and len(sys.argv) == 3:
        fetch(sys.argv[2])
    elif sys.argv[1:2] == ["page"] and len(sys.argv) == 4:
        page(sys.argv[2], sys.argv[3])
    else:
        sys.exit(__doc__)
