Read-only save decoder attribution

Adapted under the MIT license from:
- GTA VI Save Tools contributors / Twiggy4K, commit eca87aa91a3d42cbcc593c1380f77db89d374376:
  https://github.com/Twiggy4K/gta-vi-save-tools/tree/eca87aa91a3d42cbcc593c1380f77db89d374376/research
  arithmetic interpretation, encoded symbol operations, dynamic table loading,
  SHA continuation, body transform and bounded LZ4 format routines.
- OpenRage contributors, commit 5f5c0d5dd4e38c6938434a289377b9694ededafc:
  https://github.com/ragetools/openrage/tree/5f5c0d5dd4e38c6938434a289377b9694ededafc/crates/io/or-io/src/gta6/save
  publicly documented ASAV v2 framing/JSAV structural format facts.

The Rust implementation independently replaces external Python/listing
dependencies with official in-memory LZMA and typed iced-x86 decoding of exact
known local PE procedure ranges. It contains no title image, no private listings,
no bundled proprietary tables, no static authentication state or raw key data.
Only an exact supported user-local title image can satisfy the build gate.
No executable image code is run; the arithmetic model has bounded memory,
instruction count, call depth, known entry points and no OS interfaces.
No save writer/tag-generation interface is present.
The unlicensed Cuebert inspector was not incorporated.

New direct Rust dependencies:
iced-x86 = 1.21.0 (MIT; std, decoder, instr_info; no assembler/encoder)
lzma-rs = 0.3.0 (MIT)
Existing dependencies with added features: sha2 compress, serde derive,
serde_json raw_value, zeroize.
Dependency license texts copied from locked crate source packages or exact upstream VCS commit when absent from crate tarball.
iced-x86 1.21.0: https://github.com/icedland/iced/blob/c50f29b7bc305696895c075f3fc7719751426b12/LICENSE.txt
crc-catalog 2.5.0: https://github.com/akhilles/crc-catalog/tree/ed4ad631f22b05055c21a3a4127eb7cf6d75bb62/LICENSES