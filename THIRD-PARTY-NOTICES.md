# Third-party notices

paintSimple ports code from the works below, and takes some pictures and colours from them. Source files holding ported code say so at the top and refer here. The crates linked into `paintSimple.exe` are listed at the end.

## jspaint

Algorithms and behaviour, from https://github.com/1j01/jspaint, and five of jspaint's Occult tool icons (Free-Form Select, Line, Curve, Polygon, Ellipse in `crates/app/assets/art/occult/tools.png`, from jspaint's `images/occult/tools.png`), and the Occult theme's colours (`OCCULT` in `crates/app/src/shared.rs`, jspaint's "Red Wine" scheme in `styles/themes/red-wine.css`, which names no other source). Its licence:

```

MIT License

Copyright (c) 2022 Isaiah Odhner

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## 98.css

The radio button, its dot, the check mark and the slider thumb in `crates/app/src/draw.rs` are 98.css's pixel art, from https://github.com/jdan/98.css (as vendored in jspaint's `lib/98.css/`). Its licence:

```
MIT License

Copyright (c) 2020 Jordan Scales

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Liberation Sans

The interface's font, `LiberationSans-Regular.ttf` and `LiberationSans-Bold.ttf` in `crates/app/assets/fonts/`, unmodified from version 2.1.5 (https://github.com/liberationfonts), built into the program. Digitized data copyright (c) 2010 Google Corporation with Reserved Font Arimo, Tinos and Cousine; copyright (c) 2012 Red Hat, Inc. with Reserved Font Name Liberation. Licensed under the SIL Open Font License, Version 1.1, whose text is in [crates/app/assets/fonts/LICENSE](crates/app/assets/fonts/LICENSE).

## SDL

Windows, input and presentation, from https://github.com/libsdl-org/SDL (version 3.4.22), built from the source in the crate `sdl3-src` and linked into the program. Its licence:

```
Copyright (C) 1997-2026 Sam Lantinga <slouken@libsdl.org>

This software is provided 'as-is', without any express or implied
warranty.  In no event will the authors be held liable for any damages
arising from the use of this software.

Permission is granted to anyone to use this software for any purpose,
including commercial applications, and to alter it and redistribute it
freely, subject to the following restrictions:

1. The origin of this software must not be misrepresented; you must not
   claim that you wrote the original software. If you use this software
   in a product, an acknowledgment in the product documentation would be
   appreciated but is not required.
2. Altered source versions must be plainly marked as such, and must not be
   misrepresented as being the original software.
3. This notice may not be removed or altered from any source distribution.
```

## Vista-esque Midnight Green

The Classic Dark theme's colours (`CLASSIC_DARK` in `crates/app/src/shared.rs`) are the colour scheme "Vista-esque Midnight Green" by tpenguinltg, https://www.deviantart.com/tpenguinltg/art/Vista-esque-Midnight-Green-563591910, as jspaint ships it in `styles/themes/vista-esque-midnight-green.css`. Changed: the disabled-text colour, which in the scheme equals the button face, is a grey between the face and the highlight. The scheme is licensed under the Creative Commons Attribution-ShareAlike 3.0 Unported licence, https://creativecommons.org/licenses/by-sa/3.0/, and so is this adaptation of it; the rest of paintSimple is not.

## WPF's Bézier flattener

`crates/core/src/raster/bezier.rs` ports the hybrid-forward-differencing Bézier flattener of WPF's MIL, by way of the `wpf-gpu-raster` crate (https://github.com/FirefoxGraphics/wpf-gpu-raster, `src/bezier.rs`). Its licence:

```
The MIT License (MIT)

Copyright (c) .NET Foundation and Contributors

All rights reserved.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## UPNG.js

`crates/core/src/quantize.rs` ports `UPNG.quantize` from UPNG.js (https://github.com/photopea/UPNG.js), as jspaint carries it in `lib/UPNG.js`. Its licence:

```
MIT License

Copyright (c) 2017 Photopea

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Crates linked into paintSimple.exe

`cargo tree -p paintsimple -e normal --format "{p} {l}"` lists them; proc-macro crates run only at build time and are left out here. `py -3 tools/notices_check.py` fails when this table and the linked crates disagree. Each crate's copyright notice and licence text, and the Rust standard library's, are in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt), which `py -3 tools/licences.py` writes and the About box shows after this file.

| Crates | Licence | Used for |
|---|---|---|
| `windows`, `windows-core`, `windows-collections`, `windows-future`, `windows-link`, `windows-numerics`, `windows-result`, `windows-strings`, `windows-threading` | MIT or Apache-2.0 | Win32, COM, WIC, Direct3D 11, DXGI |
| `sdl3-sys` | Zlib | Windows, input and presentation: the bindings to SDL (above) |
| `exr` | BSD-3-Clause | OpenEXR |
| `lebe` | BSD-3-Clause | OpenEXR (byte order) |
| `lz4_flex` | MIT, Copyright (c) 2020 Pascal Seitz | Undo history compression (paint-core) |
| `zune-inflate` | MIT or Apache-2.0 or Zlib | OpenEXR (ZIP compression) |
| `miniz_oxide`, `adler2` | MIT or Zlib or Apache-2.0; 0BSD or MIT or Apache-2.0 | SVGZ's gzip |
| `simd-adler32` | MIT, Copyright (c) 2021 Marvin Countryman | OpenEXR, through `zune-inflate` |
| `half`, `bit_field`, `smallvec`, `multiversion`, `target-features`, `cfg-if`, `zerocopy` | MIT or Apache-2.0 (`zerocopy`: also BSD-2-Clause) | OpenEXR |
| `resvg`, `usvg`, `svgtypes`, `simplecss`, `roxmltree`, `data-url`, `kurbo`, `polycool`, `filtra`, `filtra_core`, `filtra_kernels`, `filtra_types`, `fearless_simd` | MIT or Apache-2.0 | SVG |
| `xmlwriter` | MIT, Copyright (c) 2019 Reizner Evgeniy | SVG |
| `pico-args` | MIT, Copyright (c) 2019 Yevhenii Reizner | SVG (resvg's and usvg's command lines, unused) |
| `tiny-skia`, `tiny-skia-path` | BSD-3-Clause | SVG (drawing) |
| `arrayref` | BSD-2-Clause | SVG (drawing) |
| `strict-num` | MIT, Copyright (c) 2022 Yevhenii Reizner | SVG (drawing) |
| `float-cmp` | MIT, Copyright (c) 2014-2020 Optimal Computing (NZ) Ltd | SVG (drawing) |
| `skrifa`, `read-fonts`, `font-types`, `memmap2`, `unicode-bidi`, `unicode-script`, `unicode-vo`, `stable_deref_trait` | MIT or Apache-2.0 | SVG text |
| `harfrust` | MIT, Copyright (c) HarfBuzz developers, Copyright (c) 2020 Yevhenii Reizner; its Unicode data: Unicode-3.0 | SVG text (shaping) |
| `fontdb` | MIT, Copyright (c) 2020 Yevhenii Reizner | SVG text (the system's fonts) |
| `yoke`, `zerofrom` | Unicode-3.0 | SVG text |
| `slotmap` | Zlib | SVG text |
| `tinyvec`, `bytemuck` | Zlib or Apache-2.0 or MIT | SVG |
| `png`, `fdeflate`, `crc32fast`, `flate2`, `gif`, `weezl`, `image-webp`, `quick-error`, `zune-jpeg`, `zune-core`, `base64` | MIT or Apache-2.0 (`zune-*`: also Zlib) | Images embedded in SVG |
| `color_quant` | MIT, Copyright (c) 2016 PistonDevelopers | Images embedded in SVG (GIF) |
| `byteorder-lite` | Unlicense or MIT | Images embedded in SVG (WebP) |
| `imagesize` | MIT, Copyright (c) 2017 Maiddog | Images embedded in SVG |
| `rgb` | MIT, Copyright (c) 2019 Kornel | Images embedded in SVG |
| `arrayvec`, `bitflags`, `log`, `once_cell`, `siphasher` | MIT or Apache-2.0 | SVG |
| `memchr` | Unlicense or MIT | SVG |
| `foldhash` | Zlib | SVG |
