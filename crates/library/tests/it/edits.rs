//! Ratings, tags, titles, deletion and lineage.

use superimage_core::{ImageId, LibraryImage, LibraryQuery};

use crate::{Fixture, add, record};

fn found(library: &Fixture, query: LibraryQuery) -> Vec<ImageId> {
    library.search(&query).unwrap().images.iter().map(|image| image.id).collect()
}

fn text(text: &str) -> LibraryQuery {
    LibraryQuery { text: text.to_owned(), ..LibraryQuery::default() }
}

fn tags(list: &[&str]) -> Vec<String> {
    list.iter().map(|tag| (*tag).to_owned()).collect()
}

#[test]
fn tag_edits_are_normalised_counted_and_keep_search_in_sync() {
    let library = Fixture::fresh();
    let a = add(&library, LibraryImage { created_at: 1, ..record("harbour at dusk") });
    let b = add(&library, LibraryImage { created_at: 2, ..record("mountain lake") });

    library.set_tags(a.id, &tags(&["  Golden   Hour ", "GOLDEN HOUR", "Fox", "   "])).unwrap();
    assert_eq!(library.get(a.id).unwrap().unwrap().tags, tags(&["golden hour", "fox"]));
    assert_eq!(found(&library, text("golden")), vec![a.id], "the full-text index follows tag edits");
    assert_eq!(found(&library, LibraryQuery { tag: Some("Golden Hour".into()), ..LibraryQuery::default() }), vec![a.id]);

    assert_eq!(library.add_tags(&[a.id, b.id], &tags(&["Sunset", "fox"])).unwrap(), 2);
    assert_eq!(library.add_tags(&[a.id, b.id], &tags(&["sunset"])).unwrap(), 0, "nothing new: nothing changed");
    assert_eq!(library.get(b.id).unwrap().unwrap().tags, tags(&["sunset", "fox"]));
    assert_eq!(library.remove_tags(&[a.id, b.id], &tags(&["GOLDEN  hour"])).unwrap(), 1);
    assert!(found(&library, text("golden")).is_empty(), "a removed tag is no longer found");
    assert_eq!(found(&library, text("sunset")), vec![b.id, a.id]);
    assert_eq!(library.all_tags().unwrap(), vec![("fox".to_owned(), 2), ("sunset".to_owned(), 2)]);

    library.set_title(b.id, "Alpine Mirror").unwrap();
    library.set_notes(a.id, "printed for the hallway").unwrap();
    assert_eq!(found(&library, text("alpine")), vec![b.id]);
    assert_eq!(found(&library, text("hallway")), vec![a.id]);
    library.set_title(b.id, "").unwrap();
    assert!(found(&library, text("alpine")).is_empty());
    assert!(library.set_title(ImageId(999), "x").is_err());

    assert_eq!(library.set_rating(&[a.id, b.id], 9).unwrap(), 2);
    assert_eq!(library.get(a.id).unwrap().unwrap().rating, 5, "ratings are clamped to 5");
    assert_eq!(library.set_rating(&[a.id, b.id], 5).unwrap(), 0, "only real changes are counted");
    assert_eq!(library.set_favorite(&[b.id, ImageId(999)], true).unwrap(), 1);
}

#[test]
fn deleting_clears_the_parent_of_children_and_removes_files_when_asked() {
    let library = Fixture::fresh();
    let parent = add(&library, record("original"));
    let child = add(&library, LibraryImage { parent_id: Some(parent.id), ..record("upscaled") });
    let kept = add(&library, record("kept on disk"));
    let (parent_file, parent_thumb) = (library.file_path(&parent), library.thumb_path(&parent));
    assert!(parent_file.is_file() && parent_thumb.is_file());

    assert_eq!(library.delete(&[parent.id], true).unwrap(), 1);
    assert!(!parent_file.exists() && !parent_thumb.exists());
    assert_eq!(library.get(parent.id).unwrap(), None);
    let child = library.get(child.id).unwrap().unwrap();
    assert_eq!(child.parent_id, None);
    assert!(library.file_path(&child).is_file(), "children keep their files");
    assert!(found(&library, text("original")).is_empty(), "deleted entries leave the full-text index");

    assert_eq!(library.delete(&[kept.id, ImageId(999)], false).unwrap(), 1);
    assert!(library.file_path(&kept).is_file(), "without delete_files the file stays");
    assert_eq!(library.delete(&[], true).unwrap(), 0);
}

#[test]
fn lineage_is_ancestors_then_the_image_then_descendants_breadth_first() {
    let library = Fixture::fresh();
    let made =
        |prompt: &str, at: i64, parent: Option<ImageId>| add(&library, LibraryImage { created_at: at, parent_id: parent, ..record(prompt) }).id;
    let a = made("a", 1, None);
    let b = made("b", 2, Some(a));
    let c = made("c", 3, Some(a));
    let d = made("d", 4, Some(b));
    let e = made("e", 5, Some(d));
    let f = made("f", 6, Some(c));
    let family = |id: ImageId| library.lineage(id).unwrap().iter().map(|image| image.id).collect::<Vec<_>>();

    assert_eq!(family(a), vec![a, b, c, d, f, e], "children, then grandchildren, then great-grandchildren");
    assert_eq!(family(b), vec![a, b, d, e]);
    assert_eq!(family(e), vec![a, b, d, e]);
    assert!(library.lineage(ImageId(999)).is_err());

    // A loop can only come from an edited database; it must not hang or repeat entries.
    let conn = rusqlite::Connection::open(library.dir.database()).unwrap();
    conn.execute("UPDATE images SET parent_id = ?1 WHERE id = ?2", [e.0, a.0]).unwrap();
    drop(conn);
    let looped = family(b);
    let mut unique = looped.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), looped.len(), "{looped:?}");
    assert!(looped.contains(&b) && looped.contains(&a) && looped.contains(&e));
}

#[test]
fn a_deleted_pictures_number_is_never_given_to_another_one() {
    let library = Fixture::fresh();
    let first = add(&library, record("first"));
    let newest = add(&library, record("newest"));
    library.delete(&[newest.id], false).unwrap();
    let next = add(&library, record("next"));
    assert!(next.id > newest.id, "#{} after #{} was deleted", next.id, newest.id);
    library.delete(&[first.id, next.id], false).unwrap();
    assert!(add(&library, record("after all were deleted")).id > next.id);
}
