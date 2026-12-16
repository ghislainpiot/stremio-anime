# Search holdout

Use this split after you fix the candidate and its thresholds. Each
query asks for a page in the [1,251-page catalog](../search/catalog.jsonl).
Return an empty list for an absent work. The split contains 311 queries
for 101 works across 94 franchises.

| Selection | Exact | Alternate | Absent | Total |
| --- | ---: | ---: | ---: | ---: |
| Sampled works | 44 | 161 | 63 | 268 |
| Reviewed editions | 3 | 21 | 19 | 43 |
| Total | 47 | 182 | 82 | 311 |

The 72 present works map to 71 pages. One page covers two works.
Another 29 works have no page. Non-ASCII queries include 75 positives
and 32 absences. Report the edition cases separately. Their frequency
reflects the selection process.

The labels are in the repository. This is a reserved evaluation set,
with no secrecy guarantee. Use [validation](../search-validation/README.md)
for iteration. The [selection rules and source checks](../catalogue/search.md)
describe the evidence and how to reproduce the pack.
