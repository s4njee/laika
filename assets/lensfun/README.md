# Lens profiles: the Lensfun database

These XML files are the lens and camera database of the [Lensfun](https://lensfun.github.io/)
project, copied unchanged from `data/db` of <https://github.com/lensfun/lensfun> at commit
`bbd4332a9ec566fd9aa548c9e0d8ced238c56261` (24 September 2026).

- **Licence:** Creative Commons Attribution-ShareAlike 3.0 (CC BY-SA 3.0). The text is in
  `LICENSE-CC-BY-SA-3.0.txt`; see also <https://creativecommons.org/licenses/by-sa/3.0/>.
- **Attribution:** the Lensfun project and its contributors. Each file names its calibrators
  in comments.
- **Changes:** none. If you change a file here, say so in this note; share-alike applies to
  the database, and changed copies must stay under the same licence.

Laika reads these files at run time to correct lens distortion, vignetting and lateral
chromatic aberration (`src/imaging/lensfun.rs`). The reading and the correction maths are
Laika's own code under its own licence; Lensfun's library (LGPL-3.0) is not used or
linked. `scripts/bundle.sh` copies this folder into the app as `Contents/Resources/lensfun`.

To update: replace the `.xml` files with a newer `data/db` and change the commit above.
