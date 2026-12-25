"""Tests for site/org.py, offline: python3 site/org_test.py"""
import json, os, shutil, tempfile, unittest
from PIL import Image
import org

SITE = os.path.dirname(os.path.abspath(__file__))


def repo(name, topics=("ttymap-plugin",), private=False, archived=False):
    return {"name": name, "topics": list(topics), "private": private, "archived": archived,
            "description": f"About {name}", "default_branch": "main"}


class Pick(unittest.TestCase):
    def test_public_unarchived_with_topic_by_name(self):
        repos = [repo("ttymap-wiki"), repo("ttymap-cars"), repo("ttymap-hello", topics=()),
                 repo("ttymap-weather", private=True), repo("ttymap-old", archived=True)]
        self.assertEqual([r["name"] for r in org.pick(repos)], ["ttymap-cars", "ttymap-wiki"])


class Media(unittest.TestCase):
    def test_the_hand_written_cards_repositories_too_without_the_topic(self):
        repos = [repo("ttymap-cars"), repo("ttymap-wiki", topics=()), repo("ttymap-hello", topics=()),
                 repo("ttymap-quake", topics=(), private=True)]
        shown = {"ttymap-wiki", "ttymap-quake"}
        self.assertEqual([r["name"] for r in org.with_media(repos, shown)], ["ttymap-cars", "ttymap-wiki"])

    def test_the_hand_written_cards_repositories_are_read_from_the_page(self):
        with open(f"{SITE}/plugins.html", encoding="utf-8") as f:
            shown = org.shown(f.read())
        self.assertTrue({"ttymap-wiki", "ttymap-geohash", "ttymap-geo-quiz", "ttymap-terminator"} <= shown)


class Page(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, tmp)
        self.site, self.org = f"{tmp}/site", f"{tmp}/org"
        os.makedirs(f"{self.site}/img")
        os.makedirs(self.org)
        shutil.copy(f"{SITE}/plugins.html", self.site)

    def build(self, plugins):
        with open(f"{self.org}/org.json", "w") as f:
            json.dump(plugins, f)
        org.page(self.org, self.site)
        with open(f"{self.site}/plugins.html", encoding="utf-8") as f:
            return f.read()

    def section(self, page):
        return page[page.index('<section class="plugins" aria-labelledby="add">'):page.index('<section class="code">')]

    def test_a_card_for_each_with_its_line_and_link(self):
        page = self.build([{"repo": "ttymap-cars", "description": "Cars to drive"}])
        s = self.section(page)
        self.assertIn("<h2 id=\"add\">To add yourself</h2>", s)
        self.assertIn("<h3><code>cars</code></h3><p>Cars to drive</p>", s)
        self.assertIn('<pre><code>{ "ttymap/ttymap-cars" },</code></pre>', s)
        self.assertIn('<a href="https://github.com/ttymap/ttymap-cars">ttymap/ttymap-cars</a>', s)
        self.assertNotIn(org.MARK, page)

    def test_what_github_says_is_escaped(self):
        s = self.section(self.build([{"repo": "ttymap-x", "description": '<script>alert("&")</script>'}]))
        self.assertIn("&lt;script&gt;alert(&quot;&amp;&quot;)&lt;/script&gt;", s)
        self.assertNotIn("<script>alert", s)

    def test_a_hand_written_one_is_not_repeated(self):
        page = self.build([{"repo": "ttymap-wiki", "description": "Wiki"}, {"repo": "ttymap-cars", "description": "Cars"}])
        self.assertNotIn("ttymap-wiki", self.section(page))
        self.assertEqual(page.count('href="https://github.com/ttymap/ttymap-wiki"'), 1)

    def test_without_a_picture_no_figure(self):
        s = self.section(self.build([{"repo": "ttymap-cars", "description": "Cars"}]))
        self.assertNotIn("<img", s)
        self.assertNotIn("<figure", s)

    def test_the_picture_is_made_small(self):
        Image.new("RGB", (2560, 1430)).save(f"{self.org}/ttymap-cars.png")
        s = self.section(self.build([{"repo": "ttymap-cars", "description": "Cars"}]))
        self.assertIn('<img src="img/org-ttymap-cars.png" width="1280" height="715"', s)
        self.assertEqual(Image.open(f"{self.site}/img/org-ttymap-cars.png").size, (1280, 715))
        self.assertEqual(Image.open(f"{self.site}/img/org-ttymap-cars.png").mode, "P")

    def test_a_film_plays_with_the_picture_as_its_still(self):
        Image.new("RGB", (1280, 720)).save(f"{self.org}/ttymap-cars.png")
        Image.new("RGB", (1280, 720)).save(f"{self.org}/ttymap-cars.jpg")
        for f in ["ttymap-cars.mp4", "ttymap-cars-small.mp4"]:
            open(f"{self.org}/{f}", "wb").close()
        s = self.section(self.build([{"repo": "ttymap-cars", "description": "Cars"}]))
        self.assertIn('<figure class="film" data-film="img/org-ttymap-cars" data-label="the cars film">'
                      '<img class="still" src="img/org-ttymap-cars.png"', s)
        self.assertIn('<button class="pause" hidden>Pause</button></figure>', s)
        for f in ["org-ttymap-cars.mp4", "org-ttymap-cars-small.mp4"]:
            self.assertTrue(os.path.exists(f"{self.site}/img/{f}"))

    def test_a_film_without_a_picture_shows_its_first_frame(self):
        Image.new("RGB", (1280, 720)).save(f"{self.org}/ttymap-cars.jpg")
        for f in ["ttymap-cars.mp4", "ttymap-cars-small.mp4"]:
            open(f"{self.org}/{f}", "wb").close()
        s = self.section(self.build([{"repo": "ttymap-cars", "description": "Cars"}]))
        self.assertIn('<img class="still" src="img/org-ttymap-cars.jpg"', s)

    def film(self, repo):
        for f in [f"{repo}.mp4", f"{repo}-small.mp4"]:
            open(f"{self.org}/{f}", "wb").close()
        Image.new("RGB", (1280, 720)).save(f"{self.org}/{repo}.jpg")

    def card(self, page, name):
        start = page.index(f'<article id="{name}">')
        return page[start:page.index("</article>", start)]

    def test_a_hand_written_card_plays_its_plugins_film_over_its_own_picture(self):
        self.film("ttymap-wiki")
        before = self.card(open(f"{SITE}/plugins.html", encoding="utf-8").read(), "wiki")
        img = before[before.index("<img "):before.index(">", before.index("<img ")) + 1]
        c = self.card(self.build([]), "wiki")
        self.assertTrue(c.startswith('<article id="wiki"><figure class="film" data-film="img/org-ttymap-wiki" '
                                     'data-label="the wiki film">' + img.replace("<img ", '<img class="still" ', 1)
                                     + '<button class="pause" hidden>Pause</button></figure>'), c)
        for f in ["org-ttymap-wiki.mp4", "org-ttymap-wiki-small.mp4"]:
            self.assertTrue(os.path.exists(f"{self.site}/img/{f}"))

    def test_a_hand_written_card_without_a_film_keeps_its_picture(self):
        before = open(f"{SITE}/plugins.html", encoding="utf-8").read()
        page = self.build([])
        self.assertEqual(self.card(page, "geohash"), self.card(before, "geohash"))
        self.assertNotIn("org-ttymap-geohash", page)

    def test_every_hand_written_card_of_the_organization_takes_its_film_the_same_way(self):
        before = open(f"{SITE}/plugins.html", encoding="utf-8").read()
        for repo in org.shown(before):
            self.film(repo)
        page = self.build([])
        for repo in org.shown(before):
            self.assertEqual(page.count(f'data-film="img/org-{repo}"'), 1, repo)

    def test_none_left_no_section(self):
        page = self.build([{"repo": "ttymap-wiki", "description": "Wiki"}])
        self.assertNotIn('aria-labelledby="add"', page)
        self.assertNotIn(org.MARK, page)


if __name__ == "__main__":
    unittest.main()
