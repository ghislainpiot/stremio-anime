use super::*;
use serde_json::json;
use std::fs;

fn journal(stamp: &str, video: &str, outcome: &str) -> String {
    json!({"timestamp":format!("2026-02-{stamp}.975Z"),
        "span":{"name":"stream_lookup","content_type":"series","video_id":video},
        "fields":{"event":"stream_lookup_completed","outcome":outcome},
        "spans":[{"request_id":"PRIVATE"}]})
    .to_string()
}
fn proxy(stamp: &str, video: &str, status: u16) -> String {
    format!(
        r#"192.0.2.1 - - [{stamp} +0100] "GET /stream/series/{video}.json?token=PRIVATE HTTP/2.0" {status} 72 "-" "PRIVATE""#
    )
}
fn records(root: &Path) {
    for id in ["tt10", "tt11"] {
        let series = json!({"meta":{"id":id,"name":"Example","tvdb_id":6,"videos":[
            {"id":format!("{id}:1:2"),"season":1,"episode":2,"tvdb_id":80,"released":"2026-01-15T19:00:00Z"}
        ]}});
        fs::write(root.join(format!("cinemeta-{id}.json")), series.to_string()).unwrap();
    }
    let guide = json!({"titles":{"en":"Part II"},"episodeCount":1,"mappings":{"anilist_id":12,"thetvdb_id":6},
        "episodes":{"1":{"episode":"1","tvdbId":80,"seasonNumber":1,"episodeNumber":2,"airDate":"2026-01-16"}}});
    fs::write(root.join("anilist-12.json"), guide.to_string()).unwrap();
}

#[test]
fn retries_and_case_aliases_cannot_weight_the_answers() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    records(root);
    let mut log = vec![
        journal("01T23:59:57", "tt10:1:2", "error"),
        journal("01T23:59:58", "tt10:1:2", "empty"),
        journal("02T00:05:01", "tt10:1:2", "found"),
        journal("03T00:00:01", "tt20:1:2", "found"),
        journal("03T00:00:02", "tt99:2:1", "found"),
        journal("03T01:00:00", "tt11:1:2", "found"),
    ];
    for method in ["HEAD", "GET", "GET"] {
        log.push(json!({"fields":{"event":"playback_ready"},"spans":[{"name":"http_request","method":method},
          {"name":"playback_release","release_title":"PRIVATE","show_slug":"PRIVATE"}]}).to_string());
    }
    let access = [
        proxy("02/Feb/2026:00:59:57", "tt10%3A1%3A2", 500),
        proxy("02/Feb/2026:00:59:58", "tt10:1:2", 200),
        proxy("02/Feb/2026:01:05:01", "tt10:1:2", 200),
        proxy("03/Feb/2026:01:00:02", "tt99:2:1", 200),
        proxy("03/Feb/2026:01:00:03", "tt10:1:2", 499),
        proxy("03/Feb/2026:02:00:00", "tt11:1:2", 200),
    ];
    let pool = || Selection::Pool {
        tvdb: 6,
        guides: vec![12],
    };
    let lookup = HashMap::from([
        ("tt10".into(), pool()),
        ("tt11".into(), pool()),
        ("tt99".into(), Selection::Reserved),
    ]);
    let run = |name: &str, n: usize| {
        let (keys, audit) =
            select(log.join("\n").as_bytes(), access[..n].join("\n").as_bytes()).unwrap();
        let out = root.join(name).join("observed");
        assert_eq!(
            write(keys, audit, &lookup, Cache::new(root, false).unwrap(), &out).unwrap(),
            1
        );
        out
    };
    let once = run("once", 1);
    let repeated = run("again", 5);
    let alias = run("alias", 6);
    for file in ["inputs.jsonl", "judgments.jsonl", "manifest.json"] {
        let raw = pack::read(once.join(file)).unwrap();
        assert_eq!(raw, pack::read(repeated.join(file)).unwrap());
        assert_eq!(raw, pack::read(alias.join(file)).unwrap());
    }
    assert_eq!(
        pack::read(once.join("sources.sha256")).unwrap(),
        pack::read(repeated.join("sources.sha256")).unwrap()
    );
    let audit: Value = pack::load(alias.join("audit.json")).unwrap();
    assert_eq!(audit["GET playback_ready"], 2);
    assert_eq!(audit["distinct SubsPlease titles at GET playback_ready"], 1);
    assert_eq!(audit["duplicate episode aliases"], 1);
    assert_eq!(audit["episodes reserved for evaluation"], 1);
    assert_eq!(audit["requests without a matching completion"], 1);
    let label: Value = pack::load(alias.join("judgments.jsonl")).unwrap();
    assert_eq!(label["tags"], json!(["number-offset", "date-shift"]));
    let manifest: Value = pack::load(alias.join("manifest.json")).unwrap();
    assert_eq!(manifest["private"], true);
    for entry in fs::read_dir(alias).unwrap() {
        let text = fs::read_to_string(entry.unwrap().path()).unwrap();
        for private in [
            "192.0.2.1",
            "PRIVATE",
            "tt99",
            "2026-02-",
            "/stream/",
            "frequency",
        ] {
            assert!(!text.contains(private));
        }
    }
}

#[test]
fn same_second_repeats_collapse_but_status_must_match() {
    let line = journal("01T23:59:57", "tt10:1:2", "found");
    let log = format!("{line}\n{line}");
    let request = |status| proxy("02/Feb/2026:00:59:57", "tt10:1:2", status);
    let dup = format!("{}\n{}", request(200), request(200));
    let (ids, _) = select(log.as_bytes(), dup.as_bytes()).unwrap();
    assert_eq!(ids["tt10"], BTreeSet::from([(1, 2)]));
    assert!(
        select(log.as_bytes(), request(500).as_bytes())
            .unwrap()
            .0
            .is_empty()
    );
}

#[test]
fn independent_keys_must_select_the_same_single_entry() {
    let tmp = tempfile::tempdir().unwrap();
    records(tmp.path());
    let mut cache = Cache::new(tmp.path(), false).unwrap();
    let data: Response = pack::load(tmp.path().join("cinemeta-tt10.json")).unwrap();
    let mut candidate = |id: &str, episode, external| {
        let mut c = Guide::load(&mut cache, 12)
            .unwrap()
            .episodes
            .remove(&1)
            .unwrap();
        c.id = id.to_owned();
        c.episode = Some(episode);
        c.tvdb_id = Some(external);
        c
    };
    let a = candidate("a", 3, 80);
    let b = candidate("b", 2, 81);
    let c = candidate("c", 2, 80);
    for pair in [[&a, &b], [&a, &c], [&b, &c]] {
        assert!(verify(&data.meta, 1, 2, &pair).unwrap().is_none());
    }
}

#[test]
fn reserve_the_whole_series_if_a_different_season_is_held_out() {
    let map: Crosswalk = serde_json::from_value(json!({
        "1":{"type":"TV","tvdb_id":6,"season":{"tvdb":1},"imdb_id":["tt10"]},
        "2":{"type":"TV","tvdb_id":6,"season":{"tvdb":2},"mal_id":20}
    }))
    .unwrap();
    assert!(matches!(
        index(&map, &HashSet::from([Id::Mal(20)]))["tt10"],
        Selection::Reserved
    ));
    assert!(
        matches!(&index(&map,&HashSet::new())["tt10"],Selection::Pool{tvdb:6,guides} if guides==&[1,2])
    );
}
