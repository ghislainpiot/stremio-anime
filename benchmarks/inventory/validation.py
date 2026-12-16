"""Reviewed release labels for the validation split."""


def review(batch):
    disc = batch(698122, "bocchi-the-rock")
    disc.titles_at([1, 6, 12])
    web = batch(408442, "bocchi-the-rock", "subsplease")
    web.episodes(None, [1, 5, 8], [" - {n:02}v2 ("],
                 "The 01 to 12 batch contains one {n:02}v2. The suffix marks a revision.", "revision")
    web.episodes(None, [7, 12], [" - {n:02} ("], "Only one file has label {n:02} without a revision.")
    web.path("Lonely Rolling Bocchi", source=disc)
    disc.path("E34AFC1A", source=web)

    b = batch(426953, "haibane-renmei", "avi sidecar")
    b.episodes(None, [1, 4], ["Renmei_{n:02}v2.DVD"],
               "The AVI label {n:02}v2 identifies one revised episode in the DVD batch.", "revision")
    b.episodes(None, [5, 13], ["Renmei_{n:02}.DVD"], "One AVI has the label {n:02} after the title.")
    b.path("README.txt")
    b.path(".sfv")
    dvd = batch(461629, "haibane-renmei")
    dvd.titles_at([1, 7, 13])
    dvd.path("9DD8E849", source=b)

    b = batch(434147, "heavenly-delusion")
    b.titles_at([1, 5, 9, 13])
    extras = batch(574609, "heavenly-delusion", "extras")
    extras.episodes(1, [1, 2, 13], [".S01E{n:02}."],
                    "S01E{n:02} identifies a main episode. The Extras folder has separate credit videos.")
    extras.path("NCED1.", basename=True)
    b.path("NCED1.", source=extras)

    b = batch(618255, "haikyuu")
    b.titles_at([2, 13, 25])
    full = batch(618441, "haikyuu")
    full.episodes(4, [1, 13, 14, 25], ["S04E{n:02}"], "This S04 release has all 25 files including S04E{n:02}.")
    b.episodes(4, [14, 25], ["S04E{n:02}"], "Only season 1 is present.", "other-season", source=full)
    part = batch(290147, "haikyuu", "partial")
    part.episodes(4, [14, 19, 25], ["S04E{n:02}."], "The second part starts at S04E14 and includes S04E{n:02}.")
    part.episodes(4, [1, 13], ["S04E{n:02}"], "This part covers S04E14 to S04E25.", source=full)
    part.episodes(1, [14, 25], ["S01E{n:02}"], "The batch has season 4 only.", "other-season", source=b)
    part.path("S01E14", source=b)

    b = batch(512268, "vinland-saga", "multi-season extras")
    b.episodes(1, [1, 24], ["Saga_-_{n:02}_"], "The original series folder contains episode {n} outside Extras.")
    b.episodes(2, [1, 6, 24], ["Season 2_-_{n:02}_"], "The Season 2 video numbered {n:02} is outside Extras.")
    b.episodes(None, [1, 6, 24], ["Saga_-_{n:02}_", "Season 2_-_{n:02}_"],
               "Both series folders have an episode {n}. The request omits the season.")
    part = batch(258403, "vinland-saga", "partial extras")
    part.titles_at([7, 9, 12])
    part.episodes(1, [6, 13], ["Saga_-_{n:02}_"], "Volume 2 covers episodes 7 through 12.", source=b)
    part.episodes(None, [1, 24], ["Saga_-_{n:02}_"], "This volume covers episodes 7 through 12.", source=b)
    part.path("Extras/NCED.mkv")

    b = batch(517936, "made-in-abyss", "multi-season extras")
    b.episodes(None, [1, 4, 12], ["Abyss_-_{n:02}_", "Ougonkyou_-_{n:02}_"],
               "Both the original series and Retsujitsu no Ougonkyou have label {n:02}.")
    b.episodes(None, [13], ["Abyss_-_13_"], "Only the original series reaches 13. The sequel ends at 12.")
    b.path("Ougonkyou_-_01_")
    b.path("Marulk-chan no Nichijou_-_01_", basename=True)
    disc = batch(422555, "made-in-abyss")
    disc.titles_at([1, 6, 13])
    disc.path("Ougonkyou_-_12_", source=b)

    web = batch(348248, "mushoku-tensei", "subsplease")
    web.episodes(None, [1, 11, 12, 21], [" - {n:02}v2 ("],
                 "This release counts across both parts. Only one video is labeled {n:02}v2.", "revision")
    web.episodes(None, [14, 23], [" - {n:02} ("], "One file has label {n:02} without a revision.")
    first = batch(349806, "mushoku-tensei", "partial revision")
    first.titles_at([1, 8, 11])
    last = batch(360126, "mushoku-tensei", "partial sidecar")
    first.episodes(1, [12, 23], ["S01E{n:02}.mkv"], "The first part stops at S01E11.", source=last)
    last.episodes(1, [12, 17, 23], ["S01E{n:02}.mkv"],
                  "Only S01E{n:02} has the integer episode label. The S1E17.5 special is a separate video.")
    last.episodes(1, [1, 11], ["S01E{n:02} - "], "The series runs from 12 to 23. S00E01 is a special.", source=first)
    last.path("S1E17.5 Special")
    last.path("Language Options/readme.txt")
    first.path("S01E12.mkv", source=last)

    b = batch(336316, "to-your-eternity", "subsplease")
    b.episodes(None, [3, 7, 20], [" - {n:02}v2 ("],
               "Only one file in the 01 to 20 batch carries the revised label {n:02}v2.", "revision")
    b.episodes(None, [1, 19], [" - {n:02} ("], "One file has label {n:02} in the series batch.")
    both = batch(684449, "to-your-eternity", "multi-season")
    both.episodes(1, [1, 20], ["S01E{n:02}"], "The Season 1 folder and S01E{n:02} label agree.")
    both.episodes(2, [1, 20], ["S02E{n:02}"], "The Season 2 folder and S02E{n:02} label agree.")
    both.episodes(None, [1, 10, 20], ["S01E{n:02}", "S02E{n:02}"],
                  "Each season contains episode {n}. The request omits the season.")
    both.path("FC18BE01", source=b)

    b = batch(594808, "chihayafuru", "multi-season extras")
    b.episodes(1, [2], ["S01E02v2"], "Only Season 01 has a revised S01E02v2.", "revision")
    b.episodes(2, [1], ["S02E01v2"], "Season 02 contains the revised S02E01v2.", "revision")
    b.episodes(3, [1, 24], ["S03E{n:02}"], "Season 03 has one file marked S03E{n:02}.")
    b.episodes(None, [1, 2, 25], ["S01E{n:02}", "S02E{n:02}"],
               "At least the first two seasons contain episode {n}.")
    for marker in ["NCED01", "NCOP01"]:
        path = f"Season 02/Extras/[Judas] CHIHAYAFURU - {marker}.mkv"
        b.path(path, basename=True)
        b.path(path)

    b = batch(565591, "toradora", "extras")
    b.episodes(None, [1, 2, 5, 25], ["Toradora_Ep{n:02}_"],
               "The main batch contains Ep{n:02}. The separate Extra folder uses its own episode labels.")
    b.path("Extra_Ep01_", basename=True)

    b = batch(586252, "samurai-champloo", "extras")
    b.titles_at([1, 8, 12, 23])
    b.path("Season 1 Trailer 1", basename=True)

    b = batch(458296, "skip-and-loafer", "dotted")
    b.episodes(1, [1, 7, 12], [".S01E{n:02}."], "One dotted filename contains S01E{n:02}.")
    b.path("S01E05", basename=True)

    b = batch(602573, "summertime-render", "extras")
    b.episodes(None, [1, 2, 10, 25], ["Render_-_{n:02}_"],
               "The numbered series label is {n:02}. NCOP and NCED videos belong to Extras.")
    b.path("NCOP02v2_", basename=True)

    b = batch(362028, "k-on", "multi-season extras")
    b.episodes(1, [1, 12], ["K-On! - {n:02}.mkv"], "The K-On! series folder contains episode {n}.")
    b.episodes(2, [1, 14, 24], ["K-On!! - {n:02}.mkv"],
               "The Season 2 directory identifies the K-On!! episode {n}.")
    b.episodes(None, [1, 9, 12], ["K-On! - {n:02}.mkv", "K-On!! - {n:02}.mkv"],
               "The first and second series both number an episode {n}.")
    for marker in ["K-On!/NC/NCED.mkv", "K-On!/NC/NCOP 1.mkv"]:
        b.path(marker, basename=True)
        b.path(marker)

    b = batch(353054, "one-punch-man", "multi-season extras")
    b.episodes(1, [1, 6, 12], ["[S1] {n:02} v3"],
               "S01 contains the main episode {n} with revision v3. The SP files are specials.", "revision")
    b.episodes(2, [1, 6, 12], ["[S2] {n:02} ["], "The S02 folder and [S2] {n:02} label agree.")
    b.episodes(None, [1, 6, 12], ["[S1] {n:02} v3", "[S2] {n:02} ["],
               "Both season folders contain a main episode {n}.")
    b.path("[S1] SP01", basename=True)

    b = batch(272847, "black-lagoon", "multi-season sidecar")
    b.titles_at([1, 5, 12], "S1 - Black Lagoon/Episode {n:02} ")
    b.episodes(2, [1, 12], ["The Second Barrage/Episode {n:02} "],
               "The S2 folder for The Second Barrage contains its own episode {n}.")
    b.episodes(None, [1, 5, 12], ["S1 - Black Lagoon/Episode {n:02} ", "The Second Barrage/Episode {n:02} "],
               "Both series restart at 01 and reach 12. Each has an episode {n}.")
    b.path("Black Lagoon.sfv")

    b = batch(243406, "clannad", "multi-season sidecar")
    b.episodes(1, [1, 12, 22], ["1x{n:02}.mkv"], "Clannad uses 1x{n:02} for the first season.")
    b.episodes(2, [1, 12, 22], ["2x{n:02}.mkv"], "After Story uses 2x{n:02} for the second season.")
    b.episodes(None, [1, 12, 22], ["1x{n:02}.mkv", "2x{n:02}.mkv"],
               "Both Clannad and After Story have an episode {n}.")
    b.path("Clannad.sfv")

    b = batch(399423, "drifters", "extras")
    b.episodes(None, [1, 5, 9], ["Drifters {n:02} ["],
               "The TV batch has one episode with label {n:02} before the three OVA entries.")
    b.episodes(None, [11, 12], ["{n} Extended Cut"], "The extended cut is the only video labeled {n}.")
    b.path("OVA The Outlandish Knight")

    part = batch(231888, "hinamatsuri", "partial")
    full = batch(212247, "hinamatsuri")
    full.episodes(None, [1, 11], [" - {n:02} [720p]"], "This batch contains one file with the {n:02} label.")
    full.episodes(None, [12], [" - 12 END "], "The finale has the label 12 END.")
    part.episodes(None, [1, 9, 10], [" - {n:02} [BD]"], "Volumes 1 to 5 contain episodes 01 to 10 including {n:02}.")
    part.episodes(None, [11, 12], [" - {n:02} "], "Volumes 1 to 5 stop at 10.", source=full)
    full.path("EBA2541B", source=part)

    first = batch(204694, "a-place-further-than-the-universe", "partial extras")
    last = batch(207874, "a-place-further-than-the-universe", "partial")
    first.episodes(None, [1, 3, 6], [" - {n:02} ["], "Volumes 1 and 2 include episode {n}. The NC folder holds credits.")
    last.episodes(None, [10, 13], [" - {n:02} ["], "Volume 4 covers episodes 10 to 13 including {n}.")
    first.episodes(None, [10, 13], [" - {n:02} ["], "Volumes 1 and 2 stop at 06.", source=last)
    last.episodes(None, [1, 6], [" - {n:02} ["], "Volume 4 starts at 10.", source=first)
    first.path("NCED.mkv", basename=True)

    web = batch(348713, "aquatope", "subsplease")
    web.episodes(None, [1, 12, 15], [" - {n:02}v2 ("], "The label {n:02}v2 is a revised episode.", "revision")
    web.episodes(None, [16, 24], [" - {n:02} ("], "Exactly one file carries label {n:02} without a revision.")
    disc = batch(364252, "aquatope")
    disc.titles_at([1, 12, 24])
    web.path("S01E24-", source=disc)
