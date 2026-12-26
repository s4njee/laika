//! The standalone album document. The canvas and this document use the same grid and page metrics.

use std::{collections::HashMap, fmt::Write};

use base64::{Engine, engine::general_purpose::STANDARD};

use super::{
    Album, Cell, Fit, PageText,
    layout::{self, Breakpoint, Flow, Grid, Item, Layout, Length, Span},
    page::STUDIO,
    story::{Kind, Part},
    theme::{HOVER_SCALE, Pairing, Theme, light_page},
};
use crate::imaging::encode::Format;

pub(super) const SIGNATURE: &str = "<!doctype html>\n<!-- Exported by Laika Album -->\n";
pub(super) const FILE_RECORD: &str = "<!-- Laika image: ";

const REGULAR: &[u8] = include_bytes!("../../assets/fonts/web/LaikaAlbumSans-Regular.woff2");
const SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/web/LaikaAlbumSans-SemiBold.woff2");
const LIGHT: &[u8] = include_bytes!("../../assets/fonts/web/LaikaAlbumSans-Light.woff2");
const MONO: &[u8] = include_bytes!("../../assets/fonts/web/LaikaAlbumMono-Regular.woff2");
const MONO_LICENSE: &str = include_str!("../../assets/fonts/LICENSE-IBMPlexMono.txt");
const LICENSE: &str = include_str!("../../assets/fonts/LICENSE-IBMPlexSans.txt");
const VIEWER_SCRIPT: &str = include_str!("../../assets/album/lightbox.js");
const WEB_BREAKPOINTS: [(Breakpoint, u32); 3] = [
    (Breakpoint::Phone, 0),
    (Breakpoint::Tablet, 600),
    (Breakpoint::Desktop, 1024),
];

const STYLE: &str = r#"
* { box-sizing: border-box; }
html { background: var(--surround); color: var(--ink); color-scheme: var(--scheme); }
body { margin: 0; font: var(--body-size)/var(--body-line) var(--font); }
.page { background: var(--background); width: 100%; max-width: var(--page-width); margin: auto; padding: var(--padding); }
.content { container-type: inline-size; }
header { display: grid; gap: var(--spacing); margin-bottom: var(--spacing); }
header :is(h1, p) { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; }
header nav { display: flex; flex-wrap: wrap; align-items: baseline; justify-content: space-between; gap: var(--spacing); }
header nav, .meta { color: var(--secondary-ink); }
header nav > * { min-width: 0; max-width: 100%; overflow-wrap: anywhere; }
header nav a { color: inherit; }
header nav .back { margin-inline-start: auto; }
.eyebrow { color: var(--accent); }
h1 { font-size: var(--title-size); line-height: var(--title-line); font-weight: var(--title-weight); }
main, .album-gallery { display: grid; gap: var(--gutter); grid-template-columns: repeat(var(--columns), minmax(0, 1fr)); grid-auto-rows: var(--row-height); }
main.ratio-layout, .album-gallery.ratio-layout { display: block; position: relative; }
.filmstrip .album-track { height: var(--track-height); position: relative; }
.ratio-layout figure { position: absolute; }
.ratio-layout figure.has-caption { grid-template-rows: minmax(0, 1fr) var(--caption-space); }
.square-grid figure { grid-template-rows: minmax(0, 1fr) var(--caption-band); }
.album-story, .album-story > section { display: flex; flex-direction: column; gap: var(--spacing); }
.album-story :is(h2, h3, p) { margin: 0; white-space: pre-wrap; overflow-wrap: anywhere; }
.album-story h2 { font-size: 26px; line-height: 34px; font-weight: var(--title-weight); }
.album-story .story-heading { font-size: 20px; line-height: 28px; font-weight: var(--title-weight); }
.album-contents { margin-bottom: var(--spacing); overflow-wrap: anywhere; }
.album-contents ol { margin: 4px 0 0; padding-inline-start: 1.5em; }
.album-contents a { color: var(--accent); }
figure {
    display: grid;
    grid-template-rows: minmax(0, 1fr);
    min-width: 0;
    min-height: 0;
    margin: 0;
}
figure.has-caption { grid-template-rows: minmax(0, 1fr) min(50%, var(--caption-space)); }
.photo { display: block; min-width: 0; min-height: 0; background: var(--letterbox); border-radius: var(--radius); }
picture, .photo img { display: block; width: 100%; height: 100%; }
.photo { overflow: hidden; }
.photo img { border-radius: var(--radius); }
@media (hover: hover) {
    [data-hover-zoom] .photo:hover img { transform: scale(var(--hover-scale)); border-radius: 0; }
}
figcaption {
    overflow: hidden;
    min-width: 0;
    padding-top: var(--caption-gap);
    color: var(--secondary-ink);
    font-family: var(--caption-font);
    font-size: var(--caption-size);
    line-height: var(--caption-line);
}
figcaption:empty { display: none; }
figcaption span {
    display: -webkit-box;
    -webkit-line-clamp: var(--caption-lines);
    -webkit-box-orient: vertical;
    overflow: hidden;
    overflow-wrap: anywhere;
    white-space: pre-wrap;
}
:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
.photo:focus-visible { position: relative; outline-offset: -4px; }
.photo:focus-visible::after {
    content: "";
    position: absolute;
    inset: 4px;
    border: 2px solid white;
    border-radius: inherit;
    box-shadow: 0 0 0 2px black;
    pointer-events: none;
}
"#;

const VIEWER_STYLE: &str = r#"
.album-viewer {
    width: min(calc(100% - 2rem), 1360px);
    max-width: none;
    max-height: calc(100% - 2rem);
    padding: var(--spacing);
    overflow: auto;
    border: 1px solid var(--secondary-ink);
    border-radius: var(--radius);
    background: var(--background);
    color: var(--ink);
}
.album-viewer::backdrop { background: rgb(0 0 0 / 80%); }
.viewer-controls, .viewer-navigation { display: flex; flex-wrap: wrap; align-items: center; gap: .5rem; }
.viewer-controls { justify-content: space-between; margin-bottom: var(--spacing); }
.viewer-navigation[hidden] { display: none; }
.viewer-close { margin-inline-start: auto; }
.viewer-controls button {
    min-height: 44px;
    padding: .25rem .6rem;
    border: 1px solid var(--secondary-ink);
    border-radius: var(--radius);
    background: var(--background);
    color: inherit;
    font: inherit;
    cursor: pointer;
}
.viewer-photo { touch-action: pan-y pinch-zoom; }
.viewer-photo img {
    display: block;
    max-width: 100%;
    max-height: 72vh;
    max-height: 72dvh;
    margin: auto;
    object-fit: contain;
}
.viewer-photo p { margin: var(--spacing) 0 0; white-space: pre-wrap; overflow-wrap: anywhere; }
.viewer-photo p:empty { display: none; }
"#;

const VIEWER: &str = r#"
<dialog id="full-size" class="album-viewer" aria-label="Full-size photo">
<form class="viewer-controls" method="dialog">
<div class="viewer-navigation">
<button type="button" class="viewer-previous">Previous</button>
<span role="status"></span>
<button type="button" class="viewer-next">Next</button>
</div>
<button class="viewer-close" autofocus>Close</button>
</form>
<div class="viewer-photo"><img alt=""><p></p></div>
</dialog>
"#;

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct ImageFile {
    pub file: String,
    pub width: u32,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct ImageSource {
    pub format: Format,
    pub primary: ImageFile,
    /// Smaller images in ascending pixel width, without duplicates.
    pub smaller: Vec<ImageFile>,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct FullImage {
    pub file: String,
    pub download: bool,
}

pub(super) struct Figure<'a> {
    pub cell: &'a Cell,
    pub caption: &'a str,
    pub aspect: f32,
    pub span: Span,
    pub sources: &'a [ImageSource],
    pub dimensions: (u32, u32),
    pub social_jpeg: Option<&'a str>,
    pub full_image: Option<&'a FullImage>,
}

pub(super) fn document(
    page: &PageText,
    album: &Album,
    lang: &str,
    figures: &[Figure<'_>],
    files: &[String],
    embed_fonts: bool,
    embedded: Option<&HashMap<String, String>>,
) -> String {
    let has_viewer = figures
        .iter()
        .any(|figure| figure.full_image.is_some_and(|image| !image.download));
    let mut out = String::with_capacity(140_000 + figures.len() * 850);
    out.push_str(SIGNATURE);
    writeln!(out, "<html lang=\"{}\"><head>", escape(lang)).unwrap();
    out.push_str("<meta charset=\"utf-8\">\n");
    for file in files {
        writeln!(out, "{FILE_RECORD}{} -->", file_url(file)).unwrap();
    }
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str("<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src 'self' file: data:; font-src data:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'\">\n<link rel=\"icon\" href=\"data:,\">\n");
    if embedded.is_none() {
        open_graph(&mut out, page, figures.first());
    }
    writeln!(out, "<title>{}</title>\n<style>", escape(&page.title)).unwrap();
    if embed_fonts {
        writeln!(out, "/*\n{LICENSE}\n*/").unwrap();
        font_face(&mut out, "Laika Album Sans", 400, REGULAR);
        if album.theme.pairing == Pairing::Light {
            font_face(&mut out, "Laika Album Sans", 300, LIGHT);
        } else {
            font_face(&mut out, "Laika Album Sans", 600, SEMIBOLD);
        }
        if album.theme.pairing == Pairing::Mono {
            writeln!(out, "/*\n{MONO_LICENSE}\n*/").unwrap();
            font_face(&mut out, "Laika Album Mono", 400, MONO);
        }
    }
    theme(&mut out, album.grid, album.theme, embed_fonts);
    out.push_str(STYLE);
    if has_viewer {
        out.push_str(VIEWER_STYLE);
    }
    let flow = album.layout_template().flow();
    let items: Vec<_> = figures.iter().map(|figure| {
        Item::new(figure.cell.photo, figure.span, figure.aspect,
            album.theme.show_captions && !figure.caption.trim().is_empty())
    }).collect();
    let parts = album.story_parts(&items);
    let story = parts.iter().any(|part| matches!(part, Part::Text(_)));
    let inputs = WEB_BREAKPOINTS.map(|(bp, _)| album.layout_inputs(bp, &items));
    let galleries: Vec<_> = parts.iter().filter_map(|part| {
        let Part::Photos(range) = part else { return None };
        let layouts = std::array::from_fn(|i| {
            let (grid, columns, items) = &inputs[i];
            layout::arrange_columns(*grid, *columns, &items[range.clone()], WEB_BREAKPOINTS[i].0, flow)
        });
        let scope = if story { format!("#gallery-{}", range.start + 1) } else { "main".to_owned() };
        let eager = grid_rules(&mut out, &layouts, &scope, range.start);
        Some((layouts, eager))
    }).collect();
    out.push_str("</style>\n</head><body><div class=\"page\"><div class=\"content\">\n");
    header(&mut out, page);
    if story {
        contents(&mut out, &parts);
        out.push_str("<main class=\"album-story\">\n");
    }
    let classes = match flow {
        Flow::Grid => "",
        Flow::Square => "square-grid",
        Flow::Masonry => "ratio-layout",
        Flow::Filmstrip => "ratio-layout filmstrip",
    };
    let tab = if flow == Flow::Filmstrip { " tabindex=\"0\"" } else { "" };
    let hover = if album.theme.hover_zoom { " data-hover-zoom" } else { "" };
    let mut galleries = galleries.into_iter();
    let mut in_section = false;
    for part in parts {
        let range = match part {
            Part::Photos(range) => range,
            Part::Text(block) => {
                let text = escape(block.text.trim());
                match block.kind {
                    Kind::Section => {
                        if in_section { out.push_str("</section>\n"); }
                        let id = block.id;
                        writeln!(out, "<section id=\"section-{id}\" aria-labelledby=\"section-title-{id}\"><h2 id=\"section-title-{id}\">{text}</h2>").unwrap();
                        in_section = true;
                    }
                    Kind::Heading => {
                        let tag = if in_section { "h3" } else { "h2" };
                        writeln!(out, "<{tag} class=\"story-heading\">{text}</{tag}>").unwrap();
                    }
                    Kind::Paragraph => writeln!(out, "<p>{text}</p>").unwrap(),
                }
                continue;
            }
        };
        let (layouts, eager) = galleries.next().expect("photo run");
        if story {
            writeln!(out, "<div id=\"gallery-{}\" class=\"album-gallery {classes}\"{tab}{hover}>", range.start + 1).unwrap();
        } else {
            let class = if classes.is_empty() { String::new() } else { format!(" class=\"{classes}\"") };
            writeln!(out, "<main aria-label=\"Photos\"{class}{tab}{hover}>").unwrap();
        }
        if flow == Flow::Filmstrip {
            out.push_str("<div class=\"album-track\">\n");
        }
        for (index, figure) in figures[range.clone()].iter().enumerate() {
            let sizes = image_sizes(&layouts, index);
            photo(&mut out, range.start + index + 1, figure,
                if story { range.start == 0 && index == 0 } else { eager[index] }, &sizes,
                album.theme.show_captions, embedded);
        }
        if flow == Flow::Filmstrip {
            out.push_str("</div>\n");
        }
        if story {
            out.push_str("</div>\n");
        }
    }
    if in_section { out.push_str("</section>\n"); }
    out.push_str("</main>\n</div></div>\n");
    if has_viewer {
        out.push_str(VIEWER);
        writeln!(out, "<script>\n{VIEWER_SCRIPT}</script>").unwrap();
    }
    out.push_str("</body></html>\n");
    out
}

fn contents(out: &mut String, parts: &[Part<'_>]) {
    let sections: Vec<_> = parts.iter().filter_map(|part| match part {
        Part::Text(block) if block.kind == Kind::Section => Some(block),
        _ => None,
    }).collect();
    if sections.is_empty() {
        return;
    }
    out.push_str("<nav class=\"album-contents\" aria-label=\"Contents\"><strong>Contents</strong><ol>\n");
    for block in sections {
        writeln!(out, "<li><a href=\"#section-{}\">{}</a></li>", block.id, escape(block.text.trim())).unwrap();
    }
    out.push_str("</ol></nav>\n");
}

pub(super) fn published_url(raw: &str) -> Option<url::Url> {
    let mut url = url::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none()
        || !url.username().is_empty() || url.password().is_some()
    {
        return None;
    }
    url.set_fragment(None);
    // A bare folder slug is a common spelling for the hosted index page.
    let last = url.path_segments()?.next_back()?;
    if !last.is_empty() && !last.contains('.') {
        url.path_segments_mut().ok()?.push("");
    }
    Some(url)
}

fn open_graph(out: &mut String, page: &PageText, first: Option<&Figure<'_>>) {
    let Some(url) = published_url(&page.published_url) else { return };
    let Some(first) = first else { return };
    let source = first.sources.last().expect("at least one format");
    let file = first.social_jpeg.unwrap_or(&source.primary.file);
    let Ok(image) = url.join(&format!("images/{}", file_url(file))) else { return };
    let description = [page.lede.as_str(), &page.meta, &page.title].into_iter()
        .find(|value| !value.trim().is_empty()).unwrap_or_default();
    for (name, value) in [
        ("title", page.title.as_str()), ("type", "website"), ("url", url.as_str()),
        ("description", description), ("image", image.as_str()),
    ] {
        writeln!(out, "<meta property=\"og:{name}\" content=\"{}\">", escape(value.trim())).unwrap();
    }
    if !first.cell.decorative && !first.cell.alt.trim().is_empty() {
        writeln!(out, "<meta property=\"og:image:alt\" content=\"{}\">", escape(first.cell.alt.trim())).unwrap();
    }
}

fn font_face(out: &mut String, family: &str, weight: u16, data: &[u8]) {
    writeln!(out, "@font-face {{font-family:\"{family}\";font-weight:{weight};font-display:block;src:url(data:font/woff2;base64,{}) format(\"woff2\");}}", STANDARD.encode(data)).unwrap();
}

fn theme(out: &mut String, grid: Grid, theme: Theme, embed_fonts: bool) {
    let t = theme.page();
    writeln!(out, ":root {{").unwrap();
    let font = if embed_fonts {
        "\"Laika Album Sans\", system-ui, sans-serif"
    } else {
        "\"IBM Plex Sans\", system-ui, sans-serif"
    };
    let caption_font = match (theme.pairing, embed_fonts) {
        (Pairing::Mono, true) => "\"Laika Album Mono\", ui-monospace, monospace",
        (Pairing::Mono, false) => "\"IBM Plex Mono\", ui-monospace, monospace",
        _ => font,
    };
    let weight = if theme.pairing == Pairing::Light {
        300
    } else {
        600
    };
    let scheme = if light_page(t.background) {
        "light"
    } else {
        "dark"
    };
    let zoom = if t.hover_zoom { HOVER_SCALE } else { 1.0 };
    writeln!(out, "  --font: {font}; --caption-font: {caption_font}; --title-weight: {weight}; --scheme: {scheme}; --hover-scale: {zoom};").unwrap();
    writeln!(out, "  --background: #{:06x}; --surround: #{:06x}; --ink: #{:06x}; --secondary-ink: #{:06x};\n  --letterbox: #{:06x}; --accent: #{:06x};",
        t.background, t.surround, t.ink, t.secondary_ink, t.letterbox, t.accent).unwrap();
    writeln!(
        out,
        "  --padding: {}px; --spacing: {}px; --radius: {}px; --gutter: {}px; --page-width: {}px;",
        t.padding,
        t.spacing,
        t.radius,
        grid.clamped().gutter,
        Breakpoint::Desktop.preview_width()
    )
    .unwrap();
    writeln!(
        out,
        "  --title-size: {}px; --title-line: {}px; --body-size: {}px; --body-line: {}px;",
        t.title_size, t.title_line, t.body_size, t.body_line
    )
    .unwrap();
    writeln!(out, "  --caption-size: {}px; --caption-line: {}px; --caption-lines: {}; --caption-gap: {}px; --caption-space: {}px;\n}}",
        t.caption_size, t.caption_line, t.caption_lines, t.caption_gap, t.caption_space(f32::MAX, true)).unwrap();
}

fn grid_rules(out: &mut String, layouts: &[Layout; WEB_BREAKPOINTS.len()], scope: &str, start: usize) -> Vec<bool> {
    let mut eager = vec![false; layouts[0].placed.len()];
    for ((breakpoint, min_width), layout) in WEB_BREAKPOINTS.into_iter().zip(layouts) {
        if min_width > 0 {
            writeln!(out, "@media (min-width: {min_width}px) {{").unwrap();
        }
        if layout.flow.scrolls_sideways(breakpoint) {
            writeln!(out, "  {scope}.filmstrip {{ overflow-x: auto; overflow-y: hidden; }}").unwrap();
        }
        if matches!(layout.flow, Flow::Masonry | Flow::Filmstrip) {
            let property = if layout.flow == Flow::Filmstrip {
                "--track-height"
            } else {
                "height"
            };
            writeln!(
                out,
                "  {scope} {{ {property}: {}; }}",
                css_length(layout.flow_height, "cqw")
            )
            .unwrap();
        } else {
            let columns = u32::from(layout.columns);
            let column_ratio = layout.grid.row_ratio / columns as f32;
            let inset =
                layout.caption_band - layout.grid.gutter * (columns - 1) as f32 * column_ratio;
            writeln!(
                out,
                "  {scope} {{ --columns: {columns}; --row-height: {}; --caption-band: {}px; }}",
                css_length(
                    Length {
                        fraction: f64::from(column_ratio),
                        pixels: f64::from(inset)
                    },
                    "cqw"
                ),
                layout.caption_band,
            )
            .unwrap();
        }
        writeln!(out, "  {scope} {{ --gutter: {}px; }}", layout.grid.gutter).unwrap();
        for (index, placed) in layout.placed.iter().enumerate() {
            if let Some(frame) = placed.frame {
                writeln!(
                    out,
                    "  #photo-{} {{ left: {}; top: {}; width: {}; height: {}; }}",
                    start + index + 1,
                    css_length(frame.x, "cqw"),
                    css_length(frame.y, "cqw"),
                    css_length(frame.width, "cqw"),
                    css_length(frame.height, "cqw")
                )
                .unwrap();
            } else {
                writeln!(
                    out,
                    "  #photo-{} {{ grid-column: {} / span {}; grid-row: {} / span {}; }}",
                    start + index + 1,
                    placed.column + 1,
                    placed.columns,
                    placed.row + 1,
                    placed.rows
                )
                .unwrap();
            }
            let content_width = STUDIO.content_width(breakpoint);
            let frame = layout.rect(placed, content_width);
            eager[index] |= frame.y < 720.0 && frame.x < content_width;
        }
        if min_width > 0 {
            out.push_str("}\n");
        }
    }
    eager
}

fn image_sizes(layouts: &[Layout; WEB_BREAKPOINTS.len()], index: usize) -> String {
    let desktop = &layouts[layouts.len() - 1];
    let max_page = Breakpoint::Desktop.preview_width();
    let max_slot = desktop
        .rect(
            &desktop.placed[index],
            STUDIO.content_width(Breakpoint::Desktop),
        )
        .width;
    let mut sizes = format!("(min-width: {max_page}px) {max_slot:.3}px, ");
    // Source-size conditions are first-match, in the reverse order of CSS overrides.
    for ((_, min_width), layout) in WEB_BREAKPOINTS.into_iter().zip(layouts).rev() {
        if min_width > 0 {
            write!(sizes, "(min-width: {min_width}px) ").unwrap();
        }
        let mut width = layout.width_rule(&layout.placed[index]);
        width.pixels -= 2.0 * f64::from(STUDIO.padding) * width.fraction;
        sizes.push_str(&css_length(width, "vw"));
        if min_width > 0 {
            sizes.push_str(", ");
        }
    }
    sizes
}

fn css_length(length: Length, unit: &str) -> String {
    let sign = if length.pixels.is_sign_negative() {
        '-'
    } else {
        '+'
    };
    format!(
        "calc({:.6}{unit} {sign} {:.3}px)",
        100.0 * length.fraction,
        length.pixels.abs()
    )
}

fn header(out: &mut String, page: &PageText) {
    out.push_str("<header>\n");
    if !page.site_name.is_empty() || !page.back_label.is_empty() {
        out.push_str("<nav aria-label=\"Album links\">");
        if !page.site_name.is_empty() {
            write!(out, "<span>{}</span>", escape(&page.site_name)).unwrap();
        }
        if !page.back_label.is_empty() {
            let url = page.back_url.trim();
            let label = escape(&page.back_label);
            if (url.starts_with("https://") || url.starts_with("http://"))
                && !url.chars().any(char::is_control)
            {
                write!(
                    out,
                    "<a class=\"back\" href=\"{}\">{label}</a>",
                    escape(url)
                )
                .unwrap();
            } else {
                write!(out, "<span class=\"back\">{label}</span>").unwrap();
            }
        }
        out.push_str("</nav>\n");
    }
    if !page.eyebrow.trim().is_empty() {
        writeln!(out, "<p class=\"eyebrow\">{}</p>", escape(&page.eyebrow)).unwrap();
    }
    writeln!(out, "<h1>{}</h1>", escape(&page.title)).unwrap();
    if !page.lede.trim().is_empty() {
        writeln!(out, "<p>{}</p>", escape(&page.lede)).unwrap();
    }
    if !page.meta.trim().is_empty() {
        writeln!(out, "<p class=\"meta\">{}</p>", escape(&page.meta)).unwrap();
    }
    out.push_str("</header>\n");
}

fn photo(
    out: &mut String,
    number: usize,
    figure: &Figure<'_>,
    eager: bool,
    sizes: &str,
    show_caption: bool,
    embedded: Option<&HashMap<String, String>>,
) {
    let caption = if show_caption {
        figure.caption.trim()
    } else {
        ""
    };
    let class = if caption.is_empty() {
        ""
    } else {
        " class=\"has-caption\""
    };
    writeln!(out, "<figure id=\"photo-{number}\"{class}>").unwrap();
    let (w, h) = figure.dimensions;
    let description = figure.cell.alt.trim();
    let alt = if figure.cell.decorative {
        String::new()
    } else if description.is_empty() {
        format!("Photo {number}")
    } else {
        escape(description)
    };
    let (fit, x, y) = match figure.cell.fit {
        Fit::Fit => ("contain", 50.0, 50.0),
        Fit::Fill => (
            "cover",
            percent(figure.cell.focal.0),
            percent(figure.cell.focal.1),
        ),
    };
    let (fallback, others) = figure.sources.split_last().expect("at least one album format");
    let filename = &fallback.primary.file;
    if let Some(link) = figure.full_image {
        let (verb, attributes, url) = if let Some(assets) = embedded {
            if link.file == *filename {
                ("Open", " data-lightbox=\"gallery\"".to_owned(), format!("#photo-{number}"))
            } else {
                let download = format!(" download=\"{}\"", escape(&link.file));
                let viewer = if link.download { "" } else { " data-lightbox=\"full\"" };
                let verb = if link.download { "Download" } else { "Open" };
                (verb, format!("{download}{viewer}"), assets[&link.file].clone())
            }
        } else {
            let (verb, download) = if link.download { ("Download", " download") } else { ("Open", "") };
            (verb, download.to_owned(), format!("images/{}", file_url(&link.file)))
        };
        let description = if figure.cell.decorative || description.is_empty() {
            String::new()
        } else {
            format!(": {alt}")
        };
        write!(out, "<a class=\"photo\" href=\"{url}\" aria-label=\"{verb} photo {number} full size{description}\"{attributes}>").unwrap();
    } else {
        out.push_str("<div class=\"photo\">");
    }
    let load = if eager { "eager" } else { "lazy" };
    out.push_str("<picture>");
    if let Some(assets) = embedded {
        write!(out, "<img src=\"{}\"", assets[filename]).unwrap();
    } else {
        for source in others {
            write!(out, "<source type=\"image/{}\"", source.format.extension()).unwrap();
            candidates(out, source, sizes);
            out.push('>');
        }
        write!(out, "<img src=\"images/{}\"", file_url(filename)).unwrap();
        candidates(out, fallback, sizes);
    }
    writeln!(out, " width=\"{w}\" height=\"{h}\" alt=\"{}\" loading=\"{load}\" style=\"object-fit:{fit};object-position:{x:.3}% {y:.3}%\"></picture>{}",
        alt, if figure.full_image.is_some() { "</a>" } else { "</div>" }).unwrap();
    if caption.is_empty() {
        out.push_str("<figcaption></figcaption>\n");
    } else {
        writeln!(
            out,
            "<figcaption><span>{}</span></figcaption>",
            escape(caption)
        )
        .unwrap();
    }
    out.push_str("</figure>\n");
}

fn candidates(out: &mut String, source: &ImageSource, sizes: &str) {
    out.push_str(" srcset=\"");
    for file in &source.smaller {
        write!(out, "images/{} {}w, ", file_url(&file.file), file.width).unwrap();
    }
    write!(
        out,
        "images/{} {}w\" sizes=\"{sizes}\"",
        file_url(&source.primary.file),
        source.primary.width,
    )
    .unwrap();
}

/// Each album asset is one URL path segment.
pub(super) fn file_url(file: &str) -> String {
    let mut url = String::with_capacity(file.len());
    for byte in file.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            url.push(char::from(byte));
        } else {
            write!(url, "%{byte:02X}").unwrap();
        }
    }
    url
}

fn percent(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0) * 100.0
    } else {
        50.0
    }
}

fn escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        escaped.push_str(match ch {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#39;",
            '\0' => "\u{fffd}",
            _ => {
                escaped.push(ch);
                continue;
            }
        });
    }
    escaped
}
