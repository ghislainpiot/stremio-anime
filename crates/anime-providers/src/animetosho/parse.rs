use super::{
    Aid, Cursor, Detail, Eid, Error, Magnet, Page, Query, Release, ReleaseId, Result, Series, Url,
    conflicts, files,
};
use scraper::{Html, Selector, element_ref::ElementRef};
use serde_json::Value;
use std::num::NonZeroU64;
use std::sync::Arc;
use tokio::time::Instant;
pub(super) struct SeriesPage {
    pub series: Vec<Series>,
    pub next_page: Option<u32>,
}

fn release(row: &Value) -> Result<Release> {
    let id = ReleaseId(
        row["id"]
            .as_u64()
            .and_then(|v| v.try_into().ok())
            .ok_or(Error::InvalidResponse)?,
    );
    let title = row["title"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::InvalidResponse)?
        .to_owned();
    let hash = row["info_hash"].as_str().filter(|s| !s.is_empty());
    let magnet: Magnet = match row["magnet_uri"].as_str().filter(|s| !s.is_empty()) {
        Some(value) => value.parse(),
        None => format!(
            "magnet:?xt=urn:btih:{}",
            hash.ok_or(Error::InvalidResponse)?
        )
        .parse(),
    }
    .map_err(|_| Error::InvalidResponse)?;
    if let Some(value) = hash
        && magnet.hash() != value.parse().map_err(|_| Error::Conflict)?
    {
        return Err(Error::Conflict);
    }
    let aid = row["anidb_aid"]
        .as_u64()
        .and_then(|v| v.try_into().ok())
        .map(Aid);
    let eid = row["anidb_eid"]
        .as_u64()
        .and_then(|v| v.try_into().ok())
        .map(Eid);
    Ok(Release {
        id,
        title,
        magnet,
        aid,
        eid,
        files: row["num_files"].as_u64().and_then(|v| v.try_into().ok()),
        bytes: row["total_size"].as_u64(),
        seeders: row["seeders"].as_u64().and_then(|v| v.try_into().ok()),
        seadex: row["is_seadex"].as_bool().unwrap_or_default(),
    })
}
pub(super) fn page(body: &[u8], query: Query, page: u32, generation: u64) -> Result<Page> {
    let data: Vec<Value> = serde_json::from_slice(body).map_err(|_| Error::InvalidResponse)?;
    let mut rows = vec![];
    for item in &data {
        if let Ok(row) = release(item)
            && !conflicts(Some(query.aid), row.aid)
            && !conflicts(query.eid, row.eid)
        {
            rows.push(Arc::new(row))
        }
    }
    if !data.is_empty() && rows.is_empty() {
        return Err(Error::InvalidResponse);
    }
    let next = if data.len() >= 75 {
        Some(Cursor {
            query,
            page: page.checked_add(1).ok_or(Error::TooLarge)?,
            generation,
        })
    } else {
        None
    };
    Ok(Page {
        next,
        rejected: data.len() - rows.len(),
        rows,
        generation,
    })
}
pub(super) fn detail(body: &[u8], id: ReleaseId) -> Result<Detail> {
    let v: Value = serde_json::from_slice(body).map_err(|_| Error::InvalidResponse)?;
    if v["error"] == "Torrent not found" || v["deleted"] == true {
        return Err(Error::Missing);
    }
    if v["deleted"] != false {
        return Err(Error::InvalidResponse);
    }
    let release = release(&v)?;
    if release.id != id {
        return Err(Error::Conflict);
    }
    let batch = v["is_batch"].as_bool().ok_or(Error::InvalidResponse)?;
    let metadata = v["torrent_url"].as_str().and_then(|s| s.parse().ok());
    let reported = v["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(files::reported)
        .collect();
    Ok(Detail {
        release,
        batch,
        reported,
        metadata,
        fetched: Instant::now(),
    })
}
pub(super) fn archive_page(
    body: &[u8],
    response_url: &Url,
    requested_page: u32,
) -> Result<SeriesPage> {
    let html = str::from_utf8(body).map_err(|_| Error::InvalidResponse)?;
    let document = Html::parse_document(html);
    let content = selector("#content");
    if document.select(&content).next().is_none() {
        return Err(Error::InvalidResponse);
    }

    let entries = selector(".home_list_entry");
    let unsorted = selector("a[href='/series/unsorted'] strong");
    let mut series = Vec::new();
    for entry in document.select(&entries) {
        // The unsorted bucket groups uploads without an AniDB series ID.
        if entry.select(&unsorted).next().is_some() {
            continue;
        }
        series.push(parse_series_entry(entry, response_url).ok_or(Error::InvalidResponse)?);
    }

    let pagination = selector(".home_list_pagination a");
    let mut next_page = None;
    for link in document.select(&pagination) {
        let label = text(link);
        if !label.contains("Older Entries") {
            continue;
        }
        let href = link.value().attr("href").ok_or(Error::InvalidResponse)?;
        let next_url = response_url
            .join(href)
            .map_err(|_| Error::InvalidResponse)?;
        let page = next_url
            .query_pairs()
            .find(|(key, _)| key == "page")
            .and_then(|(_, value)| value.parse::<u32>().ok())
            .filter(|page| *page > requested_page)
            .ok_or(Error::InvalidResponse)?;
        next_page = Some(page);
        break;
    }

    if series.is_empty() && next_page.is_some() {
        return Err(Error::InvalidResponse);
    }
    Ok(SeriesPage { series, next_page })
}

fn parse_series_entry(entry: ElementRef<'_>, base_url: &Url) -> Option<Series> {
    let links = selector("a[href^='/series/']");
    let link = entry
        .select(&links)
        .find(|link| link.select(&selector("strong")).next().is_some())?;
    let href = link.value().attr("href")?;
    let aid = href
        .strip_prefix("/series/")?
        .parse::<NonZeroU64>()
        .ok()
        .map(Aid)?;
    let title = text(link);
    if title.is_empty() {
        return None;
    }
    Some(Series {
        aid,
        title,
        aliases: Vec::new(),
        poster: poster(entry, base_url),
    })
}

pub(super) fn series(body: &[u8], response_url: &Url, aid: Aid) -> Result<Series> {
    let html = str::from_utf8(body).map_err(|_| Error::InvalidResponse)?;
    let document = Html::parse_document(html);
    if document.select(&selector("#content")).next().is_none() {
        return Err(Error::InvalidResponse);
    }
    let title = document
        .select(&selector("#title_desc h2#title"))
        .next()
        .map(text)
        .filter(|title| !title.is_empty())
        .ok_or(Error::InvalidResponse)?;
    let aliases = document
        .select(&selector("#title_desc h2#title + div"))
        .map(text)
        .filter(|alias| !alias.is_empty() && alias != &title)
        .collect();
    let poster = document
        .select(&selector("img[alt='[series image]']"))
        .next()
        .and_then(|image| poster_url(image, response_url));
    Ok(Series {
        aid,
        title,
        aliases,
        poster,
    })
}

fn poster(entry: ElementRef<'_>, base_url: &Url) -> Option<String> {
    entry
        .select(&selector("img"))
        .next()
        .and_then(|image| poster_url(image, base_url))
}

fn poster_url(image: ElementRef<'_>, base_url: &Url) -> Option<String> {
    let source = image
        .value()
        .attr("srcset")
        .and_then(|value| {
            value
                .split(',')
                .filter_map(|part| part.split_whitespace().next())
                .next_back()
        })
        .or_else(|| image.value().attr("src"))?;
    let source = source.trim();
    if source.is_empty() {
        return None;
    }
    let url = base_url.join(source).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.to_string())
}

fn text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn selector(value: &str) -> Selector {
    Selector::parse(value).expect("static Anime Tosho selector is valid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::{collection::vec, prelude::*};
    use serde_json::json;

    proptest! {
        #[test]
        fn filtering_preserves_order_and_raw_continuation(ids in vec(0u64..10, 68..82)) {
            let input:Vec<_>=ids.iter().map(|n|json!({
                "id":n,"title":"row","anidb_aid":if n%2==0{1}else{2},
                "info_hash":"0123456789012345678901234567890123456789"
            })).collect();
            let query=Query{aid:Aid(NonZeroU64::MIN),eid:None};
            let result=page(&serde_json::to_vec(&input).unwrap(),query,1,1);
            let expected:Vec<_>=ids.iter().copied().filter(|n|*n>0&&n%2==0).collect();
            if expected.is_empty(){prop_assert!(result.is_err())}
            else{
                let page=result.unwrap();
                prop_assert_eq!(page.next.is_some(),ids.len()>=75);
                prop_assert_eq!(page.rejected,ids.len()-expected.len());
                prop_assert_eq!(page.rows.iter().map(|r|r.id.0.get()).collect::<Vec<_>>(),expected);
            }
        }
    }
}
