//! Published workspace contract. The expected groups and sequence numbers below
//! are hand-written for v0.2.3, independent of the current planner/scanner.
use crate::{
    export::{self, ExportItem, ExportOptions, ExportSummary},
    scanner::{self, ScannedFile},
    MediaAccess,
};
use chrono::{DateTime, Local};
use serde_json::json;
use std::{collections::BTreeMap, fs, path::Path};
use tidy_fixtures::{populate, record, seed, snapshot, Row, MTIME};

const POLICY: &str = "workspace-0.2.3";

// Primary path, optional motion path, and the expected target sequence.
// A zero sequence means the item has no output (duplicate or error).
type Expected = (&'static str, Option<&'static str>, usize);

fn groups(case: &str, dedup: bool) -> Vec<Expected> {
    match case {
        "G01" => vec![
            ("a.jpg", None, 1),
            ("b.jpg", None, 0),
            ("clip.mp4", None, 1),
            ("live.jpg", Some("live.mov"), 1),
            ("motion.jpg", Some("motion.jpg"), 2),
        ],
        "G02" => vec![
            ("a/shot.jpg", Some("b/renamed.mov"), 1),
            ("alpha.jpg", Some("alpha.mov"), 2),
            ("beta.jpg", Some("beta.mov"), 3),
            ("one/id.jpg", None, 1),
            ("one/id.mov", None, 1),
            ("triple/A.jpg", None, 2),
            ("triple/A.mov", None, 2),
            ("triple/A.mp4", None, 3),
            ("two/id.jpg", None, 3),
            ("two/id.mov", None, 4),
        ],
        "G03" => vec![
            ("dated.jpg", Some("dated.mov"), 1),
            ("edge.mp4", None, 1),
            ("invalid.mov", None, 1),
            ("plain.jpg", None, 1),
            ("plain.mp4", None, 2),
            ("unknown.jpg", None, 2),
        ],
        "G04" | "G06" => vec![("live.jpg", Some("live.mov"), 1)],
        "G05" => vec![("empty.jpg", None, 0), ("nested/one.jpg", None, 1)],
        "G07" if dedup => vec![("a.jpg", None, 1), ("b.jpg", None, 0)],
        "G07" => vec![("a.jpg", None, 2), ("b.jpg", None, 3)],
        _ => unreachable!(),
    }
}

fn stamp(unix: i64) -> String {
    DateTime::from_timestamp(unix, 0)
        .unwrap()
        .with_timezone(&Local)
        .format("%Y%m%d%H%M%S")
        .to_string()
}

fn media_map(target: &Path) -> BTreeMap<String, String> {
    let mut map = snapshot(target);
    map.retain(|name, _| !name.ends_with(".log"));
    map
}

fn directories(root: &Path) -> Vec<std::path::PathBuf> {
    walkdir::WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().is_dir())
        .map(|entry| entry.into_path())
        .collect()
}

fn scan(source: &Path) -> scanner::ScanOutput {
    scanner::scan_with_warnings(source, || false, |_| {}).unwrap()
}

fn item(f: &ScannedFile) -> ExportItem {
    ExportItem {
        source_path: f.source_path.clone(),
        media_type: f.media_type.clone(),
        capture_time: f.capture_time.clone(),
        revision: f.revision.clone(),
        video_path: f.video_path.clone(),
    }
}

fn options(source: &Path, target: &Path, dedup: bool) -> ExportOptions {
    ExportOptions {
        source_dir: source.to_str().unwrap().into(),
        target: target.to_str().unwrap().into(),
        organize_by_date: true,
        dedup,
        dry_run: false,
    }
}

// Scanner exposes a capture time, not its provenance. The fixture's times
// are intentionally distinct, so the exact value identifies the evidence.
fn rows_for(
    case: &str,
    dedup: bool,
    source: &Path,
    files: &[ScannedFile],
    inputs: &BTreeMap<String, String>,
) -> Vec<Row> {
    use scanner::{LiveType, MediaType};
    let expected = groups(case, dedup);
    assert_eq!(files.len(), expected.len(), "{case}: {files:#?}");
    let mut rows = vec![];
    for (f, (primary, clip, seq)) in files.iter().zip(expected) {
        assert_eq!(Path::new(&f.source_path), source.join(primary), "{case}");
        assert_eq!(
            f.video_path.as_deref().map(Path::new),
            clip.map(|p| source.join(p)).as_deref(),
            "{case}: {primary}"
        );
        let (time_source, date) = match primary {
            "dated.jpg" => ("exif", "20240506123456".to_owned()),
            "edge.mp4" => ("quicktime", stamp(1_706_716_800)), // 2024-02-01 00:00 +08:00
            _ => ("mtime", stamp(MTIME)),
        };
        assert_eq!(
            f.capture_time.replace(['-', ' ', ':'], ""),
            date,
            "{case}: {primary}"
        );
        let (prefix, role, reason) = match (&f.media_type, &f.live_type, clip) {
            (MediaType::Lpo, Some(LiveType::Android), Some(p)) if p == primary => {
                ("Lpo", "embedded", "embedded")
            }
            (MediaType::Lpo, Some(LiveType::Apple), Some(p)) if primary != p => (
                "Lpo",
                "still",
                if p == "b/renamed.mov" { "id" } else { "name" },
            ),
            (MediaType::Img, None, None) if primary.ends_with(".jpg") => ("Img", "photo", "none"),
            (MediaType::Vdo, None, None) if !primary.ends_with(".jpg") => ("Vdo", "video", "none"),
            _ => panic!("unexpected group for {case}: {f:?}"),
        };
        for path in std::iter::once(primary).chain(clip.filter(|p| *p != primary)) {
            let ext = path.rsplit_once('.').unwrap().1;
            let result = match (case, path, dedup, seq) {
                ("G05", "empty.jpg", _, _) => "error",
                (_, _, _, 0) => "duplicate",
                ("G04", "live.jpg", _, _) | ("G07", "a.jpg", true, _) => "existing",
                _ => "copied",
            };
            rows.push(Row {
                source: path.into(),
                input_order: 0,
                role: if path == primary { role } else { "motion" }.into(),
                pair_reason: reason.into(),
                time_source: if path == primary {
                    time_source
                } else {
                    "anchor"
                }
                .into(),
                relative_target: (seq != 0).then(|| {
                    format!(
                        "{}/{}/{prefix}-{date}-{seq:02}.{ext}",
                        &date[..4],
                        &date[4..6]
                    )
                }),
                digest: inputs[path].clone(),
                result: result.into(),
                warning_code: (result == "error").then(|| "empty-media".into()),
            });
        }
    }
    rows.sort_by(|a, b| a.source.cmp(&b.source));
    assert_eq!(rows.len(), inputs.len());
    for (i, (row, path)) in rows.iter_mut().zip(inputs.keys()).enumerate() {
        row.input_order = i;
        assert_eq!(&row.source, path);
    }
    rows
}

fn counts(summary: &ExportSummary) -> [u32; 7] {
    [
        summary.exported_img,
        summary.exported_vdo,
        summary.exported_lpo,
        summary.copied_files,
        summary.skipped_conflict,
        summary.skipped_dedup,
        summary.skipped_error,
    ]
}

// Keep actual native counters, but never publish absolute paths or random log names.
fn summary_for_report(summary: &ExportSummary) -> serde_json::Value {
    let mut data = serde_json::to_value(summary).unwrap();
    let object = data.as_object_mut().unwrap();
    for key in ["errors", "warnings", "log_path"] {
        object.remove(key);
    }
    data
}

fn exercise(case: &str, dedup: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(tmp.path()).unwrap();
    let source = root.join("input");
    let target = root.join("output");
    populate(case, &source);
    let inputs = snapshot(&source);
    let scan = scan(&source);
    assert!(scan.warnings.is_empty(), "{case}: {:?}", scan.warnings);
    let rows = rows_for(case, dedup, &source, &scan.files, &inputs);
    let items = scan.files.iter().map(item).collect::<Vec<_>>();
    let access = MediaAccess::from_scan(source.clone(), &scan.files);
    assert!(access.permits_export(&source, &items));
    if case == "G05" {
        assert!(export::validate_target(&target, &source).is_err());
        assert!(!target.exists());
        assert!(export::validate_target(&source.join("nested"), &source).is_err());
    }
    seed(case, &source, &target, &stamp(MTIME));
    let initial = snapshot(&target);
    let dirs = directories(&root);
    let mut opts = options(&source, &target, dedup);
    opts.dry_run = true;
    let dry = export::run(&items, &opts, |_| {}).unwrap();
    assert!(dry.log_path.is_none());
    assert_eq!(snapshot(&source), inputs);
    assert_eq!(snapshot(&target), initial);
    assert_eq!(directories(&root), dirs);

    opts.dry_run = false;
    let written = export::run(&items, &opts, |_| {}).unwrap();
    let expected_counts = match case {
        // New photo / video / live items, files, existing items, duplicate items, errors
        "G01" => [1, 1, 2, 5, 0, 1, 0],
        "G02" => [3, 4, 3, 13, 0, 0, 0],
        "G03" => [2, 3, 1, 7, 0, 0, 0],
        "G04" => [0, 0, 1, 1, 0, 0, 0],
        "G05" => [1, 0, 0, 1, 0, 0, 1],
        "G06" => [0, 0, 1, 2, 0, 0, 0],
        "G07" if dedup => [0, 0, 0, 0, 1, 1, 0],
        "G07" => [2, 0, 0, 2, 0, 0, 0],
        _ => unreachable!(),
    };
    assert_eq!(counts(&dry), expected_counts, "{case}: {:?}", dry.errors);
    assert_eq!(
        counts(&written),
        expected_counts,
        "{case}: {:?}",
        written.errors
    );
    assert!(written.warnings.is_empty());
    let log = fs::read_to_string(written.log_path.as_deref().unwrap())
        .unwrap()
        .replace('\\', "/");
    let mut expected = initial.clone();
    for row in &rows {
        let from = source.join(&row.source);
        let line = match row.result.as_str() {
            "copied" => {
                let dest = row.relative_target.as_ref().unwrap();
                assert!(expected.insert(dest.clone(), row.digest.clone()).is_none());
                format!(
                    "[导出] {} -> {}",
                    from.display(),
                    target.join(dest).display()
                )
            }
            "existing" => {
                let dest = row.relative_target.as_ref().unwrap();
                assert_eq!(initial[dest], row.digest);
                format!("[已有] {}", target.join(dest).display())
            }
            "duplicate" => format!("[重复] {}", from.display()),
            "error" => {
                assert!(written.errors[0].contains("空文件"));
                format!("[失败] {}：", from.display())
            }
            _ => unreachable!(),
        };
        assert!(
            log.contains(&line.replace('\\', "/")),
            "{case}: {line}\n{log}"
        );
    }
    let actual = media_map(&target);
    assert_eq!(actual, expected, "{case}");
    assert_eq!(snapshot(&source), inputs);

    let repeat = export::run(&items, &opts, |_| {}).unwrap();
    if dedup {
        let [img, video, live, _, existing, duplicate, errors] = expected_counts;
        assert_eq!(
            counts(&repeat),
            [0, 0, 0, 0, existing + img + video + live, duplicate, errors],
            "{case}"
        );
    } else {
        assert_eq!(counts(&repeat), expected_counts);
        for row in &rows {
            let next = row
                .relative_target
                .as_ref()
                .unwrap()
                .replace("-02.jpg", "-04.jpg")
                .replace("-03.jpg", "-05.jpg");
            assert!(expected.insert(next, row.digest.clone()).is_none());
        }
    }
    assert_eq!(media_map(&target), expected, "{case} retry");
    assert_eq!(snapshot(&source), inputs);

    let relative = |s: &str| {
        Path::new(s)
            .strip_prefix(&source)
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/")
    };
    let files: Vec<_> = scan
        .files
        .iter()
        .map(|f| {
            json!({
                "source_path": relative(&f.source_path),
                "video_path": f.video_path.as_deref().map(relative),
                "media_type": f.media_type, "live_type": f.live_type,
                "capture_time": f.capture_time, "file_size": f.file_size,
            })
        })
        .collect();
    let raw = json!({
        "files": files, "logical_items": files.len(),
        "dry_run": summary_for_report(&dry),
        "export": summary_for_report(&written),
        "retry": summary_for_report(&repeat),
        "target_before": initial, "target_after": actual, "target_retry": media_map(&target)
    });
    let policy = if dedup {
        POLICY
    } else {
        "workspace-0.2.3-no-dedup"
    };
    record(case, policy, &raw, &rows);
}

#[test]
fn shared_workspace_baseline() {
    for case in ["G01", "G02", "G03", "G04", "G05", "G06", "G07"] {
        exercise(case, true);
    }
    exercise("G07", false);
}

#[test]
fn g02_reversing_creation_order_preserves_ambiguous_and_exact_pairs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(tmp.path()).unwrap();
    let first = root.join("first");
    let reverse = root.join("reverse");
    populate("G02", &first);
    let inputs = snapshot(&first);
    for file in inputs.keys().rev() {
        let path = reverse.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(first.join(file), &path).unwrap();
        filetime::set_file_mtime(&path, filetime::FileTime::from_unix_time(MTIME, 0)).unwrap();
    }
    assert_eq!(snapshot(&reverse), inputs);
    let rows = |root: &Path| rows_for("G02", true, root, &scan(root).files, &inputs);
    assert_eq!(rows(&first), rows(&reverse));

    // Flat export of an exact-ID pair keeps each member's original name.
    let pair = item(&scan(&reverse).files[0]);
    let target = root.join("flat");
    fs::create_dir(&target).unwrap();
    let mut opts = options(&reverse, &target, true);
    opts.organize_by_date = false;
    let summary = export::run(&[pair], &opts, |_| {}).unwrap();
    assert_eq!(counts(&summary), [0, 0, 1, 2, 0, 0, 0]);
    assert_eq!(
        media_map(&target),
        BTreeMap::from([
            ("shot.jpg".into(), inputs["a/shot.jpg"].clone()),
            ("renamed.mov".into(), inputs["b/renamed.mov"].clone()),
        ])
    );
}

#[test]
fn g07_same_content_under_an_unrelated_target_name_does_not_suppress_a_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(tmp.path()).unwrap();
    let source = root.join("input");
    let target = root.join("output");
    populate("G07", &source);
    fs::create_dir(&target).unwrap();
    let date = stamp(MTIME);
    let dir = target.join(&date[..4]).join(&date[4..6]);
    fs::create_dir_all(&dir).unwrap();
    fs::copy(source.join("a.jpg"), dir.join("elsewhere.jpg")).unwrap();
    let mut expected = snapshot(&target);
    let path = format!("{}/{}/Img-{date}-01.jpg", &date[..4], &date[4..6]);
    expected.insert(path, snapshot(&source)["a.jpg"].clone());
    let items = scan(&source).files.iter().map(item).collect::<Vec<_>>();
    let opts = options(&source, &target, true);
    let run = || counts(&export::run(&items, &opts, |_| {}).unwrap());
    assert_eq!(run(), [1, 0, 0, 1, 0, 1, 0]);
    assert_eq!(media_map(&target), expected);
    assert_eq!(run(), [0, 0, 0, 0, 1, 1, 0]);
    assert_eq!(media_map(&target), expected);
}

#[test]
fn g04_new_conflict_after_preview_preserves_both_the_occupied_slot_and_sidecar() {
    let tmp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(tmp.path()).unwrap();
    let source = root.join("input");
    let target = root.join("output");
    let date = stamp(MTIME);
    populate("G04", &source);
    seed("G04", &source, &target, &date);
    let items = scan(&source).files.iter().map(item).collect::<Vec<_>>();
    let mut opts = options(&source, &target, true);
    opts.dry_run = true;
    assert_eq!(export::run(&items, &opts, |_| {}).unwrap().copied_files, 1);
    let stem = format!("{}/{}/Lpo-{date}", &date[..4], &date[4..6]);
    fs::write(target.join(format!("{stem}-01.mov")), b"unrelated").unwrap();
    let mut expected = snapshot(&target);
    let inputs = snapshot(&source);
    for ext in ["jpg", "mov"] {
        expected.insert(
            format!("{stem}-02.{ext}"),
            inputs[&format!("live.{ext}")].clone(),
        );
    }
    opts.dry_run = false;
    assert_eq!(
        counts(&export::run(&items, &opts, |_| {}).unwrap()),
        [0, 0, 1, 2, 0, 0, 0]
    );
    assert_eq!(media_map(&target), expected);
    assert_eq!(
        counts(&export::run(&items, &opts, |_| {}).unwrap()),
        [0, 0, 0, 0, 1, 0, 0]
    );
    assert_eq!(media_map(&target), expected);
}

#[test]
fn g04_first_output_failure_still_allows_an_identical_second_source() {
    let tmp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(tmp.path()).unwrap();
    let source = root.join("input");
    let target = root.join("output");
    // Reuse G07's duplicate sources without seeding an existing copy.
    populate("G07", &source);
    fs::create_dir(&target).unwrap();
    // Both sources can be hashed. Block only the first destination to test
    // that a failed plan never enters the batch's deduplication index.
    let second = MTIME + 365 * 86_400;
    filetime::set_file_mtime(
        source.join("b.jpg"),
        filetime::FileTime::from_unix_time(second, 0),
    )
    .unwrap();
    fs::write(target.join(&stamp(MTIME)[..4]), b"occupied").unwrap();
    let mut expected = snapshot(&target);
    let date = stamp(second);
    expected.insert(
        format!("{}/{}/Img-{date}-01.jpg", &date[..4], &date[4..6]),
        snapshot(&source)["b.jpg"].clone(),
    );
    let items = scan(&source).files.iter().map(item).collect::<Vec<_>>();
    let opts = options(&source, &target, true);
    assert_eq!(
        counts(&export::run(&items, &opts, |_| {}).unwrap()),
        [1, 0, 0, 1, 0, 0, 1]
    );
    assert_eq!(media_map(&target), expected);
    assert_eq!(
        counts(&export::run(&items, &opts, |_| {}).unwrap()),
        [0, 0, 0, 0, 1, 0, 1]
    );
    assert_eq!(media_map(&target), expected);
}

#[cfg(windows)]
#[test]
fn g05_windows_aliases_cannot_hide_overlap_or_redirect_an_export_into_the_source() {
    let tmp = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(tmp.path()).unwrap();
    let source = root.join("a long source directory name");
    let target = root.join("output");
    populate("G05", &source);
    fs::create_dir(&target).unwrap();
    let initial = snapshot(&source);
    let input_dirs = directories(&source);
    let selected = |root: &Path| {
        let files = scan(root).files;
        let file = files
            .iter()
            .find(|f| f.source_path.ends_with("one.jpg"))
            .unwrap();
        assert_eq!(Path::new(&file.source_path), source.join("nested/one.jpg"));
        [item(file)]
    };
    let year = target.join(&stamp(MTIME)[..4]);
    if tidy_fixtures::junction(&source, &year) {
        assert!(export::validate_target(&year, &source).is_err());
        let items = selected(&source);
        let mut opts = options(&source, &target, true);
        for preview in [true, false] {
            opts.dry_run = preview;
            let outcome = export::run(&items, &opts, |_| {}).unwrap();
            assert_eq!(counts(&outcome), [0, 0, 0, 0, 0, 0, 1]);
            assert!(outcome.errors[0].contains("重定向"));
            assert_eq!(snapshot(&source), initial);
            assert_eq!(directories(&source), input_dirs);
        }
        fs::remove_dir(&year).unwrap();
    }
    if let Some(alias) = tidy_fixtures::short_alias(&source) {
        assert!(export::validate_target(&alias, &source).is_err());
        assert!(export::validate_target(&alias.join("nested"), &source).is_err());
        let opts = options(&alias, &target, true);
        let outcome = export::run(&selected(&alias), &opts, |_| {}).unwrap();
        assert_eq!(counts(&outcome), [1, 0, 0, 1, 0, 0, 0]);
        let copies = media_map(&target);
        assert_eq!(copies.len(), 1);
        assert_eq!(copies.values().next().unwrap(), &initial["nested/one.jpg"]);
        assert_eq!(snapshot(&source), initial);
    }
}

// Exclusive share modes are a Windows filesystem capability.
#[cfg(windows)]
#[test]
fn g06_locked_member_beyond_warning_limit_does_not_split_or_replace_a_selection() {
    use std::os::windows::fs::OpenOptionsExt;

    for member in ["live.jpg", "live.mov"] {
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(tmp.path()).unwrap();
        let source = root.join("input");
        let target = root.join("output");
        populate("G06", &source);
        fs::create_dir(&target).unwrap();
        let original = scan(&source);
        let selected = [item(&original.files[0])];
        let mut registry = crate::ScanRegistry {
            committed: None,
            current: MediaAccess::from_scan(source.clone(), &original.files),
            pending: None,
        };
        let opts = options(&source, &target, true);
        let run = || counts(&export::run(&selected, &opts, |_| {}).unwrap());

        let path = source.join(member);
        let lock = |p: &Path| {
            fs::File::options()
                .read(true)
                .share_mode(0)
                .open(p)
                .unwrap()
        };
        let mut locks = vec![lock(&path)];
        for n in 0..12 {
            let extra = source.join(format!("a-{n:02}.jpg"));
            fs::write(&extra, b"unselected").unwrap();
            locks.push(lock(&extra));
        }
        let partial = scan(&source);
        assert_eq!(partial.unreadable.len(), 13);
        assert!(partial.unreadable.contains(&path));
        assert_eq!(partial.warnings.len(), 9);
        assert!(!partial.warnings.iter().any(|w| w.contains(member)));
        assert!(registry
            .current
            .check_refresh(&source, &partial.unreadable)
            .is_err());
        assert_eq!(partial.files.len(), 1);
        assert!(!registry
            .current
            .permits_export(&source, &[item(&partial.files[0])]));
        assert!(registry.current.permits_export(&source, &selected));
        assert_eq!(run(), [0, 0, 0, 0, 0, 0, 1]);
        assert!(media_map(&target).is_empty());

        drop(locks);
        let refreshed = scan(&source);
        assert!(refreshed.warnings.is_empty());
        registry
            .current
            .check_refresh(&source, &refreshed.unreadable)
            .unwrap();
        registry.pending = Some((3, MediaAccess::from_scan(source.clone(), &refreshed.files)));
        assert!(registry.commit(2).is_err());
        let new_file = source.join("a-00.jpg");
        assert!(registry.current.snapshot(&new_file, None).is_none());
        registry.commit(3).unwrap();
        assert!(registry.current.snapshot(&new_file, None).is_some());
        assert!(registry.current.permits_export(&source, &selected));
        let still = registry
            .current
            .snapshot(&source.join("live.jpg"), None)
            .unwrap();
        let video = registry
            .current
            .snapshot(&source.join("live.mov"), Some(false))
            .unwrap();
        assert!(still.unchanged() && video.unchanged());
        assert_eq!(run(), [0, 0, 1, 2, 0, 0, 0]);
        let copied = media_map(&target);
        assert_eq!(copied.len(), 2);
        assert_eq!(run(), [0, 0, 0, 0, 1, 0, 0]);

        // Same path, length and mtime. A new file identity invalidates both members.
        let mut replacement = fs::read(&path).unwrap();
        replacement[0] ^= 1;
        fs::rename(&path, root.join("previous")).unwrap();
        fs::write(&path, replacement).unwrap();
        filetime::set_file_mtime(&path, filetime::FileTime::from_unix_time(MTIME, 0)).unwrap();
        assert!(!still.unchanged() && !video.unchanged());
        assert_eq!(run(), [0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(media_map(&target), copied);
    }
}
