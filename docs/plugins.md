# Laika plug-ins

Laika 0.2 supports v1 plug-ins on macOS and Linux. Use a metadata provider for a custom field, a catalog script for ratings and keywords, or an export destination for delivering processed JPEGs.

Select photos in Library. In **Settings → Privacy → Plug-in uploads**, choose **Install Plug-in…**, select the package folder, and review the permission prompt. Once approved, choose **Run on Selection** beside the plug-in. Check **Activity** for the result. Use **Revoke Permission** to pause a plug-in and reinstall its package to approve it again. One Undo reverses the catalog edits from a run.

Uploads require the **Plug-in uploads** switch and approval of the package's exact endpoint. The switch starts off. **Work offline** pauses uploads, while metadata and catalog plug-ins remain available. Settings shows the approved endpoint and the date and host of the latest request attempt. Laika checks approval before every upload and checks for desktop permission changes while streaming an upload. If you revoke a permission during a request, the server may already have received part or all of the JPEG. Replacing a package requires approval of its new contents and endpoint.

## Bundled examples

| Package | Result |
| --- | --- |
| [Review status](../examples/plugins/review-status/) | Adds **Review status** with the value **Ready for review** in the Default Metadata view. The value stays with the photo in the catalog. |
| [Review tags](../examples/plugins/review-tags/) | Sets four stars and adds **Needs review** as a keyword. |
| [Local JPEG delivery](../examples/plugins/local-upload/) | Posts JPEGs to a receiver on the same computer. |

Start the sample receiver in one terminal. It creates the output directory and binds to IPv4 loopback.

```sh
python3 examples/plugins/receive.py received-photos
```

In another terminal, review and install the package, enable uploads, and run it on a collection. Close the desktop catalog before running the terminal command so the CLI can acquire its lock.

```sh
laika plugin inspect examples/plugins/local-upload
laika plugin install examples/plugins/local-upload --approve
laika settings set privacy.plugin_network true
laika plugin run example.local-upload --catalog /photos/Studio.laika --collection Proofs
```

`laika plugin list` reports installed approvals, and `laika plugin revoke example.local-upload` revokes the sample. A CLI run with just `--catalog` processes all photos in that catalog. The CLI prints JSON on stdout and returns exit status 1 for a stopped run, including the number of accepted uploads before the error. Retry a stopped upload by selecting only the photos that still need delivery.

## Write a package

A folder contains `plugin.json` (UTF-8, up to 16 KiB) and `plugin.wasm` (binary core WebAssembly, up to 2 MiB). This example declares a metadata permission. Each package declares one permission.

```json
{
  "api": 1,
  "id": "studio.review",
  "name": "Studio review",
  "permission": { "kind": "metadata", "field": "Review status" }
}
```

Use a stable ID starting with an ASCII lowercase letter and containing up to 96 lowercase letters, digits, periods, or hyphens. Names and field labels contain 1–100 bytes of plain text. Laika stores the approved manifest and a digest of the installed binary. Each run checks the installed bytes against that approval.

| Permission | Valid response | Host behavior |
| --- | --- | --- |
| `{"kind":"metadata","field":"Review status"}` | `{"value":"Ready"}` | Writes the named field owned by the package ID. An empty string clears it. Values allow up to 4096 bytes of plain text. Custom fields stay in the catalog. |
| `{"kind":"catalog"}` | `{"rating":4,"add_keywords":["Needs review"]}` | Applies the optional rating from 0 to 5 and adds up to 32 optional keywords of 1–256 bytes each. Existing keywords are preserved. |
| `{"kind":"export","endpoint":"https://delivery.example.com/upload"}` | `{"upload":true}` | Develops and posts a still photo when true. False skips it. |

The upload destination receives the caller’s IP address and a raw `image/jpeg` POST body. The host uses an sRGB JPEG of up to 2048 pixels on the long edge, with metadata stripped. Use HTTPS for remote destinations or HTTP with a numeric loopback address for local testing. Use one endpoint URL with an empty user-info, query, and fragment. Laika connects directly to the approved endpoint, treats redirects as errors, and accepts a 2xx status as confirmation. The response body stays outside the guest.

### Module interface

Export one `memory`, `laika_alloc(i32) -> i32`, and `laika_run(i32, i32) -> i64`. Build a core Wasm module with zero imports and zero start functions. The host gives each photo a fresh instance with 8 MiB maximum linear memory, a maximum of one table with 2048 entries, and a finite instruction budget. The guest receives only the selected photo’s file name, rating and keywords.

1. `laika_alloc(length)` returns a writable byte offset for the request.
2. Laika writes the UTF-8 JSON request at that offset and calls `laika_run(offset, length)`.
3. Return an `i64` whose upper 32 bits are the output offset and whose lower 32 bits are the UTF-8 JSON length. The input and output each fit within 64 KiB.

```json
{"api":1,"photo":{"name":"IMG_1024.RAF","rating":3,"keywords":["Portrait"]}}
```

Use only the response keys listed for the declared permission. Laika validates each response. Metadata and catalog writes commit together after all the selected photos succeed. Uploads are sent in selection order as each JPEG is ready. Inspect the sample `plugin.wat` files for complete modules. Rebuild one with a WebAssembly text compiler such as `wat2wasm plugin.wat -o plugin.wasm`.
