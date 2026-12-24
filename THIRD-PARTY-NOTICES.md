# Third-party notices

- **mkit** is used under Apache-2.0. See the [license](vendor/mkit/LICENSE) and [notice](vendor/mkit/NOTICE).
- **Lensfun database** is distributed under CC BY-SA 3.0. See the [attribution](assets/lensfun/README.md) and [license](assets/lensfun/LICENSE-CC-BY-SA-3.0.txt).
- **IBM Plex Sans and Mono** are licensed under the SIL Open Font License. See [Sans](assets/fonts/LICENSE-IBMPlexSans.txt) and [Mono](assets/fonts/LICENSE-IBMPlexMono.txt).
- **Laika Album Sans** and **Laika Album Mono** are Latin WOFF2 subsets of IBM Plex Sans Light, Regular, and SemiBold and IBM Plex Mono Regular. The [subset files](assets/fonts/web/) are distributed under the SIL Open Font License for [Sans](assets/fonts/LICENSE-IBMPlexSans.txt) and [Mono](assets/fonts/LICENSE-IBMPlexMono.txt).
- **Welcome sample photos** are CC0 1.0 submissions from [raw.pixls.us](https://raw.pixls.us/). See the [individual source files](assets/welcome-samples/README.md).
- **FlashRaw** decodes camera RAW files in the Linux and Windows builds and Laika's browser build. It is used under MIT OR Apache-2.0. See its [repository](https://github.com/ybouane/flashraw).
- **RAW test fixtures** are CC0 1.0 submissions from [raw.pixls.us](https://raw.pixls.us/). See the [fixture manifest](tests/fixtures/raw/samples.tsv).
- **libwebp** provides WebP encoding through [webpx](https://github.com/imazen/webpx). See the libwebp license and patent grant below.
- **dav1d** provides Linux AVIF decoding. The AppImage carries the distribution's dav1d copyright notice. See the [upstream license](https://code.videolan.org/videolan/dav1d/-/blob/master/COPYING).
- **libjxl** provides desktop JPEG XL encoding through [gamut-jxl](https://crates.io/crates/gamut-jxl) and [jpegxl-src](https://crates.io/crates/jpegxl-src). The license, patent grant, and notices for the statically linked libraries appear below.
- **jxl-oxide** decodes JPEG XL on desktop under MIT OR Apache-2.0. See its [repository](https://github.com/tirr-c/jxl-oxide).
- **libheif** and its HEVC codecs are loaded from the Linux system at runtime. See the [libheif license](https://github.com/strukturag/libheif/blob/master/COPYING).
- **Wasmi** interprets WebAssembly plug-ins on macOS and Linux under Apache-2.0 or MIT. [Wasmi source and licenses](https://github.com/wasmi-labs/wasmi)
- **FFmpeg** provides optional video tools installed separately by the user. Laika invokes the local executables in separate processes. The license follows the installed build’s configuration, including its codec libraries. [FFmpeg license](https://www.ffmpeg.org/legal.html)
- Other Rust dependencies are listed in `Cargo.lock` and are subject to their own licenses.
- This product includes DNG technology under license by Adobe. [Digital Negative specification and patent license](https://helpx.adobe.com/camera-raw/desktop/dng-and-file-formats/digital-negative.html)

The product site and browser builds are separate from the desktop release archives. The site has additional credits in [site/README.md](site/README.md). The earlier standalone browser experiment uses Rawler under LGPL-2.1.

## libwebp license and patent grant

```text
Copyright (c) 2010, Google Inc. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

  * Redistributions of source code must retain the above copyright
    notice, this list of conditions and the following disclaimer.

  * Redistributions in binary form must reproduce the above copyright
    notice, this list of conditions and the following disclaimer in
    the documentation and/or other materials provided with the
    distribution.

  * Neither the name of Google nor the names of its contributors may
    be used to endorse or promote products derived from this software
    without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

```text
Additional IP Rights Grant (Patents)
------------------------------------

"These implementations" means the copyrightable works that implement the WebM
codecs distributed by Google as part of the WebM Project.

Google hereby grants to you a perpetual, worldwide, non-exclusive, no-charge,
royalty-free, irrevocable (except as stated in this section) patent license to
make, have made, use, offer to sell, sell, import, transfer, and otherwise
run, modify and propagate the contents of these implementations of WebM, where
such license applies only to those patent claims, both currently owned by
Google and acquired in the future, licensable by Google that are necessarily
infringed by these implementations of WebM. This grant does not include claims
that would be infringed only as a consequence of further modification of these
implementations. If you or your agent or exclusive licensee institute or order
or agree to the institution of patent litigation or any other patent
enforcement activity against any entity (including a cross-claim or
counterclaim in a lawsuit) alleging that any of these implementations of WebM
or any code incorporated within any of these implementations of WebM
constitute direct or contributory patent infringement, or inducement of
patent infringement, then any patent rights granted to you under this License
for these implementations of WebM shall terminate as of the date such
litigation is filed.
```

## Offline Places data

- Made with Natural Earth. The Map base uses Natural Earth I with Shaded Relief and Water at 1:50m, reprojected to Web Mercator, resized and adjusted for the Library. Country and administrative boundaries use the Natural Earth 5.1.2 vector release, simplified to millidegree precision for the offline lookup and rasterized into the base. The data is in the public domain. [Natural Earth terms](https://www.naturalearthdata.com/about/terms-of-use/) · [Raster source](https://www.naturalearthdata.com/downloads/50m-natural-earth-1/50m-natural-earth-i-with-shaded-relief-and-water/) · [Vector release](https://github.com/nvkelso/natural-earth-vector/tree/v5.1.2)
- GeoNames provides the offline city gazetteer. Laika bundles a condensed cities15000 extract with names, coordinates, population, and country and first-level administrative names, under Creative Commons Attribution 4.0. [GeoNames](https://www.geonames.org/export/) · [License](https://creativecommons.org/licenses/by/4.0/)
- The default, optional online tile provider is OpenStreetMap. Map data © OpenStreetMap contributors, available under the Open Data Commons Open Database License. Laika displays provider attribution in the map. [OpenStreetMap copyright](https://www.openstreetmap.org/copyright) · [Tile usage policy](https://operations.osmfoundation.org/policies/tiles/)

## Local inference models

- Laika uses the CPU build of Tract for on-device ONNX inference under MIT or Apache-2.0. [Tract licence and source](https://github.com/sonos/tract)
- Laika downloads the unmodified YuNet March 2023 face detector from the OpenCV Model Zoo after approval. The model directory declares MIT. [YuNet licence](https://github.com/opencv/opencv_zoo/blob/47534e27c9851bb1128ccc0102f1145e27f23f98/models/face_detection_yunet/LICENSE)
- Laika downloads the unmodified SFace December 2021 face embedding model from the OpenCV Model Zoo after approval. The model directory declares Apache-2.0 and credits Yaoyao Zhong and Chengrui Wang. The published model documentation does not identify the training data for this checkpoint. [SFace model card](https://github.com/opencv/opencv_zoo/blob/47534e27c9851bb1128ccc0102f1145e27f23f98/models/face_recognition_sface/README.md) · [SFace licence](https://github.com/opencv/opencv_zoo/blob/47534e27c9851bb1128ccc0102f1145e27f23f98/models/face_recognition_sface/LICENSE)
- Find Similar downloads the MobileNetV2 opset-7 model from the ONNX Model Zoo after approval. Laika uses the layer before the classifier for image features. The upstream model is published under Apache-2.0. [MobileNetV2 model card](https://huggingface.co/onnxmodelzoo/mobilenetv2-7) · [ONNX Model Zoo licence](https://github.com/onnx/models/blob/c5cae0f1942c8d7727372c7b1f6b485aa39e4421/LICENSE)
- Enhance uses the ONNX Model Zoo’s Sub-pixel CNN under Apache-2.0. After approval, Laika downloads the original opset-10 model and resamples its reconstructed luminance to 2× output. [Sub-pixel CNN model card](https://huggingface.co/onnxmodelzoo/super-resolution-10) · [ONNX Model Zoo licence](https://github.com/onnx/models/blob/c5cae0f1942c8d7727372c7b1f6b485aa39e4421/LICENSE)
- Enhance’s Denoise mode downloads darktable’s pinned NAFNet SIDD Width-32 model package after approval. The package declares the model under MIT. [Model card](https://github.com/darktable-org/darktable-ai/blob/release-5.8.0/models/denoise-nafnet/README.md) · [NAFNet upstream](https://github.com/megvii-research/NAFNet)

## libjxl license and patent grant

```text
Copyright (c) the JPEG XL Project Authors.
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its
   contributors may be used to endorse or promote products derived from
   this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

```text
Additional IP Rights Grant (Patents)

"This implementation" means the copyrightable works distributed by
Google as part of the JPEG XL project.

Google hereby grants to You a perpetual, worldwide, non-exclusive,
no-charge, royalty-free, irrevocable (except as stated in this section)
patent license to make, have made, use, offer to sell, sell, import,
transfer and otherwise run, modify and propagate the contents of this
implementation of JPEG XL, where such license applies only to those patent
claims, both currently owned or controlled by Google and acquired in
the future, licensable by Google that are necessarily infringed by this
implementation of JPEG XL.  This grant does not include claims that would be
infringed only as a consequence of further modification of this
implementation.  If you or your agent or exclusive licensee institute or
order or agree to the institution of patent litigation against any
entity (including a cross-claim or counterclaim in a lawsuit) alleging
that this implementation of JPEG XL or any code incorporated within this
implementation of JPEG XL constitutes direct or contributory patent
infringement, or inducement of patent infringement, then any patent
rights granted to you under this License for this implementation of JPEG XL
shall terminate as of the date such litigation is filed.
```

## Brotli license

```text
Copyright (c) 2009, 2010, 2013-2016 by the Brotli Authors.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

## skcms license

```text
// Copyright (c) 2018 Google Inc. All rights reserved.
//
// Redistribution and use in source and binary forms, with or without
// modification, are permitted provided that the following conditions are
// met:
//
//    * Redistributions of source code must retain the above copyright
// notice, this list of conditions and the following disclaimer.
//    * Redistributions in binary form must reproduce the above
// copyright notice, this list of conditions and the following disclaimer
// in the documentation and/or other materials provided with the
// distribution.
//    * Neither the name of Google Inc. nor the names of its
// contributors may be used to endorse or promote products derived from
// this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
// "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
// LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
// A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
// OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
// SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
// LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
// DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
// THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
// (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
// OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

--------------------------------------------------------------------------------
```

## Highway license

Highway uses the [Apache License 2.0](LICENSE). Some files use the BSD 3-Clause license below.

```text
Copyright (c) The Highway Project Authors. All rights reserved.

Redistribution and use in source and binary forms, with or without modification,
are permitted provided that the following conditions are met:

1.  Redistributions of source code must retain the above copyright notice, this
    list of conditions and the following disclaimer.

2.  Redistributions in binary form must reproduce the above copyright notice,
    this list of conditions and the following disclaimer in the documentation
    and/or other materials provided with the distribution.

3.  Neither the name of the copyright holder nor the names of its
    contributors may be used to endorse or promote products derived from
    this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```
