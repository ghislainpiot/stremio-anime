use anime_providers::subsplease::{Download, Inventory, Slug};
use data_encoding::BASE64URL_NOPAD;
use std::cmp::Reverse;
use std::{collections::BTreeSet, num::NonZeroU32};

pub(crate) fn encode(slug: &Slug) -> String {
    BASE64URL_NOPAD.encode(slug.as_str().as_bytes())
}
pub(crate) fn decode(s: &str) -> Option<Slug> {
    if s.len() > 340 {
        return None;
    }
    String::from_utf8(BASE64URL_NOPAD.decode(s.as_bytes()).ok()?)
        .ok()?
        .parse()
        .ok()
}
fn number(label: &str) -> Option<NonZeroU32> {
    let digits = label.trim();
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}
pub(crate) fn numbers(inventory: &Inventory) -> BTreeSet<NonZeroU32> {
    inventory
        .releases
        .iter()
        .filter_map(|r| number(&r.label))
        .collect()
}

#[derive(Clone)]
pub(crate) struct Episode {
    pub(crate) slug: Slug,
    pub(crate) number: NonZeroU32,
}
impl Episode {
    pub(crate) fn parse(id: &str) -> Option<Self> {
        let (slug, label) = id.strip_prefix("sp:")?.split_once(':')?;
        let number = number(label)?;
        if number.to_string() != label {
            return None;
        }
        Some(Self {
            slug: decode(slug)?,
            number,
        })
    }

    pub(crate) fn choices<'a>(&self, inventory: &'a Inventory) -> Vec<(&'a str, &'a Download)> {
        let mut rows: Vec<_> = inventory
            .releases
            .iter()
            .filter(|r| number(&r.label) == Some(self.number))
            .flat_map(|r| r.downloads.iter().map(|d| (r.title.as_str(), d)))
            .collect();
        rows.sort_unstable_by_key(|(title, d)| (d.magnet.hash(), *title));
        // A hash with conflicting qualities cannot identify a safe choice.
        let mut choices: Vec<_> = rows
            .chunk_by(|a, b| a.1.magnet.hash() == b.1.magnet.hash())
            .filter(|group| {
                group
                    .iter()
                    .all(|(_, d)| d.resolution == group[0].1.resolution)
            })
            .map(|group| group[0])
            .collect();
        choices.sort_by_key(|(title, d)| {
            (
                Reverse(d.resolution.parse::<u32>().ok()),
                d.resolution.as_str(),
                *title,
            )
        });
        choices
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anime_providers::subsplease::Release;
    use debrid::InfoHash;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn video_ids_are_canonical(name in "[a-z0-9:日_-]{1,80}", n in 1..=u32::MAX) {
            let slug: Slug = name.parse().unwrap();
            let key = encode(&slug);
            let id = format!("sp:{key}:{n}");
            let parsed = Episode::parse(&id).unwrap();
            prop_assert_eq!(parsed.slug, slug);
            prop_assert_eq!(parsed.number.get(), n);
            prop_assert_eq!(number(&format!("0{n}")), Some(parsed.number));
            for invalid in [
                format!("sp:{key}:0{n}"), format!("sp:{key}=:{n}"),
                format!("sp:{key}/{n}"), format!("{id}:3"), format!("{id}.5"),
                format!("sp:{key}:0"), format!("sp:{key}:{}", u64::from(n)+u64::from(u32::MAX)),
            ] {
                prop_assert!(Episode::parse(&invalid).is_none(), "accepted {}", invalid);
            }
        }

        #[test]
        fn revisions_are_stable(
            hashes in prop::collection::btree_set(1u8..254, 2..12)
                .prop_map(Vec::from_iter).prop_shuffle(),
            labels in prop::collection::vec(1u32..20, 1..20),
        ) {
            let episode = Episode { slug: "show".parse().unwrap(), number: NonZeroU32::MIN };
            let release = |n: u32, hash: u8, resolution: &str| Release {
                label: format!("{n:02}"), title: "Show".into(),
                downloads: vec![Download {
                    resolution: resolution.into(),
                    magnet: format!("magnet:?xt=urn:btih:{hash:040x}").parse().unwrap(),
                }],
            };
            let mut releases: Vec<_> = hashes.iter().map(|&h| release(1,h,"720")).collect();
            releases.push(release(1,hashes[0],"720"));
            releases.push(release(1,0,"720"));
            releases.push(release(1,0,"1080"));
            releases.extend(labels.iter().map(|n| release(n+1,255,"480")));
            releases.push(release(1,254,"1080"));
            let inventory = Inventory { releases, rejected: 0, batches: None };
            let mut expected_numbers: Vec<_> = labels.iter().map(|n| n + 1).collect();
            expected_numbers.push(1);
            expected_numbers.sort_unstable();
            expected_numbers.dedup();
            let actual: Vec<_> = numbers(&inventory).into_iter().map(NonZeroU32::get).collect();
            prop_assert_eq!(actual, expected_numbers);
            let mut expected = hashes;
            expected.sort_unstable();
            expected.insert(0, 254);
            let choices = episode.choices(&inventory);
            prop_assert_eq!(choices.len(), expected.len());
            for ((_, d), h) in choices.iter().zip(expected) {
                let hash: InfoHash = format!("{h:040x}").parse().unwrap();
                prop_assert!(d.magnet.hash() == hash);
            }
        }
    }
}
