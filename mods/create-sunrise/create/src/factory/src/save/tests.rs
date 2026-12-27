use super::*;
use crate::journal::{Record, RemoveReason};
use crate::{Dir, ItemId, ItemView, LineId, Uid};

fn item(key: &str, count: u8, pos: f32) -> SavedItem {
    SavedItem {
        key: key.to_owned(),
        count,
        pos,
        side: 0.0,
        locked: false,
        angle: 0,
        inserted_at: 0,
        inserted_from: None,
        assembly: None,
    }
}

fn sample() -> Vec<SavedLine> {
    let full = SavedItem {
        key: "create:precision_mechanism#00ff".to_owned(),
        count: 64,
        pos: 19.75,
        side: -0.25,
        locked: true,
        angle: -90,
        inserted_at: 3,
        inserted_from: Some(Dir::West),
        assembly: Some(Assembly {
            id: "create:sequenced_assembly/precision_mechanism".to_owned(),
            step: 4,
        }),
    };
    vec![
        SavedLine {
            controller: [-1_000_017, -64, 29_999_984],
            positive: true,
            items: vec![
                item("minecraft:iron_ingot", 3, 0.5),
                full,
                item("minecraft:air", 0, 1.0),
            ],
        },
        SavedLine {
            controller: [0, 70, 0],
            positive: false,
            items: Vec::new(),
        },
    ]
}

#[test]
fn round_trip_keeps_every_saved_field() {
    let lines = sample();
    assert_eq!(decode(&encode(&lines)), Ok(lines));
}

#[test]
fn positions_keep_their_exact_bits() {
    let mut lines = sample();
    lines[0].items[0].pos = f32::from_bits(0x3f80_0001);
    lines[0].items[0].side = -0.0;
    let back = decode(&encode(&lines)).unwrap();
    assert_eq!(back[0].items[0].pos.to_bits(), 0x3f80_0001);
    assert_eq!(back[0].items[0].side.to_bits(), (-0.0f32).to_bits());
}

#[test]
fn empty_round_trips() {
    assert_eq!(decode(&encode(&[])), Ok(Vec::new()));
}

#[test]
fn a_key_is_stored_once() {
    let key = "x".repeat(8192);
    let lines = vec![SavedLine {
        controller: [1, 2, 3],
        positive: false,
        items: (0..100).map(|n| item(&key, 1, n as f32 * 0.1)).collect(),
    }];
    let bytes = encode(&lines);
    assert!(bytes.len() < 8192 * 2, "{} bytes", bytes.len());
    assert_eq!(decode(&bytes), Ok(lines));
}

#[test]
fn truncated_input_never_panics() {
    let bytes = encode(&sample());
    for n in 0..bytes.len() {
        assert!(
            decode(&bytes[..n]).is_err(),
            "a prefix of {n} bytes decoded"
        );
    }
}

#[test]
fn absurd_counts_are_refused() {
    // Header, an empty string table, then u32::MAX lines in five bytes.
    let mut bytes = vec![b'K', b'B', FORMAT, 0];
    bytes.extend([0xff, 0xff, 0xff, 0xff, 0x0f]);
    assert_eq!(decode(&bytes), Err(DecodeError::TooLarge));
    // A string longer than what is left.
    let bytes = vec![b'K', b'B', FORMAT, 1, 0x80, 0x01, b'a'];
    assert_eq!(decode(&bytes), Err(DecodeError::TooLarge));
}

#[test]
fn bad_magic_version_and_trailing_are_refused() {
    let good = encode(&sample());
    let mut magic = good.clone();
    magic[0] = b'X';
    assert_eq!(decode(&magic), Err(DecodeError::Magic));
    let mut version = good.clone();
    version[2] = 9;
    assert_eq!(decode(&version), Err(DecodeError::Version(9)));
    let mut trailing = good;
    trailing.push(0);
    assert_eq!(decode(&trailing), Err(DecodeError::Trailing));
}

#[test]
fn a_key_index_out_of_the_table_is_refused() {
    // No strings, one line at 0 0 0, not positive, one item naming string 5.
    let bytes = vec![
        b'K', b'B', FORMAT, 0, 1, 0, 0, 0, 0, 1, 5, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    assert_eq!(decode(&bytes), Err(DecodeError::BadKey));
}

#[test]
fn totals_sum_counts_by_key() {
    let mut lines = sample();
    lines[1].items.push(item("minecraft:iron_ingot", 61, 2.0));
    let t = totals(&lines);
    assert_eq!(t.get("minecraft:iron_ingot"), Some(&64));
    assert_eq!(t.get("create:precision_mechanism#00ff"), Some(&64));
    assert_eq!(t.get("minecraft:air"), Some(&0));
}

#[test]
fn views_round_trip_through_new_item() {
    let view = ItemView {
        uid: Uid(7),
        item: ItemId(3),
        count: 12,
        pos: 4.5,
        side: 0.125,
        locked: true,
    };
    let saved = SavedItem::from_view(&view, "minecraft:copper_ingot");
    assert_eq!(saved.key, "minecraft:copper_ingot");
    assert_eq!(
        (saved.count, saved.pos, saved.side, saved.locked),
        (12, 4.5, 0.125, true)
    );
    let new = saved.to_new_item(ItemId(3));
    assert_eq!(
        (new.item, new.count, new.pos, new.side, new.from),
        (ItemId(3), 12, 4.5, 0.125, None)
    );
}

#[test]
fn every_record_marks_its_line_once() {
    let a = LineId {
        index: 0,
        generation: 1,
    };
    let b = LineId {
        index: 1,
        generation: 0,
    };
    let records = [
        Record::Moved { line: b },
        Record::Inserted {
            line: a,
            uid: Uid(1),
            item: ItemId(0),
            count: 1,
            pos: 0.0,
            tag: 0,
        },
        Record::Removed {
            line: b,
            uid: Uid(2),
            reason: RemoveReason::Ejected,
        },
        Record::CountChanged {
            line: a,
            uid: Uid(1),
            count: 2,
        },
        Record::Speed {
            line: a,
            speed: 0.1,
        },
        Record::Reshaped { line: b },
    ];
    assert_eq!(lines_to_mark(&records), vec![b, a]);
    assert!(lines_to_mark(&[]).is_empty());
}
