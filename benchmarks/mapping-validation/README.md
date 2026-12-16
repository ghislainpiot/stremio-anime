# Episode mapping validation

This pack has 113 distinct episode requests in 12 franchises. The 82
matches and 31 absences use 19 TVmaze series and 34 AniZip guides.
Each series and each of the 28 candidate sets includes both outcomes.

Five absences have a candidate within one day. Two matches have no
candidate within one day. A time cutoff alone cannot separate the two
outcomes. For example, Cells at Work! and Code Black ran concurrently.
The other show's guide can offer the expected number and date even
when the episode is absent.

The [Emiya release notice](https://emiya-gohan.com/sp/news/?p=13)
records the premiere broadcast on 31 December 2017 and the streaming
release on 25 January 2018. The two guides use different dates for this
episode. We kept both dates.

Fourteen matches require a different local number. The
[Monogatari episode guide](https://www.monogatari-series.com/2ndseason/story/collect01.html)
lists three recaps. The local guide numbers them. TVmaze omits them from
the regular sequence. We included later episodes with a distinct matching
date. We omitted two cases where the public fields pointed to the wrong
episode and only the hidden titles resolved the conflict.

See the [review procedure](../guides/README.md), the
[selection](../guides/validation.tsv) and the [capture hashes](sources.sha256).
We adapted [TVmaze](https://www.tvmaze.com/api#licensing) data under
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/) and used
[AniZip](https://api.ani.zip/mappings?anilist_id=108631) local guides.
