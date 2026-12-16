# Search validation

Find the page for a named work or return an empty list if the work is
absent. Use this split to compare changes. It has 616 title queries for
201 works in 194 franchises. All runs use the same [1,251-page
catalog](../search/catalog.jsonl).

| Selection | Exact | Alternate | Absent | Total |
| --- | ---: | ---: | ---: | ---: |
| Sampled works | 91 | 326 | 134 | 551 |
| Reviewed editions | 3 | 15 | 47 | 65 |
| Total | 94 | 341 | 181 | 616 |

The 137 present works map to 137 pages. Another 64 works have no page.
Non-ASCII queries include 148 positives and 70 absences. The edition
cases test whether a related film, season or adaptation can cause a
false match. Check their results separately from the sampled titles.

These title fields and synonyms come from public metadata. Their
frequencies do not describe viewer traffic. See the [selection rules,
evidence and rebuild commands](../catalogue/search.md). Keep the
[holdout](../search-holdout/README.md) for a final evaluation.
