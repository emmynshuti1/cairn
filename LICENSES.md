# Third-party licences

Cairn is released under the MIT licence (see below). It is built from the open-source Rust crates listed here, grouped by licence. Every crate's full licence text is included in its source package on crates.io.

## Slint

The user interface is built with [Slint](https://slint.dev), used under the **Slint Royalty-free Desktop, Mobile and Web Applications licence 2.0**. As that licence requires, Cairn shows the *About Slint* attribution in **Settings → About**. Slint is alternatively available under GPL-3.0 and a commercial licence.

## Windows components

Cairn uses system components that ship with Windows (shell thumbnails, the property system, the Recycle Bin and clipboard APIs, WinHTTP) through Microsoft's `windows` crate (MIT OR Apache-2.0). No Windows components are redistributed.

## SQLite

`rusqlite` bundles SQLite, which is in the public domain.

## Rust crates by licence

Includes the crates used only on Linux or macOS.

### MIT OR Apache-2.0

accesskit v0.25.2, accesskit_atspi_common v0.21.2, accesskit_consumer v0.39.3, accesskit_ios v0.3.0, accesskit_macos v0.27.3, accesskit_unix v0.24.2, accesskit_windows v0.35.3, aes v0.9.4, ahash v0.8.17, allocator-api2 v0.2.22, android-activity v0.6.2, android_system_properties v0.1.7, annotate-snippets v0.12.18, anstyle v1.0.15, arboard v3.7.0, arrayvec v0.7.9, as-raw-xcb-connection v1.0.1, ash v0.38.0+1.3.281, async-broadcast v0.7.2, async-recursion v1.2.0, async-trait v0.1.92, base64 v0.23.1, bitflags v2.13.2, block-buffer v0.12.3, block-padding v0.4.2, borsh v1.9.0, bumpalo v3.20.4, by_address v1.2.1, bzip2 v0.6.1, cbc v0.2.1, cc v1.15.0, cfg-if v1.0.5, chrono v0.4.46, cipher v0.5.2, const-field-offset v0.2.1, const-field-offset-macro v0.2.1, core-foundation v0.9.4, core-foundation-sys v0.8.7, core-graphics v0.23.2, core-graphics-types v0.1.3, cosmic-text v0.19.0, countme v3.0.1, cpubits v0.1.1, cpufeatures v0.3.2, crc32fast v1.5.6, critical-section v1.2.0, crossbeam-channel v0.5.17, crossbeam-deque v0.8.8, crossbeam-epoch v0.9.21, crossbeam-utils v0.8.23, crypto-common v0.2.2, data-url v0.3.2, digest v0.11.3, displaydoc v0.2.7, document-features v0.2.12, either v1.19.0, enumflags2 v0.7.12, enumflags2_derive v0.7.12, errno v0.3.15, euclid v0.22.14, fdeflate v0.3.7, femtovg v0.28.0, field-offset v0.3.7, find-msvc-tools v0.1.18, fixedbitset v0.5.9, flate2 v1.1.11, font-types v0.11.3, font-types v0.12.7, form_urlencoded v1.2.3, futures v0.3.34, futures-channel v0.3.34, futures-core v0.3.34, futures-executor v0.3.34, futures-io v0.3.34, futures-macro v0.3.34, futures-sink v0.3.34, futures-task v0.3.34, futures-util v0.3.34, getrandom v0.4.4, gif v0.14.2, glob v0.3.4, gpu-allocator v0.28.0, half v2.7.1, hashbrown v0.14.5, hashbrown v0.15.5, hashbrown v0.16.1, hashbrown v0.17.2, hashlink v0.12.3, heck v0.5.0, hermit-abi v0.3.9, hermit-abi v0.5.3, hex v0.4.3, hmac v0.13.0, htmlparser v0.2.1, hybrid-array v0.4.16, iana-time-zone v0.1.65, iana-time-zone-haiku v0.1.2, idna v1.1.0, image v0.25.10, image-webp v0.2.5, inout v0.2.6, itertools v0.15.0, itoa v1.0.19, jni v0.22.5, jni-macros v0.22.5, jni-sys v0.3.1, jni-sys v0.4.1, jni-sys-macros v0.4.1, jobserver v0.1.36, js-sys v0.3.107, keyboard-types v0.8.3, lazy_static v1.5.1, libc v0.2.191, litrs v1.1.0, lock_api v0.4.14, log v0.4.35, lyon_algorithms v1.0.22, lyon_extra v1.1.0, lyon_geom v1.0.20, lyon_path v1.0.19, md-5 v0.11.0, memmap2 v0.9.12, naga v30.0.2, naga-types v30.0.2, ndk v0.9.0, ndk-context v0.1.1, ndk-sys v0.6.0+11769913, num-traits v0.2.19, once_cell v1.21.4, ordered-stream v0.2.0, parking_lot v0.12.5, parking_lot_core v0.9.12, pbkdf2 v0.13.0, percent-encoding v2.3.2, petgraph v0.8.3, pin-utils v0.1.1, piper v0.2.5, pkg-config v0.3.34, png v0.18.1, polycool v0.4.0, presser v0.3.1, prettyplease v0.3.0, proc-macro-crate v3.5.0, proc-macro2 v1.0.107, profiling v1.0.18, quote v1.0.47, range-alloc v0.1.5, raw-window-metal v1.1.0, rayon v1.12.0, rayon-core v1.13.0, read-fonts v0.37.0, read-fonts v0.41.0, read-fonts v0.46.0, read-fonts v0.47.0, regex v1.13.2, regex-automata v0.4.19, regex-lite v0.1.9, regex-syntax v0.8.12, renderdoc-sys v1.1.0, rowan v0.17.0, roxmltree v0.21.3, rustc_version v0.4.1, rustversion v1.0.23, scopeguard v1.2.0, semver v1.0.28, serde v1.0.230, serde_core v1.0.230, serde_derive v1.0.230, serde_json v1.0.157, serde_repr v0.1.21, serde_spanned v1.1.3, sha1 v0.11.0, sha2 v0.11.3, shlex v2.0.1, signal-hook-registry v1.4.9, simdutf8 v0.1.5, siphasher v1.0.5, skrifa v0.40.0, skrifa v0.44.0, skrifa v0.49.0, skrifa v0.50.0, smallvec v1.16.6, smol_str v0.2.2, smol_str v0.3.7, snafu v0.8.9, snafu-derive v0.8.9, softbuffer v0.4.8, stable_deref_trait v1.2.1, static_assertions v1.1.0, syn v2.0.119, syn v3.0.10, sys-locale v0.3.2, tar v0.4.47, tempfile v3.27.0, text-size v1.1.1, thiserror v1.0.69, thiserror v2.0.21, thiserror-impl v1.0.69, thiserror-impl v2.0.21, toml v1.2.3+spec-1.1.0, toml_datetime v1.1.3+spec-1.1.0, toml_edit v0.25.22+spec-1.1.0, toml_parser v1.1.7+spec-1.1.0, toml_writer v1.2.0+spec-1.1.0, ttf-parser v0.25.1, typed-index-collections v3.5.0, typenum v1.20.1, unicase v2.10.0, unicode-bidi v0.3.18, unicode-script v0.5.9, unicode-segmentation v1.14.0, unicode-width v0.2.3, unicode-xid v0.2.6, unty v0.0.4, url v2.5.9, vtable v0.5.1, vtable-macro v0.5.1, wasm-bindgen v0.2.130, wasm-bindgen-futures v0.4.80, wasm-bindgen-macro v0.2.130, wasm-bindgen-macro-support v0.2.130, wasm-bindgen-shared v0.2.130, web-sys v0.3.107, web-time v1.1.0, webbrowser v1.2.8, weezl v0.1.12, wgpu v30.0.2, wgpu-core v30.0.2, wgpu-core-deps-apple v30.0.2, wgpu-core-deps-windows-linux-android v30.0.2, wgpu-hal v30.0.2, wgpu-naga-bridge v30.0.2, wgpu-types v30.0.2, windows v0.101.0, windows v0.62.2, windows-collections v0.101.0, windows-collections v0.3.2, windows-core v0.101.0, windows-core v0.62.2, windows-future v0.101.0, windows-future v0.3.2, windows-implement v0.101.0, windows-implement v0.60.2, windows-interface v0.101.0, windows-interface v0.59.3, windows-link v0.100.0, windows-link v0.101.0, windows-link v0.2.1, windows-numerics v0.101.0, windows-numerics v0.3.1, windows-reference v0.101.0, windows-result v0.101.0, windows-result v0.4.1, windows-strings v0.101.0, windows-strings v0.5.1, windows-sys v0.101.0, windows-sys v0.48.0, windows-sys v0.52.0, windows-sys v0.59.0, windows-sys v0.61.2, windows-targets v0.48.5, windows-targets v0.52.6, windows-threading v0.101.0, windows-threading v0.2.1, windows-time v0.101.0, windows_aarch64_gnullvm v0.48.5, windows_aarch64_gnullvm v0.52.6, windows_aarch64_msvc v0.48.5, windows_aarch64_msvc v0.52.6, windows_i686_gnu v0.48.5, windows_i686_gnu v0.52.6, windows_i686_gnullvm v0.52.6, windows_i686_msvc v0.48.5, windows_i686_msvc v0.52.6, windows_x86_64_gnu v0.48.5, windows_x86_64_gnu v0.52.6, windows_x86_64_gnullvm v0.48.5, windows_x86_64_gnullvm v0.52.6, windows_x86_64_msvc v0.48.5, windows_x86_64_msvc v0.52.6, wl-clipboard-rs v0.9.5, write-fonts v0.50.0, x11rb v0.13.2, x11rb-protocol v0.13.2, xattr v1.7.0

### MIT

bincode v2.0.1, block2 v0.5.1, block2 v0.6.2, bytes v1.12.2, calloop v0.13.0, calloop v0.14.5, calloop-wayland-source v0.3.0, calloop-wayland-source v0.4.2, cfb v0.17.0, cfg_aliases v0.2.2, clru v0.6.3, color_quant v1.1.0, convert_case v0.10.0, core_maths v0.1.1, crunchy v0.2.4, derive_more v2.1.1, derive_more-impl v2.1.1, dispatch v0.2.0, dlib v0.5.3, drm v0.14.1, drm-ffi v0.9.1, drm-fourcc v2.2.0, drm-sys v0.8.1, embed-resource v3.0.12, endi v1.1.1, fax v0.2.7, float-cmp v0.9.0, fontdb v0.23.0, fontdb v0.24.0, gbm v0.18.0, gbm-sys v0.4.0, glutin-winit v0.5.0, harfrust v0.12.0, harfrust v0.5.2, imagesize v0.15.0, input v0.10.0, input-sys v1.19.0, libm v0.2.16, libredox v0.1.25, libseat v0.2.4, libseat-sys v0.2.0, libsqlite3-sys v0.41.0, libudev-sys v0.1.4, memoffset v0.9.1, natord v1.0.9, nix v0.31.4, nom v7.1.3, nom v8.0.0, objc-sys v0.3.5, objc2 v0.5.3, objc2 v0.6.5, objc2-app-kit v0.2.2, objc2-cloud-kit v0.2.2, objc2-contacts v0.2.2, objc2-core-data v0.2.2, objc2-core-image v0.2.2, objc2-core-location v0.2.2, objc2-encode v4.1.0, objc2-foundation v0.2.2, objc2-foundation v0.3.2, objc2-link-presentation v0.2.2, objc2-metal v0.2.2, objc2-quartz-core v0.2.2, objc2-symbols v0.2.2, objc2-ui-kit v0.2.2, objc2-uniform-type-identifiers v0.2.2, objc2-user-notifications v0.2.2, orbclient v0.3.55, ordered-float v5.5.1, os_pipe v1.2.4, parley_emoji v0.12.0, phf v0.13.1, phf v0.14.0, phf_generator v0.13.1, phf_generator v0.14.0, phf_macros v0.13.1, phf_macros v0.14.0, phf_shared v0.13.1, phf_shared v0.14.0, pico-args v0.5.0, pin-weak v1.1.0, pulldown-cmark v0.13.6, quick-xml v0.41.0, redox_syscall v0.4.1, redox_syscall v0.5.18, redox_syscall v0.9.5, rgb v0.8.53, rspolib v0.1.2, rsqlite-vfs v0.2.0, rusqlite v0.44.0, ruzstd v0.9.1, sctk-adwaita v0.10.1, simd-adler32 v0.3.10, skia-bindings v0.157.0, skia-safe v0.157.0, slab v0.4.12, smithay-client-toolkit v0.19.2, smithay-client-toolkit v0.20.0, smithay-clipboard v0.7.3, sqlite-wasm-rs v0.7.1, strict-num v0.1.1, strum v0.28.0, strum_macros v0.28.0, synstructure v0.14.0, taffy v0.15.1, tiff v0.11.3, tokio v1.54.2, tracing v0.1.45, tracing-attributes v0.1.32, tracing-core v0.1.37, tree_magic_mini v3.2.2, twox-hash v2.1.5, udev v0.9.3, uds_windows v1.2.1, vswhom v0.1.0, vswhom-sys v0.1.3, wayland-backend v0.3.17, wayland-client v0.31.15, wayland-csd-frame v0.3.0, wayland-cursor v0.31.14, wayland-protocols v0.32.13, wayland-protocols-experimental v20250721.0.1, wayland-protocols-misc v0.3.12, wayland-protocols-plasma v0.3.12, wayland-protocols-wlr v0.3.12, wayland-scanner v0.31.11, wayland-sys v0.31.11, winnow v1.0.5, winreg v0.56.0, x11-dl v2.21.0, xcursor v0.3.12, xkbcommon v0.9.0, xkbcommon-dl v0.4.2, xml-rs v0.8.29, xmlwriter v0.1.0, yeslogic-fontconfig-sys v6.0.2, zbus v5.19.0, zbus-lockstep v0.5.2, zbus-lockstep-macros v0.5.2, zbus_macros v5.19.0, zbus_names v4.3.5, zbus_xml v5.2.1, zcheapstr v1.4.0, zmij v1.0.23, zvariant v5.15.1, zvariant_derive v5.15.1, zvariant_utils v4.2.0

### Apache-2.0 OR MIT

async-channel v2.5.0, async-executor v1.14.1, async-io v2.6.0, async-lock v3.5.0, async-process v2.6.0, async-signal v0.2.15, async-task v4.8.0, atomic-waker v1.1.2, atspi v0.29.0, atspi-common v0.13.0, atspi-proxies v0.13.0, autocfg v1.5.2, bit-set v0.10.0, bit-vec v0.9.1, blocking v1.7.0, cmov v0.5.4, color v0.3.3, concurrent-queue v2.5.0, const-oid v0.10.3, ctor v0.10.1, ctutils v0.4.9, dtor v0.8.1, equivalent v1.0.3, event-listener v5.4.2, event-listener-strategy v0.5.4, fastrand v2.5.0, fearless_simd v1.3.0, fearless_simd_macros v0.1.0, fontique v0.12.0, futures-lite v2.7.0, glifo v0.5.0, hayro v0.10.0, hayro-ccitt v0.6.0, hayro-cmap v0.1.2, hayro-font v0.6.0, hayro-interpret v0.10.0, hayro-jbig2 v0.5.0, hayro-jpeg2000 v0.6.0, hayro-postscript v0.2.0, hayro-syntax v0.10.0, idna_adapter v1.2.2, indexmap v2.15.0, kurbo v0.13.2, linebender_resource_handle v0.1.1, muda v0.21.2, parking v2.2.1, parlance v0.1.2, parley v0.12.0, parley_data v0.12.0, parley_engine v0.12.0, peniko v0.6.1, pin-project v1.2.0, pin-project-internal v1.2.0, pin-project-lite v0.2.19, polling v3.12.0, portable-atomic v1.15.0, portable-atomic-util v0.2.8, resvg v0.49.0, rustc-hash v2.1.5, simd_cesu8 v1.2.1, simplecss v0.2.2, spin_on v0.1.1, svgtypes v0.16.2, swash v0.2.11, usvg v0.49.0, utf8_iter v1.1.0, utf_types v1.0.0, uuid v1.29.3, vello_common v0.4.0, vello_cpu v0.4.0, yazi v0.2.2, zeno v0.3.3

### Unicode-3.0

fixed_decimal v0.7.3, icu_collections v2.4.0, icu_decimal v2.4.0, icu_decimal_data v2.4.0, icu_locale_core v2.4.0, icu_locale_fallback v2.4.0, icu_locale_fallback_data v2.4.0, icu_normalizer v2.4.0, icu_normalizer_data v2.4.0, icu_plurals v2.4.0, icu_plurals_data v2.4.0, icu_properties v2.4.0, icu_properties_data v2.4.0, icu_provider v2.4.0, icu_segmenter v2.4.0, icu_segmenter_data v2.4.0, litemap v0.8.3, potential_utf v0.1.6, tinystr v0.8.5, writeable v0.6.4, yoke v0.8.4, yoke-derive v0.8.4, zerofrom v0.1.8, zerofrom-derive v0.1.8, zerotrie v0.2.5, zerovec v0.11.9, zerovec-derive v0.11.7

### Apache-2.0

ab_glyph v0.2.33, ab_glyph_rasterizer v0.1.10, accesskit_winit v0.34.3, clang-sys v1.9.1, codespan-reporting v0.13.1, gethostname v1.1.0, gl_generator v0.14.0, glutin v0.32.3, glutin_egl_sys v0.7.1, glutin_glx_sys v0.6.1, glutin_wgl_sys v0.6.1, khronos_api v3.1.0, lzma-rust2 v0.26.1, owned_ttf_parser v0.25.3, sevenz-rust2 v0.28.0, spirv v0.4.0+sdk-1.4.341.0, unicode-linebreak v0.1.5, winit v0.30.13

### MIT/Apache-2.0

bitflags v1.3.2, downcast-rs v1.2.1, fallible-iterator v0.3.0, fallible-streaming-iterator v0.1.9, filetime v0.2.30, foreign-types v0.5.0, foreign-types-macros v0.2.4, foreign-types-shared v0.3.1, guillotiere v0.7.0, minimal-lexical v0.2.1, plain v0.2.3, quick-error v2.0.1, rangemap v1.9.0, scoped-tls v1.0.1, scoped-tls-hkt v0.1.5, unicode-vo v0.1.0, vcpkg v0.2.15, version_check v0.9.5

### GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

i-slint-backend-linuxkms v1.19.1, i-slint-backend-selector v1.19.1, i-slint-backend-testing v1.19.1, i-slint-backend-winit v1.19.1, i-slint-common v1.19.1, i-slint-compiler v1.19.1, i-slint-core v1.19.1, i-slint-core-macros v1.19.1, i-slint-renderer-femtovg v1.19.1, i-slint-renderer-skia v1.19.1, i-slint-renderer-software v1.19.1, slint v1.19.1, slint-build v1.19.1, slint-macros v1.19.1

### Zlib OR Apache-2.0 OR MIT

bytemuck v1.25.2, bytemuck_derive v1.12.1, dispatch2 v0.3.1, objc2-app-kit v0.3.2, objc2-core-foundation v0.3.2, objc2-core-graphics v0.3.2, objc2-core-text v0.3.2, objc2-io-surface v0.3.2, objc2-metal v0.3.2, objc2-quartz-core v0.3.2, objc2-ui-kit v0.3.2, tinyvec v1.13.3

### BSD-3-Clause

alloc-no-stdlib v2.0.4, alloc-stdlib v0.2.4, bindgen v0.73.2, tiny-skia v0.11.4, tiny-skia v0.12.0, tiny-skia-path v0.11.4, tiny-skia-path v0.12.0

### MIT OR Apache-2.0 OR Zlib

cursor-icon v1.2.0, glow v0.18.0, raw-window-handle v0.6.2, tiny-xlib v0.2.5, xkeysym v0.2.1, zune-core v0.5.5, zune-jpeg v0.5.17

### Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT

io-lifetimes v1.0.11, linux-raw-sys v0.12.1, linux-raw-sys v0.4.15, linux-raw-sys v0.9.4, rustix v0.38.44, rustix v1.1.6

### Zlib

foldhash v0.1.5, foldhash v0.2.0, slotmap v1.1.1, zlib-rs v0.6.10

### BSD-3-Clause OR Apache-2.0

moxcms v0.8.2, pic-scale v0.7.17, pxfm v0.2.2

### BSL-1.0

clipboard-win v5.5.0, error-code v3.4.0, xxhash-rust v0.8.21

### Unlicense OR MIT

aho-corasick v1.1.5, byteorder-lite v0.1.0, memchr v2.8.4

### Apache-2.0/MIT

cexpr v0.6.0, rustc-hash v1.1.0

### BSD-2-Clause OR Apache-2.0 OR MIT

zerocopy v0.8.66, zerocopy-derive v0.8.66

### BSD-3-Clause OR MIT OR Apache-2.0

num_enum v0.7.6, num_enum_derive v0.7.6

### MIT OR Zlib OR Apache-2.0

miniz_oxide v0.8.9, miniz_oxide v0.9.1

### (MIT OR Apache-2.0) AND Unicode-3.0

unicode-ident v1.0.27

### 0BSD OR MIT OR Apache-2.0

adler2 v2.0.1

### Apache-2.0 / MIT

fnv v1.0.7

### Apache-2.0 AND MIT

dpi v0.1.2

### Apache-2.0 OR GPL-2.0-only

self_cell v1.3.0

### BSD-2-Clause

arrayref v0.3.9

### BSD-3-Clause AND MIT

brotli v8.0.4

### BSD-3-Clause/MIT

brotli-decompressor v5.0.3

### CC0-1.0 OR Apache-2.0

imgref v1.12.3

### CC0-1.0 OR MIT-0

ppmd-rust v1.6.0

### ISC

libloading v0.8.9

### MIT / Apache-2.0

cgl v0.3.2

### MIT OR Apache-2.0 OR LGPL-2.1-or-later

r-efi v7.2.0

### bzip2-1.0.6

libbz2-rs-sys v0.2.8

## Cairn licence (MIT)

Copyright (c) 2026 the Cairn authors

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
