const cmd = document.getElementById('cmd'), copy = document.getElementById('copy');
const tabs = document.querySelectorAll('.tabs a[data-c]');
tabs.forEach(t => t.addEventListener('click', e => {
  e.preventDefault();
  tabs.forEach(x => x.setAttribute('aria-current', x === t));
  cmd.textContent = t.dataset.c;
  copy.textContent = 'Copy';
}));
if (navigator.clipboard) {
  copy.hidden = false;
  copy.addEventListener('click', () => navigator.clipboard.writeText(cmd.textContent).then(() => { copy.textContent = 'Copied'; }));
}

// The film plays only where it was built in, and not for reduced motion or a saved-data line.
const view = document.querySelector('.view'), still = document.getElementById('still'), pause = document.getElementById('pause');
const film = view.dataset.film;
if (film && !matchMedia('(prefers-reduced-motion: reduce)').matches && !(navigator.connection && navigator.connection.saveData)) {
  const v = document.createElement('video');
  Object.assign(v, { muted: true, loop: true, playsInline: true, poster: still.src });
  v.setAttribute('aria-label', still.alt);
  v.src = film + (matchMedia('(max-width: 800px)').matches ? '-small' : '') + '.mp4';
  v.addEventListener('error', () => v.replaceWith(still));
  v.addEventListener('playing', () => { pause.hidden = false; });
  const sync = () => { pause.textContent = v.paused ? 'Play' : 'Pause'; };
  v.addEventListener('play', sync);
  v.addEventListener('pause', sync);
  pause.addEventListener('click', () => (v.paused ? v.play() : v.pause()));
  still.replaceWith(v);
  v.play().catch(() => {});
}
