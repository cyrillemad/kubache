use dist_format::*;
use std::collections::HashSet;
use std::fs;
use std::io::Write;

fn sf(path: &str, size: u64) -> SourceFile {
    SourceFile { path: path.into(), size }
}

#[test]
fn large_file_alone() {
    let files = [sf("bin/big.bin", 2 * 1_048_576), sf("bin/small.txt", 10)];
    let packs = plan_packs(&files);
    assert_eq!(packs.len(), 2);
    assert!(packs.contains(&vec![0]));
    assert!(packs.contains(&vec![1]));
}

#[test]
fn split_at_limit() {
    let files: Vec<_> = (0..40)
        .map(|i| sf(&format!("resources/assets/x/f{i:02}.png"), 1_000_000))
        .collect();
    let mut sizes: Vec<_> = plan_packs(&files).iter().map(|p| p.len()).collect();
    sizes.sort();
    // 33 * 1_000_000 <= PACK_LIMIT (33_554_432) < 34 * 1_000_000, so the split is 33 + 7
    // (the brief said 32 + 8, which contradicts its own limit).
    assert_eq!(sizes, vec![7, 33]);
}

#[test]
fn groups_do_not_mix() {
    let files = [sf("bin/a.dll", 5), sf("resources/assets/b.png", 5)];
    assert_eq!(plan_packs(&files).len(), 2);
}

#[test]
fn deterministic_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    fs::write(&a, b"alpha").unwrap();
    fs::write(&b, b"beta").unwrap();
    let entries = vec![("z/b.txt".to_string(), b.clone()), ("a.txt".to_string(), a.clone())];
    let one = write_pack(&entries).unwrap();
    assert_eq!(one, write_pack(&entries).unwrap());
    let f = fs::OpenOptions::new().write(true).open(&a).unwrap();
    f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000)).unwrap();
    drop(f);
    assert_eq!(one, write_pack(&entries).unwrap());
}

#[test]
fn read_pack_only_wanted() {
    let dir = tempfile::tempdir().unwrap();
    let mut entries = Vec::new();
    for n in ["a.txt", "d/b.txt", "d/c.txt"] {
        let p = dir.path().join(n.replace('/', "_"));
        fs::write(&p, n.as_bytes()).unwrap();
        entries.push((n.to_string(), p));
    }
    let pack = write_pack(&entries).unwrap();
    let out = tempfile::tempdir().unwrap();
    let wanted: HashSet<String> = ["d/b.txt".to_string()].into();
    let got = read_pack(&pack, &wanted, out.path()).unwrap();
    assert_eq!(got, vec!["d/b.txt".to_string()]);
    assert_eq!(fs::read(out.path().join("d").join("b.txt")).unwrap(), b"d/b.txt");
    assert!(!out.path().join("a.txt").exists());
    assert!(!out.path().join("d").join("c.txt").exists());
}

fn raw_pack(name: &str, kind: tar::EntryType, link: Option<&str>) -> Vec<u8> {
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(kind);
    h.set_size(if link.is_some() { 0 } else { 4 });
    h.set_mode(0o644);
    if let Some(l) = link {
        h.set_link_name(l).unwrap();
    }
    // Bypass set_path's own ".." check by writing the name field directly.
    let field = &mut h.as_old_mut().name;
    field.fill(0);
    field[..name.len()].copy_from_slice(name.as_bytes());
    h.set_cksum();
    let mut tarbytes = Vec::new();
    tarbytes.extend_from_slice(h.as_bytes());
    if link.is_none() {
        tarbytes.extend_from_slice(b"evil");
        tarbytes.extend(std::iter::repeat_n(0u8, 508));
    }
    tarbytes.extend(std::iter::repeat_n(0u8, 1024));
    let mut enc = zstd::stream::write::Encoder::new(Vec::new(), 3).unwrap();
    enc.write_all(&tarbytes).unwrap();
    enc.finish().unwrap()
}

#[test]
fn read_pack_rejects_traversal() {
    let root = tempfile::tempdir().unwrap();
    let out = root.path().join("out");
    fs::create_dir(&out).unwrap();
    let cases = [
        raw_pack("../evil", tar::EntryType::Regular, None),
        raw_pack("/abs/evil", tar::EntryType::Regular, None),
        raw_pack("a/../../evil", tar::EntryType::Regular, None),
        raw_pack("C:evil", tar::EntryType::Regular, None),
        raw_pack("link", tar::EntryType::Symlink, Some("../outside")),
        raw_pack("hard", tar::EntryType::Link, Some("somewhere")),
    ];
    let wanted: HashSet<String> =
        ["../evil", "/abs/evil", "a/../../evil", "C:evil", "link", "hard"]
            .map(String::from)
            .into();
    for pack in cases {
        assert!(read_pack(&pack, &wanted, &out).is_err());
    }
    assert!(!root.path().join("evil").exists());
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
}
