# Make and publish a photo album

Use Album on macOS or Linux to turn selected photos into a web page you can open locally or upload to a static host.

## Start with a Library selection

1. Open Library and press G for Grid. Select a photo, then Shift-click for a range or Command-click on macOS or Ctrl-click on Linux for separate photos.
2. Choose Library → New Album from Selection…, enter a name, and confirm. The selected photos are placed on the page in Library order.
3. Choose Album in the workspace switcher, or press Command+3 on macOS or Ctrl+3 on Linux. Your new album opens in the Album workspace. If the workspace has no albums, New Album from Picks can also start an album from the catalog’s flagged photos.

## Arrange the page

In Layouts, choose Mixed spans for a grid you can resize, Square grid for equal squares, Editorial rows for alternating widths, or Single column for a vertical story. Contact sheet gives you compact tiles, Masonry pairs follows photo proportions, Hero + grid gives the first photo a full-width lead, and Filmstrip scrolls sideways on larger screens. Changing the built-in layout keeps the photo order and captions and resets Desktop photo spans.

In Desktop, drag photos from the filmstrip onto the page, drag placed photos to reorder them, and drag a corner handle to resize. Select a photo and press Delete or Backspace to return it to Unplaced. Use Tablet and Phone to check the responsive page. By default, Tablet uses up to two columns and Phone uses one. To edit either view, select it and choose Customize this layout in Layout. Change the columns, gutter, and row ratio there, or change a selected photo’s span in Photo. Reset to Desktop layout restores automatic sizing for that view. All three views use the same photo order.

Ctrl+Tab and Ctrl+Shift+Tab move between Album controls on both platforms. Shift+Enter places selected unplaced photos. Option+Shift+Left or Right on macOS and Alt+Shift+Left or Right on Linux move selected photos earlier or later. In Desktop, Option or Alt with an arrow adjusts the span.

## Add text and choose a theme

Click the title on the canvas or open Page to edit it. Page also holds the eyebrow, lede, meta line, site name, and back link. In the meta line, {count}, {places}, and {dates} use the photos included in the album.

In Page → Story, select a placed photo and add a Heading, Paragraph, or Section before it. Use Before selected or Move to end to reposition an existing block. Text spans the page between photo rows. Each titled section appears in Contents, which takes readers directly to that section.

In Photo, choose Fill to crop a tile or Fit to show the whole image. Adjust the focal point to keep the subject in view. Write a visible Caption and a description in Alt text. Turn on Decorative photo for an image that adds no information. Leave Open full size on click on if readers should be able to enlarge the photo.

In Theme, start with Studio for a charcoal page, Paper for a warm light page, or Laika for a cool dark page. Adjust the type pairing, title size, palette, caption visibility, hover zoom, and corner radius. Use Fix beside a contrast warning to improve text readability. Save theme keeps the settings for other albums.

To reuse a full setup, enter a name under Layouts → Saved templates and choose Save Album Template. Apply it from another album to reuse the layout, photo spans by position, theme, and encoding.

## Choose an encoding preset

Open Output → Encoding Presets… and choose one of these starting points. The estimate above the controls gives you an idea of the total upload size. Name and save a preset to reuse your own settings.

- Balanced is the default for general sharing. It exports AVIF and WebP with a JPEG fallback, a 2048 px long edge, and smaller responsive versions.
- Small and fast uses WebP at up to 1600 px with system fonts. Choose it when smaller uploads matter and your audience uses browsers with WebP support.
- Maximum compatibility uses JPEG at up to 2048 px with responsive widths. Choose it when JPEG support matters more than the smallest files.
- Archive uses high-quality JPEG at the developed image’s original size plus a smaller variant where useful. Choose it when detail matters. Check Metadata before sharing because this preset retains more information.

## Fine-tune the export

Use Format and the quality controls to trade file size for detail. Long edge limits the largest gallery image. Responsive widths are additional sizes, in pixels, separated by commas. Smaller widths keep phones from downloading the largest image. Limit JPEG file size applies to JPEG files. sRGB is the general web choice. JPEG and WebP can also use Display P3 where the selected format supports it.

Output also controls sharpening, metadata, file names, watermarks, fonts, and the full-size link. For a public album, check Metadata and the Remove location and Remove personal info switches. A larger JPEG gives readers a closer view. Copy original file requires All metadata with both removal switches off. Copied originals retain their embedded information. Embedded fonts preserve the album’s typography across devices.

## Export and check the folder

1. Choose Preview in Browser. Check the order, captions, back link, and full-size viewer. Flip to Phone in the app to check the narrow layout.
2. Choose Export Album… and select a destination folder. Laika creates a named album folder inside it. If a photo needs alt text, choose Review to see the affected photos or Export Anyway to continue with numbered labels.
3. Open Activity to check the result. An offline original can be exported from its smart preview at that preview’s available size. Activity lists the capped photos and names any that were skipped. Open index.html in the exported album folder to check the actual files before uploading.

## Share one HTML file

Choose Export Single HTML… and give the file a new name. Open it directly in a browser, or send it as an attachment. It contains one gallery size and format per photo, plus any separate full-size versions selected in Output. Balanced uses its JPEG fallback for this export. Use a smaller long edge or Same as the gallery image for full-size links when the file is too large to send.

## Put the album online

For link previews, set Published album URL in Page to the public folder URL or the full index.html URL. The folder export uses the album title, lede, and first available photo. If you learn the URL after the first upload, set it in Laika, re-export, and upload the updated folder.

Upload the album folder that directly contains index.html and images/. Keep those two items together and preserve the image filenames. The host serves the exported files as static content.

### Netlify Drop

Sign in to the Netlify team where you want the site. Open Netlify Drop and drag in the album folder. When the upload finishes, open the project’s netlify.app URL and check that the photos and full-size links load.

[Open Netlify Drop](https://app.netlify.com/drop)

[Netlify’s drag-and-drop instructions](https://docs.netlify.com/manage/projects/add-new-project/#use-drag-and-drop-to-publish)

### Cloudflare Pages Direct Upload

Open Workers & Pages in Cloudflare. Create an application and choose the Pages option for dragging and dropping files. Name the project, drop in the album folder, and select Deploy site. Open the pages.dev URL and check the published album.

[Cloudflare Pages Direct Upload instructions](https://developers.cloudflare.com/pages/get-started/direct-upload/#drag-and-drop)

## Update your published album

To publish directly from Laika on macOS and Linux, open the album and choose **File → Publish Collection or Album…**. Choose a folder, S3-compatible bucket, or SFTP destination configured in **Settings → Privacy → Publish destinations**. Laika reuses unchanged renditions and sends changed files in a dedicated album folder or prefix. The page is sent after its images.

Edit the album in Laika and choose Re-export. Upload the refreshed album folder as a new deployment of the same site. On Netlify, use the drop zone on that site’s Deploys page. On Cloudflare Pages, choose Create a new deployment and use the production environment to update the shared URL.

If the published home page is missing, check that index.html is at the site’s root. If the page opens with broken photos, check that images/ was uploaded beside it. Open the public link on a phone before sharing.
