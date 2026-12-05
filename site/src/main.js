import { enter } from '@mk7s/holocss/runtime';
import {
  createAccordion,
  createTabs,
} from '@mk7s/holocss/components/controllers';
import { createTilt } from '@mk7s/holocss/3d';
import { createCodeCopy } from '@mk7s/holocss/page';

// Full-size captures, keyed by view name, for the "Open full size" link.
const fullSize = Object.fromEntries(
  Object.entries(
    import.meta.glob('./assets/screenshots/*-2880.webp', {
      eager: true,
      query: '?url',
      import: 'default',
    }),
  ).map(([path, url]) => [path.match(/([\w-]+)-2880\.webp$/)[1], url]),
);

// Entry motion: each group opens its [data-reveal] children once it scrolls into view.
// The hero capture waits for its image so the fold never reveals an empty frame.
async function reveal(group) {
  const image = group.querySelector('img[fetchpriority="high"]');
  if (image && !image.complete) {
    await Promise.race([
      image.decode().catch(() => {}),
      new Promise((resolve) => setTimeout(resolve, 1200)),
    ]);
  }
  for (const element of group.querySelectorAll('[data-reveal]')) enter(element);
}
const revealObserver = new IntersectionObserver(
  (entries) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue;
      revealObserver.unobserve(entry.target);
      reveal(entry.target);
    }
  },
  { rootMargin: '0px 0px -8% 0px', threshold: 0.08 },
);
// The hero opens on load, whether or not the capture is on the first screen yet.
for (const group of document.querySelectorAll('[data-reveal-group]')) {
  if (group.closest('.hero')) reveal(group);
  else revealObserver.observe(group);
}
window.laikaReady = true;

// The hero capture leans toward the pointer; its two magnified crops float above it.
const tilt = createTilt(document.getElementById('hero-tilt'), { max: 3.5 });

// Workspace views: the panels share one grid cell, so a change cross-fades in depth.
const shots = document.getElementById('shots');
const fullLink = document.getElementById('shot-full');
const tabs = createTabs(shots, { preserveLayout: true });
function syncFullLink() {
  fullLink.href = fullSize[document.getElementById(tabs.value).dataset.shot];
}
shots.addEventListener('hcss:change', syncFullLink);
syncFullLink();

// The film strip opens on its middle frame rather than at one end.
const flow = document.getElementById('frames-flow');
const middle = flow.children[Math.floor(flow.children.length / 2) - 1];
flow.scrollLeft = middle.offsetLeft - (flow.clientWidth - middle.clientWidth) / 2;

const faq = createAccordion(document.getElementById('faq'));
const copy = createCodeCopy(document.getElementById('run-command'));

window.addEventListener(
  'pagehide',
  (event) => {
    if (event.persisted) return;
    revealObserver.disconnect();
    shots.removeEventListener('hcss:change', syncFullLink);
    for (const controller of [tilt, tabs, faq, copy]) controller.destroy();
  },
  { once: true },
);
