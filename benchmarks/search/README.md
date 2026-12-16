# SubsPlease page lookup

Find the page for the work named by a real title or alias. For an absent
work, return an empty list. The catalog retains **all 1,265 labels on 1,251
pages** in listing order. Twelve pages have more than one label. A correct
page ID establishes title lookup only. For example, three Fruits Basket
season labels share a page.

We chose 221 queries to exercise spelling, translation, season and film
boundaries. They are metadata probes. They do not estimate the distribution
of viewer searches.

| Judgments | Cases | Meaning |
| --- | ---: | --- |
| `exact` | 56 | Query equals a catalog label, including case and punctuation. |
| `alternate` | 107 | Another spelling, translation or synonym identifies the target. |
| `absent` | 58 | No page in this snapshot identifies the requested work. |

The 163 positives target 57 pages across 48 franchises. The 58 absences
cover 25 works and include 36 `near-miss` cases with related titles or
overlapping words. Non-ASCII text occurs in 47 positives and 19 absences.
Three franchises have both positive and negative queries. Keep all their
cases together for splits. This pack shares works with the
[Streamline control](../streamline/README.md). Use both for development.

## Evidence

- Revision 2 preserves the 221 requests and original lookup targets. The
  [reviewed page list](../catalogue/related.tsv) identifies optional
  follow-ups across development, validation and holdout. A sequel, film
  or spin-off can follow the requested page. It cannot replace it, rank
  before it or count as a direct hit. A page outside this list counts as
  an extra. The list is conservative and can omit a valid relationship.
  Recheck the work boundaries when adding a page. For example, Revenger
  and Tokyo Revengers have different entries even though the names overlap.
- The [SubsPlease index](https://subsplease.org/shows/) supplies the catalog
  and all 14 `secondary` labels on shared pages. Do not append external
  aliases to the frozen catalog.
- The `pilot` cases retain 31 titles from the 11 Streamline title and slug
  pairs that still matched this snapshot. The [AniList API](https://graphql.anilist.co/)
  supplied additional titles. The judgments give the AniList IDs. The
  `romaji`, `english` and `native` tags name source fields. A query can occur
  in several fields after case folding. The `short` queries are attested
  synonyms, including JJK for the series and JJK 0 for the film.
- We checked absent works against the page labels, slugs, alternate
  spellings and neighboring titles. For example, Monster is distinct from
  Re Monster. The Mugen Train film shares a romanized title with the
  television adaptation. The [listed page's inventory](https://subsplease.org/api/?f=show&tz=UTC&sid=266)
  contains episodes 01–07 and their batch. Only the TV arc maps to that page.
  The English film query names the movie explicitly. We omitted the
  unqualified romanized and Japanese titles because they could refer to
  the TV arc. We also omitted the short Gintama and Nichijou forms where
  other pages share the same words.
- Each absent work has an English query. We added 33 distinct aliases
  from romanized and native title fields, including `Dungeon Meshi` and
  `ダンジョン飯`. As a cross-check, normalize text with Unicode NFKC,
  fold case and retain letters and digits. None of these 33 aliases occurs
  within a normalized label or slug. The evidence for each work is in
  [the judgments](judgments.jsonl).

## Refresh the data

[Source records](sources.json) give capture times, SHA-256 digests,
the Streamline revision and the AniList POST body. The API and listing
can change. Use the checked-in files to replay this revision offline.

1. Extract the text and slug of each show link in listing order. Decode
   HTML entities, collapse whitespace and collect unique titles per slug
   in first-seen order. Reject an incomplete capture.
2. Compare the title fields with the listing. Check the edition, format and
   season before assigning a page. Keep only one spelling per case-folded
   query. Retain punctuation and spacing variants. Recheck all affected
   absences and inspect new siblings before changing judgments.
3. Use the first 14 lowercase hex digits of SHA-256 over the UTF-8 slug
   for a page ID. For a query ID, hash `search`, one LF byte and the query.
   Sort inputs and judgments by query ID. Keep the franchise ID stable.
4. For each positive query, take the other slugs on the franchise row
   in `related.tsv`. Hash them as page IDs and sort them into `related`.
   Omit this field when the list is empty.
5. Increment the revision and refresh the manifest. Rerun both
   implementations on the same revision.
