use super::*;

fn key(record: u64) -> BodyKey {
    BodyKey {
        record,
        side: BodySide::Response,
    }
}

fn range(start: u64, end: u64, total: Option<u64>) -> ContentRange {
    ContentRange { start, end, total }
}

#[test]
fn parses_single_byte_ranges() {
    assert_eq!(
        ContentRange::parse("bytes 0-499/1234"),
        Some(range(0, 499, Some(1234)))
    );
    assert_eq!(
        ContentRange::parse(" BYTES 500-999/* "),
        Some(range(500, 999, None))
    );
    for invalid in [
        "bytes */1234",
        "bytes 5-4/10",
        "bytes 0-10/10",
        "items 0-1/2",
        "bytes 0-x/3",
        "bytes 0-1",
        "bytes +0-+5/+10",
        "bytes -0-5/10",
        "bytes 0-18446744073709551615/*",
        "bytes 0-5/1e3",
        "",
    ] {
        assert_eq!(ContentRange::parse(invalid), None, "{invalid}");
    }
}

#[test]
fn orders_parts_and_writes_overlaps_once() {
    let parts = vec![
        (key(2), range(400, 999, Some(1000)), 600),
        (key(1), range(0, 499, Some(1000)), 500),
    ];
    let (pieces, gaps) = plan_pieces(parts, Some(1000));
    assert_eq!(
        pieces,
        [
            Piece {
                key: key(1),
                skip: 0,
                offset: 0,
                length: 500
            },
            Piece {
                key: key(2),
                skip: 100,
                offset: 500,
                length: 500
            },
        ]
    );
    assert_eq!(gaps, []);
}

#[test]
fn lists_gaps_and_drops_covered_parts() {
    let parts = vec![
        (key(1), range(100, 199, Some(1000)), 100),
        (key(2), range(120, 150, Some(1000)), 31),
        // Only 50 of 100 bytes were stored, so 550-599 is missing too.
        (key(3), range(500, 599, Some(1000)), 50),
    ];
    let (pieces, gaps) = plan_pieces(parts, Some(1000));
    assert_eq!(pieces.len(), 2);
    assert_eq!(gaps, [(0, 99), (200, 499), (550, 999)]);
    let (_, unknown_total) = plan_pieces(vec![(key(1), range(0, 9, None), 10)], None);
    assert_eq!(unknown_total, []);
}

#[test]
fn slices_stored_segments() {
    let segments = [
        Segment {
            offset: 100,
            length: 10,
        },
        Segment {
            offset: 500,
            length: 10,
        },
    ];
    assert_eq!(
        slice(&segments, 5, 10),
        [
            Segment {
                offset: 105,
                length: 5
            },
            Segment {
                offset: 500,
                length: 5
            },
        ]
    );
    assert_eq!(
        slice(&segments, 12, 100),
        [Segment {
            offset: 502,
            length: 8
        }]
    );
    assert_eq!(slice(&segments, 0, 0), []);
}

#[test]
fn huge_ranges_saturate_instead_of_overflowing() {
    let last = u64::MAX - 1;
    assert_eq!(
        ContentRange::parse(&format!("bytes 0-{last}/*")).map(|range| range.byte_len()),
        Some(u64::MAX)
    );
    let parts = vec![
        (key(1), range(0, last, None), u64::MAX),
        (key(2), range(last, last, None), 1),
    ];
    let (pieces, gaps) = plan_pieces(parts, None);
    assert_eq!(pieces.len(), 1);
    assert_eq!(gaps, []);
}

fn make_plan(pieces: Vec<Piece>, gaps: Vec<(u64, u64)>, total: Option<u64>) -> RangePlan {
    RangePlan {
        template: SaveBody {
            record: http_inspector_exchange::RecordId::new(1),
            side: BodySide::Response,
            format: super::super::SaveFormat::AsReceived,
            directory: PathBuf::new(),
            target: "http://example.test/clip.mp4".to_owned(),
            method: "GET".to_owned(),
            status: Some(206),
            disposition: None,
            media_type: None,
            encodings: Vec::new(),
            content_range: None,
            validator: None,
        },
        total,
        parts: pieces.len(),
        streaming: 0,
        pieces,
        gaps,
    }
}

#[test]
fn reports_file_size_zero_fill_and_a_left_out_end() {
    let (pieces, gaps) = plan_pieces(
        vec![
            (key(1), range(0, 99, Some(1000)), 100),
            (key(2), range(300, 399, Some(1000)), 100),
        ],
        Some(1000),
    );
    let plan = make_plan(pieces, gaps, Some(1000));
    assert_eq!(plan.file_bytes(), 400);
    assert_eq!(plan.zero_filled_bytes(), 200);
    let reason = plan.incomplete_reason().unwrap_or_default();
    assert!(
        reason.contains("Bytes 100-299, 400-999 were not captured."),
        "{reason}"
    );
    assert!(reason.contains("filled with zeros"), "{reason}");
    assert!(
        reason.contains("left out, so the file ends at 400 bytes"),
        "{reason}"
    );

    let (pieces, gaps) = plan_pieces(vec![(key(1), range(0, 99, Some(1000)), 100)], Some(1000));
    let reason = make_plan(pieces, gaps, Some(1000))
        .incomplete_reason()
        .unwrap_or_default();
    assert!(
        !reason.contains("zeros"),
        "only the end is missing: {reason}"
    );
}

#[test]
fn refuses_files_that_would_fill_the_disk() {
    assert!(check_space(10, 100, 50).is_ok());
    assert!(check_space(50, 100, 50).is_ok());
    let error = check_space(1_000_000_000_000, 100, 50).err();
    assert_eq!(
        error.map(|error| error.kind()),
        Some(io::ErrorKind::StorageFull)
    );
    assert!(check_space(1, 10, 50).is_err());
}
