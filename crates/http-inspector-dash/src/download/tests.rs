#![expect(clippy::unwrap_used, reason = "synthetic fixtures in tests")]

use std::ffi::OsString;
use std::io::Write as _;

use super::assemble::{AssembledTrack, valid_whole_fmp4};
use super::mux::arguments;
use super::types::{DashDownloadError, DashResource};
use crate::mpd::{DashContainer, DashTrackKind};
use crate::plan::DashSegmentRole;

fn track(dir: &std::path::Path, name: &str, container: DashContainer) -> AssembledTrack {
    let path = dir.join(name);
    std::fs::write(&path, b"x").unwrap();
    AssembledTrack { path, container }
}

fn strings(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

fn window(args: &[String], needle: &[&str]) -> bool {
    args.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn separate_audio_and_video_map_one_stream_each_from_local_files() {
    let dir = tempfile::tempdir().unwrap();
    let video = track(dir.path(), "track0.mp4", DashContainer::Fmp4);
    let audio = track(dir.path(), "track1.mp4", DashContainer::Fmp4);
    let args = strings(
        &arguments(
            (&video, DashTrackKind::Video),
            Some(&audio),
            &dir.path().join("out.mp4"),
        )
        .unwrap(),
    );
    assert!(window(&args, &["-map", "0:v:0", "-map", "1:a:0"]));
    assert_eq!(args.iter().filter(|a| *a == "-i").count(), 2);
    assert_eq!(
        args.iter().filter(|a| *a == "-protocol_whitelist").count(),
        3
    );
    assert!(window(&args, &["-f", "mov", "-enable_drefs", "0", "-i"]));
    for (index, arg) in args.iter().enumerate() {
        if args
            .get(index.wrapping_sub(1))
            .is_some_and(|prev| prev == "-i")
        {
            assert!(arg.starts_with("file:/"), "{arg}");
        }
        assert!(!arg.contains("://"), "{arg}");
    }
    assert!(args.last().unwrap().starts_with("file:/"));
    assert!(args.last().unwrap().ends_with("out.mp4"));
}

#[test]
fn muxed_ts_keeps_audio_unless_separate_audio_is_selected() {
    let dir = tempfile::tempdir().unwrap();
    let muxed = track(dir.path(), "track0.ts", DashContainer::MpegTs);
    let out = dir.path().join("out.mp4");
    let args = strings(&arguments((&muxed, DashTrackKind::Muxed), None, &out).unwrap());
    assert!(window(&args, &["-f", "mpegts", "-i"]));
    assert!(window(&args, &["-map", "0:v:0", "-map", "0:a?"]));

    let audio = track(dir.path(), "track1.mp4", DashContainer::Fmp4);
    let args = strings(&arguments((&muxed, DashTrackKind::Muxed), Some(&audio), &out).unwrap());
    assert!(window(&args, &["-map", "0:v:0", "-map", "1:a:0"]));
    assert!(!args.iter().any(|a| a == "0:a?"));

    let video = track(dir.path(), "track2.ts", DashContainer::MpegTs);
    let args = strings(&arguments((&video, DashTrackKind::Video), None, &out).unwrap());
    assert!(window(&args, &["-map", "0:v:0", "-dn"]));
    assert!(!args.iter().any(|a| a.contains(":a")));
}

#[test]
fn error_messages_name_only_track_and_position() {
    let resource = DashResource {
        track: DashTrackKind::Audio,
        role: DashSegmentRole::Media(2),
    };
    let error = DashDownloadError::HttpStatus {
        resource,
        status: 403,
    };
    assert_eq!(error.to_string(), "HTTP 403 on audio segment #3");
    let init = DashResource {
        track: DashTrackKind::Video,
        role: DashSegmentRole::Init,
    };
    assert_eq!(
        DashDownloadError::InvalidMedia { resource: init }.to_string(),
        "video initialization segment is not valid media for its declared container"
    );
    let whole = DashResource {
        track: DashTrackKind::Video,
        role: DashSegmentRole::Whole,
    };
    assert_eq!(whole.to_string(), "video media file");
}

fn mp4_box(kind: [u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = u32::try_from(8 + payload.len()).unwrap();
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(payload);
    out
}

#[test]
fn valid_whole_fmp4_accepts_fragmented_and_progressive_and_rejects_partial() {
    let fragmented = [
        mp4_box(*b"ftyp", b"iso5"),
        mp4_box(*b"moov", b"head"),
        mp4_box(*b"sidx", b"idx"),
        mp4_box(*b"moof", b"frag"),
        mp4_box(*b"mdat", b"data"),
    ]
    .concat();
    let progressive_faststart = [
        mp4_box(*b"ftyp", b"isom"),
        mp4_box(*b"moov", b"head"),
        mp4_box(*b"mdat", b"data"),
    ]
    .concat();
    let progressive_moov_last = [
        mp4_box(*b"ftyp", b"isom"),
        mp4_box(*b"free", b""),
        mp4_box(*b"mdat", b"data"),
        mp4_box(*b"moov", b"head"),
    ]
    .concat();
    for valid in [fragmented, progressive_faststart, progressive_moov_last] {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&valid).unwrap();
        assert!(valid_whole_fmp4(&mut file, 0, valid.len() as u64).unwrap());
    }

    let init_only = [mp4_box(*b"ftyp", b"iso5"), mp4_box(*b"moov", b"head")].concat();
    let fragment_only = [mp4_box(*b"moof", b"frag"), mp4_box(*b"mdat", b"data")].concat();
    let dangling_moof = [
        mp4_box(*b"ftyp", b"iso5"),
        mp4_box(*b"moov", b"head"),
        mp4_box(*b"moof", b"frag"),
    ]
    .concat();
    let truncated = [
        mp4_box(*b"ftyp", b"iso5"),
        mp4_box(*b"moov", b"head"),
        b"\0\0\0\x20mdat1234".to_vec(),
    ]
    .concat();
    let fake_playlist = b"#EXTM3U\nhttps://attacker.invalid/secret\n".to_vec();
    for invalid in [
        init_only,
        fragment_only,
        dangling_moof,
        truncated,
        fake_playlist,
    ] {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&invalid).unwrap();
        assert!(!valid_whole_fmp4(&mut file, 0, invalid.len() as u64).unwrap());
    }
}
