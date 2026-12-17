//! Reproduce the two regression packs from their original catalog snapshot.
use crate::pack::{Case, Catalog, Judgment, Outcome, Pack, key, new_dir, pinned};
use anime_benchmark::{self as protocol, Input};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::{collections::HashMap, path::Path, slice};

#[derive(Deserialize)]
struct Golden {
    cases: Vec<Work>,
}
#[derive(Deserialize)]
struct Work {
    id: String,
    tags: Vec<String>,
    note: String,
    cards: Vec<Card>,
}
#[derive(Deserialize)]
struct Card {
    id: String,
    name: String,
    content_type: String,
    entries: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    id: String,
    queries: Vec<String>,
}
#[derive(Deserialize)]
struct Evidence {
    sources: Vec<Source>,
}
#[derive(Deserialize)]
struct Source {
    anilist_id: u64,
    title: Title,
    year: u16,
    format: String,
    relations: Vec<Relation>,
}
#[derive(Deserialize)]
struct Title {
    romaji: String,
}
#[derive(Deserialize)]
struct Relation {
    anilist_id: u64,
    #[serde(rename = "type")]
    kind: String,
}

pub(crate) fn build(source: &Path, output: &Path) -> Result<()> {
    let golden: Golden = serde_json::from_slice(&pinned(
        source.join("golden.json"),
        "c6de04085c61c08d1c0211ff95515bc05de23f54e2843fc17ee63f4e6f61b4df",
    )?)?;
    let evidence: Evidence = serde_json::from_slice(&pinned(
        source.join("evidence.json"),
        "789f83f01ea0fa745c133a9b1f036f5984e0500e1c635b96e1bb84091ebaca54",
    )?)?;
    let sources: HashMap<_, _> = evidence
        .sources
        .into_iter()
        .map(|e| (format!("anilist:{}", e.anilist_id), e))
        .collect();
    let mut search = Pack::new("search", "regression");
    let mut grouping = Pack::new("grouping", "regression");
    let mut cards = vec![];
    for work in golden.cases {
        let ids: HashMap<_, _> = work
            .cards
            .iter()
            .flat_map(|c| &c.entries)
            .map(|e| (&e.id, key(&format!("entry:{}", e.id))))
            .collect();
        let mut groups = vec![];
        for card in &work.cards {
            let kind = &card.content_type;
            let item = key(&card.id);
            cards.push(protocol::Title {
                id: item.clone(),
                titles: vec![card.name.clone()],
                media_type: Some(kind.clone()),
            });
            groups.push(card.entries.iter().map(|e| &ids[&e.id]).collect::<Vec<_>>());
            for entry in &card.entries {
                for query in &entry.queries {
                    let id = key(&format!("{kind}\n{query}"));
                    let tag = if query == &card.name {
                        "exact"
                    } else {
                        "alternate"
                    };
                    let reason = format!(
                        "Streamline assigns {} to the {kind} card {}.",
                        entry.id, card.id
                    );
                    search.cases.push(Case::new(
                        id,
                        Input::Search {
                            query: query.clone(),
                            media_type: Some(kind.clone()),
                        },
                        Judgment {
                            outcome: Outcome::Search {
                                acceptable: slice::from_ref(&item),
                            },
                            group: &work.id,
                            tags: [tag, kind],
                            reason: &reason,
                            related: None,
                        },
                    )?);
                }
            }
        }
        let mut entries = vec![];
        for (name, id) in &ids {
            let row = sources.get(*name).context("missing catalog evidence")?;
            let relations: Vec<_> = row
                .relations
                .iter()
                .filter_map(|r| {
                    let other = ids.get(&format!("anilist:{}", r.anilist_id))?;
                    Some(protocol::Relation {
                        id: other.clone(),
                        kind: r.kind.clone(),
                    })
                })
                .collect();
            entries.push(protocol::Entry {
                id: id.clone(),
                title: row.title.romaji.clone(),
                year: row.year,
                format: row.format.clone(),
                relations,
            });
        }
        entries.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        let id = key(&format!("group:{}", work.id));
        grouping.cases.push(Case::new(
            id,
            Input::Grouping { entries },
            Judgment {
                outcome: Outcome::Groups { groups },
                group: &work.id,
                tags: work.tags,
                reason: &work.note,
                related: None,
            },
        )?);
    }
    // The query-independent historical control depends on the original catalog order.
    cards.sort_by(|a, b| a.titles[0].cmp(&b.titles[0]));
    search.catalog = Some(Catalog::Inline(cards));
    new_dir(output)?;
    search.write(&output.join("streamline"))?;
    grouping.write(&output.join("grouping"))
}
