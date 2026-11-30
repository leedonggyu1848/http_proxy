use super::*;

/// Saves with numbering from the start, as a single save does.
fn save(copy: CopyPlan, directory: &Path, name: &str) -> io::Result<Written> {
    super::save(copy, directory, name, 0)
}

fn data_file(bytes: &[u8]) -> io::Result<(NamedTempFile, File)> {
    let mut file = NamedTempFile::new()?;
    file.write_all(bytes)?;
    file.flush()?;
    let reader = file.reopen()?;
    Ok((file, reader))
}

fn copy(data: File, segments: Vec<Segment>, decode: Encodings) -> CopyPlan {
    let stored_bytes = segments.iter().map(|segment| segment.length).sum();
    CopyPlan {
        data,
        segments,
        stored_bytes,
        decode,
        incomplete: false,
    }
}

fn gzip(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes)?;
    encoder.finish()
}

#[test]
fn reads_interleaved_segments_in_order() -> io::Result<()> {
    let (_file, data) = data_file(b"AAxxBBByyC")?;
    let segments = vec![
        Segment {
            offset: 0,
            length: 2,
        },
        Segment {
            offset: 4,
            length: 3,
        },
        Segment {
            offset: 9,
            length: 1,
        },
    ];
    let mut text = String::new();
    SegmentReader::new(data, segments).read_to_string(&mut text)?;
    assert_eq!(text, "AABBBC");
    Ok(())
}

#[test]
fn reports_a_truncated_data_file() -> io::Result<()> {
    let (_file, data) = data_file(b"abc")?;
    let mut reader = SegmentReader::new(
        data,
        vec![Segment {
            offset: 1,
            length: 9,
        }],
    );
    let mut bytes = Vec::new();
    let error = reader.read_to_end(&mut bytes).err();
    assert_eq!(
        error.map(|error| error.kind()),
        Some(io::ErrorKind::UnexpectedEof)
    );
    Ok(())
}

#[test]
fn saves_raw_and_decoded_bytes_without_replacing_files() -> io::Result<()> {
    let original: Vec<u8> = (0..=255).cycle().take(100_000).collect();
    let encoded = gzip(&original)?;
    let (_file, data) = data_file(&encoded)?;
    let directory = tempfile::tempdir()?;
    let whole = || {
        vec![Segment {
            offset: 0,
            length: encoded.len() as u64,
        }]
    };
    let (raw, raw_bytes, _, _) = save(
        copy(data.try_clone()?, whole(), Encodings::default()),
        directory.path(),
        "body.gz",
    )?;
    assert_eq!(std::fs::read(&raw)?, encoded);
    assert_eq!(raw_bytes, encoded.len() as u64);
    let decode = storage_encodings(&["gzip".to_owned()])?;
    let (decoded, decoded_bytes, _, _) = save(
        copy(data.try_clone()?, whole(), decode.clone()),
        directory.path(),
        "body",
    )?;
    assert_eq!(std::fs::read(&decoded)?, original);
    assert_eq!(decoded_bytes, original.len() as u64);
    let (again, _, _, _) = save(copy(data, whole(), decode), directory.path(), "body")?;
    assert_eq!(again, directory.path().join("body (1)"));
    assert_eq!(std::fs::read(directory.path().join("body"))?, original);
    Ok(())
}

#[test]
fn decode_errors_fail_complete_bodies_but_keep_incomplete_prefixes() -> io::Result<()> {
    let original = b"hello world, hello world, hello world".repeat(100);
    let encoded = gzip(&original)?;
    let cut = encoded.len() / 2;
    let (_file, data) = data_file(encoded.get(..cut).unwrap_or_default())?;
    let directory = tempfile::tempdir()?;
    let segments = || {
        vec![Segment {
            offset: 0,
            length: cut as u64,
        }]
    };
    let complete = copy(
        data.try_clone()?,
        segments(),
        storage_encodings(&["gzip".to_owned()])?,
    );
    assert!(save(complete, directory.path(), "cut").is_err());
    let mut partial = copy(data, segments(), storage_encodings(&["gzip".to_owned()])?);
    partial.incomplete = true;
    let (path, _, _, _) = save(partial, directory.path(), "cut.partial")?;
    let kept = std::fs::read(path)?;
    assert!(original.starts_with(&kept));
    Ok(())
}

#[test]
fn decodes_brotli_and_zstd() -> io::Result<()> {
    const EXPECTED: &[u8] = include_bytes!("../../../../../../tests/fixtures/body-preview.json");
    const BROTLI: &[u8] = include_bytes!("../../../../../../tests/fixtures/body-preview.json.br");
    let directory = tempfile::tempdir()?;
    let (_file, data) = data_file(BROTLI)?;
    let segments = vec![Segment {
        offset: 0,
        length: BROTLI.len() as u64,
    }];
    let (path, _, _, _) = save(
        copy(data, segments, storage_encodings(&["br".to_owned()])?),
        directory.path(),
        "br",
    )?;
    assert_eq!(std::fs::read(path)?, EXPECTED);
    let zstd = zstd::encode_all(EXPECTED, 3)?;
    let (_file, data) = data_file(&zstd)?;
    let segments = vec![Segment {
        offset: 0,
        length: zstd.len() as u64,
    }];
    let (path, _, _, _) = save(
        copy(data, segments, storage_encodings(&["zstd".to_owned()])?),
        directory.path(),
        "zst",
    )?;
    assert_eq!(std::fs::read(path)?, EXPECTED);
    Ok(())
}

#[test]
fn merged_gaps_read_as_zeros_and_are_hashed() -> io::Result<()> {
    let (_file, data) = data_file(b"AAAABBBB")?;
    let directory = tempfile::tempdir()?;
    let parts = vec![
        Part {
            offset: 0,
            segments: vec![Segment {
                offset: 0,
                length: 4,
            }],
        },
        Part {
            offset: 100_000,
            segments: vec![Segment {
                offset: 4,
                length: 4,
            }],
        },
    ];
    let (path, bytes, sha256, _) = save_parts(&data, parts, directory.path(), "merged")?;
    let mut expected = b"AAAA".to_vec();
    expected.resize(100_000, 0);
    expected.extend_from_slice(b"BBBB");
    assert_eq!(bytes, 100_004);
    assert_eq!(std::fs::read(path)?, expected);
    assert_eq!(sha256, hex(&Sha256::digest(&expected)));
    Ok(())
}
