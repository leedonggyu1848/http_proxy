use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn ts_packets(tag: u8, count: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(count * TS_PACKET);
    for seq in 0..count {
        let mut packet = vec![tag; TS_PACKET];
        let header = [
            TS_SYNC_BYTE,
            0x40,
            tag,
            0x10 | u8::try_from(seq % 16).unwrap_or(0),
        ];
        packet.splice(0..4, header);
        out.extend_from_slice(&packet);
    }
    out
}

fn png_prefix() -> Vec<u8> {
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    png.resize(62, 0x00);
    png.extend_from_slice(&[b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]);
    png
}

/// Feeds `input` in `chunk`-sized writes; returns (output, written, rejected-or-io error).
fn run(input: &[u8], chunk: usize) -> (Vec<u8>, Result<u64, bool>) {
    let mut out = Vec::new();
    let result = {
        let mut writer = TsSyncWriter::new(&mut out);
        let fed = input
            .chunks(chunk.max(1))
            .try_for_each(|piece| writer.write_all(piece));
        match fed.and_then(|()| writer.finish()) {
            Ok(written) => Ok(written),
            Err(_) => Err(writer.rejected),
        }
    };
    (out, result)
}

#[test]
fn pure_ts_passes_through() -> TestResult {
    let ts = ts_packets(1, 5);
    let (out, result) = run(&ts, 4096);
    assert_eq!(out, ts);
    assert_eq!(result, Ok(u64::try_from(ts.len())?));
    Ok(())
}

#[test]
fn png_prefix_is_removed() -> TestResult {
    let ts = ts_packets(2, 20);
    let mut input = png_prefix();
    assert_eq!(input.len(), 70);
    input.extend_from_slice(&ts);
    let (out, result) = run(&input, 4096);
    assert_eq!(out.first(), Some(&TS_SYNC_BYTE));
    assert_eq!(out.len() % TS_PACKET, 0);
    assert_eq!(out, ts);
    assert_eq!(result, Ok(u64::try_from(ts.len())?));
    Ok(())
}

#[test]
fn stray_sync_byte_in_prefix_is_not_a_false_positive() {
    let ts = ts_packets(3, 10);
    let mut input = png_prefix();
    input.splice(10..11, [TS_SYNC_BYTE]);
    input.extend_from_slice(&ts);
    let (out, result) = run(&input, 4096);
    assert_eq!(out, ts);
    assert!(result.is_ok());
}

#[test]
fn short_segments_are_judged_by_available_packets() {
    for (prefix, packets) in [(0, 1), (70, 1), (0, 2), (70, 2)] {
        let ts = ts_packets(4, packets);
        let mut input = vec![0u8; prefix];
        input.extend_from_slice(&ts);
        let (out, result) = run(&input, 4096);
        assert_eq!(out, ts, "prefix {prefix}, packets {packets}");
        assert!(result.is_ok());
    }
}

#[test]
fn input_without_sync_is_rejected() {
    let inputs: [Vec<u8>; 4] = [
        png_prefix(),
        (0..5000u32)
            .map(|n| u8::try_from(n.wrapping_mul(31) % 0x40).unwrap_or(0))
            .collect(),
        Vec::new(),
        vec![TS_SYNC_BYTE; 100],
    ];
    for input in inputs {
        let (_, result) = run(&input, 4096);
        assert_eq!(result, Err(true));
    }
}

#[test]
fn ts_starting_beyond_the_search_window_is_rejected() {
    let mut input = vec![0u8; TS_SEARCH_WINDOW + 1];
    input.extend_from_slice(&ts_packets(5, 10));
    let (_, result) = run(&input, 4096);
    assert_eq!(result, Err(true));
}

#[test]
fn chunked_writes_give_the_same_result() {
    let ts = ts_packets(6, 40);
    let mut input = png_prefix();
    input.extend_from_slice(&ts);
    for chunk in [1, 7, 100, 4096] {
        let (out, result) = run(&input, chunk);
        assert_eq!(out, ts, "chunk {chunk}");
        assert!(result.is_ok());
    }
}

#[test]
fn rejects_invalid_or_truncated_fmp4_boxes() -> TestResult {
    for bytes in [
        b"<html>error</html>".as_slice(),
        b"\0\0\0\x08moof",
        b"\0\0\0\x08moof\0\0\0\x0amdatX",
        b"\0\0\0\x08moof\0\0\0\0mdatX",
    ] {
        let mut file = tempfile::tempfile()?;
        file.write_all(bytes)?;
        assert!(!valid_fmp4(&mut file, 0, bytes.len() as u64, false)?);
        assert!(!valid_fmp4(&mut file, 0, bytes.len() as u64, true)?);
    }
    Ok(())
}
