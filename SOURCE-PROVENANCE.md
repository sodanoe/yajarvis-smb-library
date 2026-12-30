# Source provenance and supplementary notices

Own project code and tests were created in the owner-authorized YaJarvis SMB Library project with AI assistance; the project owner approved MIT for that code. `vendor/jarvis-plugin-sdk` remains original MIT/newfpv, source revision `3afeeed0eaf8e0d36cbf8d46964133c4bae3f087`. Upstream YaJarvis frontend compatibility change is separate and retains upstream licensing. AI-assisted cache refinement is included in our own source. No claim is made that code is human-authored exclusively.

Supplementary original license texts were collected from dependency `.cargo_vcs_info.json` revisions, not a moving main branch:

- binrw / binrw_derive: `jam1garner/binrw` @ `db9ef7bece9525057001edd260439fa2748287df`, root LICENSE (MIT).
- lofty: `Serial-ATA/lofty-rs` @ `2341386035be969a5590cd1c488bf91786fc365a`, LICENSE-MIT and LICENSE-APACHE.
- lofty_attr @ `c3f512327e871779e2be066eecef09bb106a794f`, same repository root license files.
- ogg_pager @ `76ff7093a1f6a98c60297de4695709d04c8c1f47`, same repository root license files.
- smb-rs and seven related crates: `JayTsu-sh/smb-rs` @ `1110653f066416d84061fa4728e7db0f07d96966`, MIT `LICENSE.md` per crate manifest. The same pinned repository also contains Apache-2.0 `LICENSE`; both original files are preserved without resolving upstream's dual root notices beyond each package's declared metadata.
- Symphonia family: `pdeljanov/Symphonia` @ `6d533f26150953a882a6a111ebd13f0abf7129d5`, root LICENSE, MPL-2.0. See exact crate checksums/source correspondence in MPL-SOURCE-AVAILABILITY.md.
- kbkdf 0.1.0-rc.1: `RustCrypto/KDFs` @ `a163784aa7d04b9496e3fb7afb56ef8fdeb35512`, its exact crate metadata declares `MIT OR Apache-2.0`, authors `RustCrypto Developers`; this pinned tree and packaged crate do not contain a standalone kbkdf license file. The same pinned repository's `hkdf/LICENSE-APACHE` (canonical Apache license, terms selected for kbkdf distribution) and `hkdf/LICENSE-MIT` are included transparently as sibling/reference texts, not represented as kbkdf-specific copyright attribution.
- modular-bitfield-impl 0.11.2: own crate metadata declares MIT/Apache-2.0, same authors/project as `modular-bitfield` 0.11.2; exact sibling crate includes the supplied LICENSE-MIT/Apache texts. The impl crate does not separately package them. These are associated project/version license texts, not a modified upstream license.
- Rust 1.101.0 self-contained target runtime: compiler revision `4fe83d837d4fb63f0c49e9bf5c74ea07cb8ced25`, official toolchain `share/doc/rust/COPYRIGHT-library.html` included verbatim (contains Rust library and musl/various bundled component attribution).

Source archives and dependency package identifiers are available through Cargo.lock and crates.io exact version downloads. No personal configuration, real media, credentials, user data or historic test logs are part of public source or release artifacts.

## Community contribution in 0.1.9

Android ARM64 support is based on PR #1 by Xandir150 (https://github.com/sodanoe/yajarvis-smb-library/pull/1). The linked upstream Android core proposal is separate and not merged at the time of this release preparation. Third-party license notices remain unchanged; the Android resolved package set is covered by the existing locked dependency inventory.
