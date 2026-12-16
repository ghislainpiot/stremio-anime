"""Reviewed release labels for the holdout split."""


def review(batch):
    all_three = batch(586770, "psycho-pass", "multi-season extras")
    all_three.episodes(1, [1, 22], ["S01E{n:02}"], "Only the original series has an S01E{n:02} label.")
    all_three.episodes(2, [1, 11], ["S02E{n:02}"], "Psycho-Pass 2 has one S02E{n:02} video.")
    all_three.episodes(3, [1, 8], ["S03E{n:02}"], "Psycho-Pass 3 has one S03E{n:02} video.")
    all_three.episodes(None, [1, 8, 11], ["S01E{n:02}", "S02E{n:02}"],
                       "At least the first two seasons include episode {n}.")
    two = batch(230116, "psycho-pass", "multi-season mp4")
    two.episodes(2, [1, 11], ["s02e{n:02}."], "The Season 2 folder and lowercase s02e{n:02} label agree.")
    two.episodes(3, [1, 8], ["S03E{n:02}"], "This batch has seasons 1 and 2 only.", "other-season", source=all_three)
    two.path("s00e12.mp4", basename=True)

    series = batch(709285, "serial-experiments-lain")
    series.titles_at([1, 5, 6, 13])
    part = batch(226414, "serial-experiments-lain", "partial")
    part.episodes(None, [1, 3, 5], [" - {n:02} [BD"], "Volume 1 contains one file marked {n:02}.")
    part.episodes(None, [6, 13], ["S01E{n:02}"], "This volume ends at 05.", source=series)
    series.path(" - 05 [BD", source=part)

    b = batch(633728, "space-dandy", "multi-season dotted")
    b.titles_at([1, 7, 13], "Dandy.Episode.{n:02}.")
    b.episodes(2, [1, 13], ["Season.2.Episode.{n:02}."], "The file explicitly names Season.2.Episode.{n:02}.")
    b.episodes(None, [1, 7, 13], ["Dandy.Episode.{n:02}.", "Season.2.Episode.{n:02}."],
               "Both series contain an Episode.{n:02} label. The second series restarts at 01.")
    combined = batch(440823, "space-dandy", "continuous")
    combined.episodes(1, [13, 14, 26], ["S01E{n:02} "],
                      "This release numbers all 26 episodes as S01. S01E{n:02} occurs once.")
    combined.episodes(2, [1, 13], ["Season.2.Episode.{n:02}."], "All files here have S01 labels.",
                      "other-season", source=b)
    combined.path("Season.2.Episode.01.", source=b)

    web = batch(571683, "dress-up-darling", "subsplease continuous")
    web.episodes(None, [1, 12, 14], [" - {n:02}v2 ("],
                 "One SubsPlease video in this unofficial 01 to 24 batch has label {n:02}v2.", "revision")
    web.episodes(None, [13, 24], [" - {n:02} ("], "The 01 to 24 batch has one video labeled {n:02}.")
    disc = batch(597745, "dress-up-darling", "revision extras")
    disc.episodes(1, [1, 9, 12], ["S01E{n:02}v2"],
                  "S01E{n:02}v2 is a revised episode. The revised credits are in Extras.")
    part = batch(382447, "dress-up-darling", "partial sidecar")
    part.episodes(None, [9, 10], [" - {n:02} [BD"], "Volume 5 has two episodes. One MKV is marked {n:02}.")
    part.episodes(None, [8, 11], ["S01E{n:02}v2"], "Volume 5 has only 09 and 10.", source=disc)
    part.path("Unknown Title.wav")
    part.path("Unknown Title.cue")
    disc.path("20A8B83B", source=web)

    b = batch(575640, "oregairu", "multi-season extras")
    b.episodes(1, [1, 13], ["S01E{n:02}"], "Season 01 contains S01E{n:02}. The OVAs have a separate folder.")
    b.episodes(2, [1, 13], ["S02E{n:02}"], "Season 02 contains S02E{n:02}.")
    b.episodes(3, [1, 7, 12], ["S03{n:02}.mkv"],
               "The Season 03 folder uses S0301 to S0312 without E. The final two digits are {n:02}.",
               "compact-numbering")
    b.episodes(None, [1, 7, 13], ["S01E{n:02}", "S02E{n:02}"],
               "Both Season 01 and Season 02 contain an episode {n}.")
    for marker in ["NCED01", "NCOP01"]:
        path = f"Season 02/Extras/[Judas] Oregairu - {marker}.mkv"
        b.path(path, basename=True)
        b.path(path)

    b = batch(454602, "code-geass", "multi-season")
    b.episodes(1, [1, 25], ["S01E{n:02}"], "The R1 directory identifies the original S01E{n:02} video.")
    b.episodes(2, [1, 25], ["S02E{n:02}"], "The R2 directory identifies S02E{n:02}.")
    b.episodes(None, [1, 13, 25], ["S01E{n:02}", "S02E{n:02}"],
               "The R1 and R2 directories both include episode {n}.")
    first = batch(585102, "code-geass")
    first.titles_at([1, 12, 24], "01x{n:02} - ")
    first.episodes(2, [1, 25], ["S02E{n:02}"], "This batch uses 01x labels only.", "other-season", source=b)

    b = batch(381194, "hyouka", "sidecar extras")
    b.titles_at([8, 13, 17])
    b.episodes(1, [1, 11, 12], ["S01E{n:02} - "],
               "S01E{n:02} belongs to Season 1. The separate S00E01 special is episode 11.5.", "fractional")
    b.path("Episode 11.5", basename=True)
    b.path("Switch-to-Sub.sh")

    b = batch(334113, "grand-blue")
    b.titles_at([1, 5, 12])
    uhd = batch(626637, "grand-blue")
    uhd.episodes(1, [1, 4, 12], ["S01E{n:02}-2160p"], "The series label S01E{n:02} precedes the resolution.")
    uhd.path("Deep Blue", source=b)

    b = batch(400375, "kuroko-no-basket", "multi-season extras")
    b.episodes(1, [1, 25], ["Basket - {n:02}.mkv"], "The Season 01 series video has the label {n:02}.")
    b.episodes(2, [1, 25], ["Season 02 - {n:02} ("],
               "Season 02 labels the local episode {n} before the overall number in parentheses.", "dual-numbering")
    b.episodes(3, [1, 25], ["Season 03 - {n:02} ("],
               "Season 03 gives local number {n} first. The separate 25.5 file uses a decimal.", "dual-numbering")
    b.episodes(None, [1, 12, 25], ["Basket - {n:02}.mkv", "Season 02 - {n:02} (", "Season 03 - {n:02} ("],
               "All three season folders contain a local episode {n}.")
    b.path("Season 01/NCED EP 25.mkv", basename=True)
    b.path("Season 02/NCED EP 25.mkv")
    b.path("25.5 (75.5)")

    b = batch(622611, "nana", "extras fractional")
    b.episodes(1, [11, 21, 36], ["S01E{n:02} ["],
               "S01E{n:02} is the full episode. Extras contains a separate {n}.5 video.")
    b.episodes(None, [4, 47], ["S01E{n:02} ["], "Episode {n} occurs once in the 47 main episodes.")
    b.path("(21.5)", basename=True)

    b = batch(363044, "to-be-hero", "multi-season extras")
    b.titles_at([1, 6, 12], "Season 1/{n:02} - ")
    b.episodes(2, [1, 2, 7], ["Season 2/{n:02} - "],
               "Only the main episode in Season 2 starts with {n:02}. The two specials start with Special.")
    b.episodes(None, [1, 2, 7], ["Season 1/{n:02} - ", "Season 2/{n:02} - "],
               "Both season folders have a main episode numbered {n:02}.")
    b.episodes(None, [12], ["Season 1/12 - "], "Only the first season reaches episode 12.")

    b = batch(704257, "land-of-the-lustrous", "dotted")
    b.episodes(1, [1, 6, 12], [".S01E{n:02}."], "The dotted label S01E{n:02} occurs once.")
    b.path("S01E07.", basename=True)

    b = batch(340612, "beastars", "multi-season")
    b.titles_at([1, 6, 12])
    b.episodes(2, [1, 12], ["S02E{n:02}-"], "The S02 folder and S02E{n:02} video label agree.")
    b.episodes(None, [1, 6, 12], ["S01E{n:02}-", "S02E{n:02}-"],
               "Both season directories include episode {n}.")

    b = batch(551124, "erased", "dotted")
    b.episodes(1, [1, 6, 12], ["2016.S01E{n:02}."], "S01E{n:02} appears between the year and the resolution.")
    b.path("S01E09.")

    b = batch(426651, "sakurasou", "extras")
    b.episodes(1, [1, 2, 24], ["S01E{n:02} "],
               "S01E{n:02} identifies one main episode. Extras contains opening and ending credits.")
    b.path("NCED 1 -", basename=True)

    b = batch(683148, "flcl")
    b.titles_at([1, 3, 6])
    b.path("S01E02", basename=True)

    b = batch(514320, "saiki", "multi-season extras")
    b.episodes(None, [1, 6, 24], ["Psi-nan_-_{n:02}_", "Psi-nan 2_-_{n:02}_"],
               "At least the original and second series use episode label {n:02}.")
    b.episodes(2, [1, 11, 24], ["Psi-nan 2_-_{n:02}_"],
               "The second series folder and video name both identify Psi-nan 2 episode {n}.")
    b.path("Kanketsu-hen_-_02_", basename=True)

    b = batch(547195, "kids-on-the-slope")
    b.episodes(None, [1, 5, 12], ["_Ep{n:02}_"], "The underscored release has one Ep{n:02} video.")
    b.path("_Ep08_", basename=True)

    web = batch(363330, "eighty-six", "subsplease revision continuous")
    web.episodes(None, [1, 11, 12, 23], [" - {n:02}v2 ("],
                 "86 belongs to the title. The batch numbers episodes 01v2 to 23v2 and includes {n:02}v2.")
    first = batch(343073, "eighty-six", "partial fractional")
    first.episodes(1, [1, 11], ["S01E{n:02}-"], "S01E{n:02} is a full episode. S01E11.5 is a separate special.")
    last = batch(375158, "eighty-six", "partial fractional")
    first.episodes(1, [12, 23], ["S01E{n:02}-"], "This part ends at 11 plus a special.", source=last)
    last.episodes(1, [12, 18, 21, 23], ["S01E{n:02}-"],
                  "Only one video has the integer label S01E{n:02}. The .5 entries are separate.")
    last.episodes(1, [1, 11], ["S01E{n:02}-"], "This part begins at S01E12.", source=first)
    last.path("S01E21.5-", basename=True)

    web = batch(364066, "vanitas", "subsplease revision continuous")
    web.episodes(None, [1, 12, 13, 24], [" - {n:02}v2 ("],
                 "The two parts share a continuous 01 to 24 sequence. One file has label {n:02}v2.")
    b = batch(485167, "vanitas", "multi-part extras")
    b.episodes(None, [1, 6, 12], ["Karte_-_{n:02}_", "Karte Part 2_-_{n:02}_"],
               "Part 2 restarts at 01. Both parts contain label {n:02}.")
    b.path("Karte Part 2_-_01_")
    b.path("A0064D07", source=web)

    web = batch(348381, "vivy", "subsplease revision")
    web.episodes(None, [1, 7, 13], [" - {n:02}v2 ("], "Each of the 13 videos has a distinct episode label including {n:02}v2.")
    disc = batch(345081, "vivy", "fractional")
    disc.episodes(1, [1, 13], ["S01E{n:02}-"],
                  "The main file has label S01E{n:02}. The S01E13.5 special is a different video.")
    disc.path("S01E13.5 ")
    web.path("S01E13-", source=disc)

    b = batch(311056, "sk8", "subsplease revision fractional")
    b.episodes(None, [1, 9, 10, 12], [" - {n:02}v2 ("],
               "The episode label {n:02}v2 is distinct from the title SK8 and the extra 09.5v2.")
    b.episodes(None, [2], [" - 02v3 ("], "The sole episode 02 has revision v3.")
    b.path("09.5v2", basename=True)
