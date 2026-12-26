# Laika product page

A product page and task guide built with [Vite](https://vite.dev) and
[HoloCSS](../../holocss) (`@mk7s/holocss`, a `file:` dependency on the sibling checkout).

```sh
pnpm install
pnpm dev       # http://localhost:5183
pnpm build     # writes dist/, with relative URLs so it can be served from /laika/
pnpm preview   # serves dist/ on http://localhost:5184
```

`node ../scripts/publish-site-mk7s.mjs` builds the page and replaces
`../mk7s/public/laika/` with `dist/`. Deploying is mk7s's own workflow.

The guide at `/laika/help/` uses the same Markdown topics as the in-app help. Edit the topic
files in [docs/help](../docs/help) and the index in [docs/user-guide.md](../docs/user-guide.md).

## What comes from HoloCSS

- The shell and components: top bar, buttons, tabs, accordion, cards, grid, key hints and the
  code block with its copy button.
- All motion. `src/style.css` only sets HoloCSS's hooks (`--hcss-duration`, `--hcss-distance`,
  `--hcss-angle`, `--hcss-depth`, `--hcss-perspective`); it has no keyframes or transitions of
  its own apart from link hover colour.
  - Hero: the copy staggers in (`hcss-stagger`, `hcss-fade`, `hcss-slide-up`), the capture
    stands up from a folded pose (`hcss-fold`), then leans toward the pointer (`hcss-tilt`,
    `createTilt`) with two magnified crops floating above it (`hcss-depth-layer`).
  - Workspace views: `createTabs` with the panels stacked in one grid cell, so a change
    cross-fades in depth (`hcss-depth`).
  - In detail: each crop tilts into place as it scrolls in (`hcss-scroll-tilt`).
  - The sample shoot: a scroll-snapping strip whose frames turn as they pass the centre
    (`hcss-cover-flow`).
  - Features and questions: staggered entry and `hcss-collapse` panels (`createAccordion`).
- Motion is off under reduced motion, and the page reads in full without JavaScript.

The palette, the Heros type and the capture frames are the product's own, in `src/style.css`.

## Screenshots

Everything under `src/assets/screenshots` is a capture of the running app, 2880 × 1866, saved
as WebP at full and half size. `src/assets/details` are crops of those captures and
`src/assets/strip` are tiles cut from the Gallery capture. Nothing is redrawn. These captures
predate the Laika rename and should be retaken on macOS before the public launch.

The photographs are the "brussels" album of an Apple Photos library: 73 Nikon NEF files from
21 July 2010. They were captured from a scratch copy of the catalog that held only that album,
so no other album names appear. The copy had ratings and flags on 30 frames (the Library views
show the "3 stars and up" filter, which leaves out the frames with people in them) and develop
edits on three.

To retake one:

1. Copy the catalog (`sqlite3 -readonly catalog "VACUUM INTO 'scratch/catalog'"`) and set the
   `ui` row of its `meta` table to the view you want (`module`, `view`, `selected`, `filter`).
2. `open -g -n --env LAIKA_CATALOG=scratch/catalog target/debug/Laika.app`
3. `screencapture -x -o -l <window id> shot.png`. The window has to be at least partly on
   screen and unobscured, or the app stops painting.
4. Convert to WebP at 2880 and 1440 wide under the same names.

## Credits

- TeX Gyre Heros, GUST Font License: `public/licenses/GUST-FONT-LICENSE.txt`.
- HoloCSS, MIT.
