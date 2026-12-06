# third_party/unicode

Unicode Character Database files, vendored unmodified. The **Unicode 16.0.0** files are
the version the compiler's pinned tables use (`mfb spec unicode tables-and-algorithms`);
the generators under `tools/unicode-tables/` read them. The two **Unicode 17.0.0** files
are the release the vendored utf8proc 2.11.3 data tracks: the compiler includes them at
build time (`src/unicode/runtime_tables.rs`) to give every code point, unassigned ones
included, its grapheme boundary class in the runtime trie (bug-906). Nothing reads any of
them at run time.

| File | Source | Read by |
|---|---|---|
| `Scripts-16.0.0.txt` | <https://www.unicode.org/Public/16.0.0/ucd/Scripts.txt> | `gen_regex_scripts.py`, `gen_unicode_script_table.py` |
| `LineBreak-16.0.0.txt` | <https://www.unicode.org/Public/16.0.0/ucd/LineBreak.txt> | `gen_linebreak_table.py` |
| `EastAsianWidth-16.0.0.txt` | <https://www.unicode.org/Public/16.0.0/ucd/EastAsianWidth.txt> | `gen_linebreak_table.py` (UAX #14 LB30's F/W/H exclusion) |
| `emoji-data-16.0.0.txt` | <https://www.unicode.org/Public/16.0.0/ucd/emoji/emoji-data.txt> | `gen_linebreak_table.py` (Extended_Pictographic, LB30b) |
| `LineBreakTest-16.0.0.txt` | <https://www.unicode.org/Public/16.0.0/ucd/auxiliary/LineBreakTest.txt> | `tests/runtime/rt_strings_line_breaks.rs` (the conformance oracle) |
| `CaseFolding-16.0.0.txt` | <https://www.unicode.org/Public/16.0.0/ucd/CaseFolding.txt> | `gen_casefold_table.py` (the C+F full case folding), `gen_case_orbit_table.py` (the regex `(?i)` class orbits) |
| `NormalizationTest-16.0.0.txt` | <https://www.unicode.org/Public/16.0.0/ucd/NormalizationTest.txt> | `tests/runtime/rt_strings_nfc_conformance.rs` (the UAX #15 conformance oracle) |
| `UnicodeData-16.0.0.txt` | <https://www.unicode.org/Public/16.0.0/ucd/UnicodeData.txt> | `gen_case_tables.py` (the simple upper/lower mappings), `src/unicode/casemap_tests.rs` (the oracle) |
| `SpecialCasing-16.0.0.txt` | <https://www.unicode.org/Public/16.0.0/ucd/SpecialCasing.txt> | `gen_case_tables.py` (the unconditional full mappings), `src/unicode/casemap_tests.rs` |
| `GraphemeBreakProperty-17.0.0.txt` | <https://www.unicode.org/Public/17.0.0/ucd/auxiliary/GraphemeBreakProperty.txt> | `src/unicode/runtime_tables.rs` (`ucd_boundclasses`) |
| `emoji-data-17.0.0.txt` | <https://www.unicode.org/Public/17.0.0/ucd/emoji/emoji-data.txt> | `src/unicode/runtime_tables.rs` (`ucd_boundclasses`, Extended_Pictographic) |
| `LICENSE.txt` | <https://www.unicode.org/license.txt> | — |

The files are © Unicode, Inc. and are distributed under the Unicode License v3, which
`LICENSE.txt` reproduces.

SHA-256 of the files as downloaded (2026-10-17; the two 17.0.0 files 2026-11-08; `UnicodeData`, `SpecialCasing` and `NormalizationTest` 2026-12-06):

```
6f1f9c588eb4a5c718d9e8f93b782685e5c7fec872cf05e8e6878053599e09bb  CaseFolding-16.0.0.txt
43adc76c0686a42cb370764eb8cfe2b2a45b10b855e5572a2db4a0eecce15d5b  EastAsianWidth-16.0.0.txt
e7a93b009565cfce55919a381437ac4db883e9da2126fa28b91d12732bc53d96  LICENSE.txt
e97e4259d0d20fab150b9c7b4b28abfae5cd78ca97e7f4ac6ed20d685d5f4a7c  LineBreak-16.0.0.txt
910759a611a479f37df4f535d2e64d7589be3c5ac5f7491cf1fb4fa4cdb211e9  LineBreakTest-16.0.0.txt
9e88f0a677df47311106340be8ede2ecdacd9c1c931831218d2be6d5508e0039  Scripts-16.0.0.txt
d811971453e7075e1ad56fb1b301eece5aa80757b81f6156e74a1bfb3ae5ceb1  NormalizationTest-16.0.0.txt
8d5de354eef79f2395a54c9c7dcebbaf3d30fc962d0f85611ea97aa973a0c451  SpecialCasing-16.0.0.txt
ff58e5823bd095166564a006e47d111130813dcf8bf234ef79fa51a870edb48f  UnicodeData-16.0.0.txt
f1365a5173eee18e1f98b240cdc492e84a25f1ce7e0c9d1094eb29c41a22696a  emoji-data-16.0.0.txt
d6b51d1d2ae5c33b451b7ed994b48f1f4dc62b2272a5831e7fd418514a6bae89  GraphemeBreakProperty-17.0.0.txt
2cb2bb9455cda83e8481541ecf5b6dfda66a3bb89efa3fa7c5297eccf607b72b  emoji-data-17.0.0.txt
```
