# bug-2400: the package detail's `author`/`url`/`description` and `/search`'s description match come from the most recently published release, not from the release the same response names as `latestVersion`

Last updated: 2026-11-22
Effort: small (<1h)
Severity: LOW
Class: Correctness (a response contradicts itself after a backport)

Status: Open
Regression Test: (proposed) `repository/src/server/tests/pages.rs` — publish `1.10.0` (description A) then a `0.2.1` backport (description B): `package_detail` reports `latestVersion` `1.10.0` and A; `search_packages("<word only in B>")` does not find the package

Found by: bug-2340 fix (bug-staging-64), reading the other "newest" selections in the registry

bug-2340 made the headline "latest version" (`Store::latest_active_version`, `latestVersion`/`latestState`, the search result's
`latestVersion`, the Docs tab) the highest active release under `mfb_wire::validation::compare_versions`. Two selections beside it
still use "newest published" and were not in that bug's scope:

- `repository/src/server/browse.rs:package_detail` takes the package-level `author`, `url` and `description` from
  `detail.versions.first()`, and `Store::package_detail` orders `ORDER BY pv.created_at DESC, pv.id DESC`
  (`grep -n "versions.first()" repository/src/server/browse.rs`). After `1.10.0` then a `0.2.1` backport the response says
  `latestVersion: "1.10.0"` and the description of `0.2.1`. The first version may also be a yanked or blocked release.
- `Store::search_packages` matches description text only against the newest published version
  (`grep -n "ORDER BY created_at DESC, id DESC LIMIT 1" repository/src/store/browse.rs`; spec `package-manager repository-protocol`,
  "The anonymous read surface": "scoped to the newest version so an old release's wording cannot keep a package findable by a word
  its current release no longer contains"). The package's current release is the headline release, so the rule's own stated purpose
  is defeated after a backport; the result row then shows the headline release's description, which may not contain the matched word.

**Correct behavior (proposed, needs the owner's confirmation because it changes what `author`/`url`/`description` of a package
page mean):** every package-level read uses the one selection `latest_active_release` (`repository/src/store/versions.rs`), the
same release `latestVersion` names. Not fixed here: it changes observable response contents beyond bug-2340's headline.
