//! Full-text search, filters, sorting and paging.

use superimage_core::library::{GridRef, SortOrder};
use superimage_core::{ImageId, LibraryImage, LibraryQuery, MediaKind, RemoteId};

use crate::{Fixture, add, record};

fn ids(images: &[LibraryImage]) -> Vec<ImageId> {
    images.iter().map(|image| image.id).collect()
}

fn text(library: &Fixture, text: &str) -> Vec<ImageId> {
    ids(&library.search(&LibraryQuery { text: text.to_owned(), ..LibraryQuery::default() }).unwrap().images)
}

#[test]
fn hostile_search_text_never_errors_and_still_finds_the_words() {
    let library = Fixture::fresh();
    let fox = add(&library, LibraryImage { title: "Winter morning".into(), ..record("a red fox in the snow") });
    let cat = add(&library, record("a black cat on a roof"));
    let dessert = add(&library, record("Crème brûlée dessert"));
    let kanji = add(&library, record("猫 sleeping"));
    let both = add(&library, LibraryImage { model_title: "Fluxy".into(), ..record("fox and cat together") });

    let hostile = [
        "\"",
        "\"\"",
        "*",
        "AND",
        "OR",
        "NOT",
        "(",
        ")",
        "NEAR(",
        "NEAR(fox cat, 2)",
        "fox\"",
        "\"fox",
        "fox AND",
        "AND fox",
        "fox*",
        "(fox",
        "-fox",
        "fox -cat",
        "a:b",
        "prompt:fox",
        "^fox",
        "{fox}",
        "fox + cat",
        "''",
        "\\",
        "\0fox",
        "🦊",
        "größer",
        "猫",
        "    ",
        "",
    ];
    for input in hostile {
        let result = library.search(&LibraryQuery { text: input.to_owned(), sort: SortOrder::Relevance, ..LibraryQuery::default() });
        assert!(result.is_ok(), "{input:?}: {result:?}");
    }

    let mut foxes = vec![fox.id, both.id];
    foxes.sort();
    for input in ["fox\"", "(fox", "\"fox", "fox*", "FOX", "fo", "-fox", "fox)"] {
        let mut found = text(&library, input);
        found.sort();
        assert_eq!(found, foxes, "{input:?}");
    }
    assert_eq!(text(&library, "fox cat"), vec![both.id], "words are ANDed");
    assert!(text(&library, "NEAR(fox").is_empty(), "one typed word is one phrase: \"near fox\" appears nowhere");
    assert_eq!(text(&library, "creme"), vec![dessert.id], "diacritics are ignored");
    assert_eq!(text(&library, "猫"), vec![kanji.id]);
    assert_eq!(text(&library, "winter"), vec![fox.id], "titles are searched");
    assert_eq!(text(&library, "fluxy"), vec![both.id], "model titles are searched");
    assert_eq!(text(&library, "roof"), vec![cat.id]);
    assert_eq!(text(&library, "fox AND"), vec![both.id], "AND is a word (here the prefix of \"and\"), not an operator");
    // Only punctuation is no text filter at all, like an empty box.
    assert_eq!(text(&library, "*").len(), 5);
}

#[test]
fn every_filter_narrows_and_total_counts_all_matches() {
    let library = Fixture::fresh();
    let grid = GridRef { id: "g1".into(), ..GridRef::default() };
    let base = |prompt: &str, at: i64| LibraryImage { created_at: at, ..record(prompt) };
    let a = add(&library, LibraryImage { model_id: Some(RemoteId::from("m1")), rating: 2, ..base("castle one", 1_000) });
    let b = add(&library, LibraryImage { model_id: Some(RemoteId::from("m2")), favorite: true, rating: 5, ..base("castle two", 2_000) });
    let c =
        add(&library, LibraryImage { kind: MediaKind::Upscaled, parent_id: Some(a.id), tags: vec!["Night".into()], ..base("castle three", 3_000) });
    let d = add(
        &library,
        LibraryImage { folder_id: Some(RemoteId::from("f9")), grid: Some(grid.clone()), rating: 4, ..base("castle castle castle", 4_000) },
    );
    let e = add(&library, LibraryImage { kind: MediaKind::Edited, grid: Some(grid), ..base("a quiet lake", 5_000) });

    let search = |query: LibraryQuery| library.search(&query).unwrap();
    let only = |query: LibraryQuery| ids(&search(query).images);
    let all = LibraryQuery::default();

    assert_eq!(only(all.clone()), vec![e.id, d.id, c.id, b.id, a.id], "newest first by default");
    assert_eq!(only(LibraryQuery { sort: SortOrder::Oldest, ..all.clone() }), vec![a.id, b.id, c.id, d.id, e.id]);
    assert_eq!(only(LibraryQuery { sort: SortOrder::Rating, ..all.clone() }), vec![b.id, d.id, a.id, e.id, c.id]);
    assert_eq!(only(LibraryQuery { sort: SortOrder::Relevance, ..all.clone() }), vec![e.id, d.id, c.id, b.id, a.id], "no text: newest");
    let relevant = only(LibraryQuery { text: "castle".into(), sort: SortOrder::Relevance, ..all.clone() });
    assert_eq!(relevant.first(), Some(&d.id), "the prompt with the word three times ranks first");
    assert_eq!(relevant.len(), 4);

    assert_eq!(only(LibraryQuery { model_id: Some(RemoteId::from("m2")), ..all.clone() }), vec![b.id]);
    assert_eq!(only(LibraryQuery { kinds: vec![MediaKind::Upscaled, MediaKind::Edited], ..all.clone() }), vec![e.id, c.id]);
    assert_eq!(only(LibraryQuery { min_rating: 4, ..all.clone() }), vec![d.id, b.id]);
    assert_eq!(only(LibraryQuery { favorites_only: true, ..all.clone() }), vec![b.id]);
    assert_eq!(only(LibraryQuery { tag: Some("  NIGHT ".into()), ..all.clone() }), vec![c.id], "the tag filter is normalised too");
    assert_eq!(only(LibraryQuery { since: Some(2_000), until: Some(4_000), ..all.clone() }), vec![d.id, c.id, b.id], "inclusive");
    assert_eq!(only(LibraryQuery { folder_id: Some(RemoteId::from("f9")), ..all.clone() }), vec![d.id]);
    assert_eq!(only(LibraryQuery { grid_id: Some("g1".into()), ..all.clone() }), vec![e.id, d.id]);
    assert_eq!(only(LibraryQuery { parent_id: Some(a.id), ..all.clone() }), vec![c.id]);
    assert_eq!(only(LibraryQuery { text: "castle".into(), min_rating: 3, ..all.clone() }), vec![d.id, b.id], "filters combine with text");

    let page = search(LibraryQuery { limit: 2, offset: 1, ..all.clone() });
    assert_eq!(ids(&page.images), vec![d.id, c.id]);
    assert_eq!(page.total, 5, "total counts every match, not the page");
    let page = search(LibraryQuery { text: "castle".into(), limit: 1, ..all });
    assert_eq!(page.total, 4);
    assert_eq!(page.images.len(), 1);

    assert_eq!(ids(&library.get_many(&[c.id, a.id, ImageId(999), e.id]).unwrap()), vec![c.id, a.id, e.id], "requested order, missing left out");
    assert_eq!(library.latest_id().unwrap(), Some(e.id));
}

#[test]
fn remote_ids_find_their_entry() {
    let library = Fixture::fresh();
    add(&library, record("first"));
    let remote = add(&library, LibraryImage { remote_id: Some(RemoteId::from("pw77ym1w")), ..record("from the API") });
    assert_eq!(library.by_remote_id(&RemoteId::from("pw77ym1w")).unwrap().map(|image| image.id), Some(remote.id));
    assert_eq!(library.by_remote_id(&RemoteId::from("other")).unwrap(), None);
    assert_eq!(library.by_remote_id(&RemoteId::default()).unwrap(), None);
}
