// The book's title leads back to the front page, one level above the book.
(() => {
  const title = document.querySelector('h1.menu-title');
  if (!title) return;
  const home = document.createElement('a');
  home.href = path_to_root + '../';
  home.textContent = title.textContent;
  home.title = 'ttymap home';
  title.replaceChildren(home);
})();
