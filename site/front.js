const cmd = document.getElementById('cmd'), copy = document.getElementById('copy');
const tabs = document.querySelectorAll('.tabs a[data-c]');
tabs.forEach(t => t.addEventListener('click', e => {
  e.preventDefault();
  tabs.forEach(x => x.setAttribute('aria-current', x === t));
  cmd.textContent = t.dataset.c;
  copy.textContent = 'Copy';
}));
if (copy && navigator.clipboard) {
  copy.hidden = false;
  copy.addEventListener('click', () => navigator.clipboard.writeText(cmd.textContent).then(() => { copy.textContent = 'Copied'; }));
}

// A film plays only where the build put it in, and not for reduced motion or a saved-data line.
// The one at the top starts at once; the others are fetched only when they come near the screen,
// and each plays while it is in view unless its button paused it.
const films = [...document.querySelectorAll('.film')].filter(f => f.dataset.film);
const quiet = matchMedia('(prefers-reduced-motion: reduce)').matches || (navigator.connection && navigator.connection.saveData);
const small = matchMedia('(max-width: 800px)').matches;
const start = f => {
  const still = f.querySelector('.still'), pause = f.querySelector('.pause');
  const v = document.createElement('video');
  Object.assign(v, { muted: true, loop: true, playsInline: true, poster: still.currentSrc || still.src, preload: 'auto' });
  v.setAttribute('aria-label', still.alt);
  v.width = still.width; v.height = still.height;
  v.src = f.dataset.film + (small ? '-small' : '') + '.mp4';
  v.addEventListener('error', () => { v.replaceWith(still); pause.hidden = true; });
  v.addEventListener('playing', () => { pause.hidden = false; });
  const sync = () => {
    pause.textContent = v.paused ? 'Play' : 'Pause';
    pause.setAttribute('aria-label', pause.textContent + ' ' + f.dataset.label);
  };
  v.addEventListener('play', sync);
  v.addEventListener('pause', sync);
  pause.addEventListener('click', () => { f.held = !v.paused; f.held ? v.pause() : v.play(); });
  still.replaceWith(v);
  f.video = v;
};
if (films.length && !quiet) {
  const seen = new IntersectionObserver(es => es.forEach(e => {
    const v = e.target.video;
    if (v && !e.target.held) e.isIntersecting ? v.play().catch(() => {}) : v.pause();
  }));
  const near = new IntersectionObserver(es => es.forEach(e => {
    if (!e.isIntersecting) return;
    near.unobserve(e.target);
    start(e.target);
    seen.observe(e.target);
  }), { rootMargin: '300px 0px' });
  films.forEach(f => {
    if (f.classList.contains('view')) { start(f); seen.observe(f); } else near.observe(f);
  });
}
