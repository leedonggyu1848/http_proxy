use super::error::{
    MAX_DEPTH, MAX_ELEMENTS, MAX_REPRESENTATIONS, MAX_SEGMENTS_PER_REPRESENTATION,
    MAX_TIMELINE_ENTRIES,
};
use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const FFMPEG_DEMO: &str = include_str!("../../tests/fixtures/ffmpeg-demo.mpd");
const SINGLE_FILE_SEGMENT_BASE: &str =
    include_str!("../../tests/fixtures/single-file-segment-base.mpd");

fn manifest_url() -> HlsUrl {
    HlsUrl::parse_absolute("https://cdn.example.test/vod/title/manifest.mpd?sig=abc&exp=1")
        .unwrap_or_else(|_| unreachable!("valid test URL"))
}

fn parse(xml: &str) -> Result<DashManifest, DashParseError> {
    parse_mpd(&manifest_url(), xml.as_bytes())
}

/// A static single-period MPD around `sets`.
fn mpd(attrs: &str, sets: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT10S" {attrs}>
  <Period>{sets}</Period>
</MPD>"#
    )
}

fn video_set(rep_body: &str) -> String {
    format!(
        r#"<AdaptationSet contentType="video" mimeType="video/mp4">
  <Representation id="v1" bandwidth="500000" codecs="avc1.4d401f" width="1280" height="720">{rep_body}</Representation>
</AdaptationSet>"#
    )
}

fn urls(segments: &[DashSegment]) -> Vec<&str> {
    segments
        .iter()
        .map(|segment| segment.url.as_str())
        .collect()
}

fn first(manifest: &DashManifest) -> Result<&DashRepresentation, Box<dyn std::error::Error>> {
    Ok(manifest
        .representations
        .first()
        .ok_or("no representation")?)
}

#[test]
fn parses_ffmpeg_static_vod() -> TestResult {
    let manifest = parse(FFMPEG_DEMO)?;
    assert_eq!(manifest.duration_ms, Some(3_000));
    assert_eq!(manifest.excluded, []);
    let [video, audio] = manifest.representations.as_slice() else {
        return Err("expected two representations".into());
    };
    assert_eq!(
        (video.kind, video.container),
        (DashTrackKind::Video, DashContainer::Fmp4)
    );
    assert_eq!(
        (video.adaptation_set_index, video.representation_index),
        (0, 0)
    );
    assert_eq!(video.id, "0");
    assert_eq!((video.width, video.height), (Some(320), Some(180)));
    assert_eq!(video.codecs.as_deref(), Some("avc1.64000c"));
    assert_eq!(
        video.init.as_ref().map(|init| init.url.as_str()),
        Some("https://cdn.example.test/vod/title/init-stream0.m4s")
    );
    assert_eq!(
        urls(&video.segments),
        [
            "https://cdn.example.test/vod/title/chunk-stream0-00001.m4s",
            "https://cdn.example.test/vod/title/chunk-stream0-00002.m4s",
            "https://cdn.example.test/vod/title/chunk-stream0-00003.m4s",
        ]
    );
    assert!(video.segments.iter().all(|s| s.duration_ms == Some(1_000)));
    assert_eq!(audio.kind, DashTrackKind::Audio);
    assert_eq!(audio.adaptation_set_index, 1);
    let audio_durations: Vec<_> = audio.segments.iter().map(|s| s.duration_ms).collect();
    assert_eq!(
        audio_durations,
        [Some(810), Some(1_002), Some(1_002), Some(184)]
    );
    assert_eq!(
        audio.segments.last().map(|s| s.url.as_str()),
        Some("https://cdn.example.test/vod/title/chunk-stream1-00004.m4s")
    );
    assert_eq!(
        manifest.default_selection(),
        DashSelection {
            primary: 0,
            audio: Some(1)
        }
    );
    Ok(())
}

#[test]
fn expands_time_template_with_repeats_and_open_ended_repeat() -> TestResult {
    let body = r#"<SegmentTemplate timescale="1000" media="$RepresentationID$/t$Time$.m4s" initialization="$RepresentationID$/init.mp4">
  <SegmentTimeline><S t="0" d="4000" r="1"/><S d="1000" r="-1"/></SegmentTimeline>
</SegmentTemplate>"#;
    let manifest = parse(&mpd("", &video_set(body)))?;
    let rep = first(&manifest)?;
    assert_eq!(
        urls(&rep.segments),
        [
            "https://cdn.example.test/vod/title/v1/t0.m4s",
            "https://cdn.example.test/vod/title/v1/t4000.m4s",
            "https://cdn.example.test/vod/title/v1/t8000.m4s",
            "https://cdn.example.test/vod/title/v1/t9000.m4s",
        ]
    );
    Ok(())
}

#[test]
fn open_ended_repeat_stops_at_next_start_time() -> TestResult {
    let body = r#"<SegmentTemplate timescale="10" media="n$Number$.m4s" startNumber="5">
  <SegmentTimeline><S t="0" d="20" r="-1"/><S t="50" d="50"/></SegmentTimeline>
</SegmentTemplate>"#;
    let manifest = parse(&mpd("", &video_set(body)))?;
    let rep = first(&manifest)?;
    // 0..50 in steps of 20 → 3 segments, then the explicit one.
    assert_eq!(
        urls(&rep.segments),
        [
            "https://cdn.example.test/vod/title/n5.m4s",
            "https://cdn.example.test/vod/title/n6.m4s",
            "https://cdn.example.test/vod/title/n7.m4s",
            "https://cdn.example.test/vod/title/n8.m4s",
        ]
    );
    assert!(rep.init.is_none());
    Ok(())
}

#[test]
fn duration_template_rounds_count_up_and_inherits_from_adaptation_set() -> TestResult {
    let sets = r#"<AdaptationSet mimeType="video/mp4" codecs="avc1.4d401f">
  <SegmentTemplate timescale="90000" duration="360000" media="$RepresentationID$_$Bandwidth$_$Number%03d$.mp4" initialization="$RepresentationID$_init.mp4"/>
  <Representation id="hi" bandwidth="3000000" height="1080"/>
  <Representation id="lo" bandwidth="800000" height="480">
    <SegmentTemplate startNumber="0"/>
  </Representation>
</AdaptationSet>"#;
    let manifest = parse(&mpd("", sets))?;
    let [hi, lo] = manifest.representations.as_slice() else {
        return Err("expected two representations".into());
    };
    // 10 s / 4 s → 3 segments, the last one 2 s long.
    assert_eq!(
        urls(&hi.segments),
        [
            "https://cdn.example.test/vod/title/hi_3000000_001.mp4",
            "https://cdn.example.test/vod/title/hi_3000000_002.mp4",
            "https://cdn.example.test/vod/title/hi_3000000_003.mp4",
        ]
    );
    let durations: Vec<_> = hi.segments.iter().map(|s| s.duration_ms).collect();
    assert_eq!(durations, [Some(4_000), Some(4_000), Some(2_000)]);
    assert_eq!(
        lo.segments.first().map(|s| s.url.as_str()),
        Some("https://cdn.example.test/vod/title/lo_800000_000.mp4")
    );
    assert_eq!(
        lo.init.as_ref().map(|s| s.url.as_str()),
        Some("https://cdn.example.test/vod/title/lo_init.mp4")
    );
    assert_eq!(lo.representation_index, 1);
    Ok(())
}

#[test]
fn segment_list_with_initialization_supports_fmp4_and_ts() -> TestResult {
    let sets = r#"<AdaptationSet contentType="video" mimeType="video/mp4">
  <Representation id="mp4" bandwidth="1000">
    <SegmentList timescale="1000" duration="2000">
      <Initialization sourceURL="init.mp4"/>
      <SegmentURL media="a.m4s"/><SegmentURL media="b.m4s?x=1"/>
    </SegmentList>
  </Representation>
</AdaptationSet>
<AdaptationSet mimeType="video/mp2t" codecs="avc1.4d401f,mp4a.40.2">
  <Representation id="ts" bandwidth="2000">
    <SegmentList><SegmentURL media="https://other.example.test/s1.ts"/></SegmentList>
  </Representation>
</AdaptationSet>"#;
    let manifest = parse(&mpd("", sets))?;
    let [mp4, ts] = manifest.representations.as_slice() else {
        return Err("expected two representations".into());
    };
    assert_eq!(
        mp4.init.as_ref().map(|s| s.url.as_str()),
        Some("https://cdn.example.test/vod/title/init.mp4")
    );
    assert_eq!(
        urls(&mp4.segments),
        [
            "https://cdn.example.test/vod/title/a.m4s",
            "https://cdn.example.test/vod/title/b.m4s?x=1",
        ]
    );
    assert!(mp4.segments.iter().all(|s| s.duration_ms == Some(2_000)));
    assert_eq!(
        (ts.kind, ts.container),
        (DashTrackKind::Muxed, DashContainer::MpegTs)
    );
    assert_eq!(urls(&ts.segments), ["https://other.example.test/s1.ts"]);
    assert_eq!(
        manifest.default_selection(),
        DashSelection {
            primary: 1,
            audio: None
        }
    );
    Ok(())
}

#[test]
fn base_urls_accumulate_and_keep_queries() -> TestResult {
    let xml = r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" mediaPresentationDuration="PT2S">
  <BaseURL>https://media.example.test/root/</BaseURL>
  <Period>
    <BaseURL>p1/</BaseURL>
    <AdaptationSet mimeType="audio/mp4" lang="ko" contentType="audio">
      <BaseURL>audio/</BaseURL>
      <Label>Korean</Label>
      <Representation id="a1" bandwidth="64000" codecs="mp4a.40.2">
        <BaseURL>track.mp4?token=synthetic-secret</BaseURL>
      </Representation>
    </AdaptationSet>
    <AdaptationSet mimeType="video/mp4">
      <Representation id="v" bandwidth="1">
        <BaseURL>/abs/video.mp4</BaseURL>
        <SegmentBase indexRange="800-1000"><Initialization range="0-799"/></SegmentBase>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
    let manifest = parse(xml)?;
    let [audio, video] = manifest.representations.as_slice() else {
        return Err("expected two representations".into());
    };
    assert_eq!(
        urls(&audio.segments),
        ["https://media.example.test/root/p1/audio/track.mp4?token=synthetic-secret"]
    );
    assert_eq!(audio.language.as_deref(), Some("ko"));
    assert_eq!(audio.label.as_deref(), Some("Korean"));
    assert_eq!(
        audio.segments.first().and_then(|s| s.duration_ms),
        Some(2_000)
    );
    assert_eq!(
        urls(&video.segments),
        ["https://media.example.test/abs/video.mp4"]
    );
    assert!(video.init.is_none());
    assert!(video.single_file);
    assert!(audio.single_file);
    Ok(())
}

#[test]
fn parses_single_file_isobmff_segment_base_fixture() -> TestResult {
    let manifest = parse(SINGLE_FILE_SEGMENT_BASE)?;
    assert_eq!(manifest.duration_ms, Some(3_000));
    assert_eq!(manifest.excluded, []);
    let [v720, v360, audio] = manifest.representations.as_slice() else {
        return Err("expected three representations".into());
    };
    assert_eq!(
        (
            v720.id.as_str(),
            v720.kind,
            v720.container,
            v720.single_file
        ),
        ("v720", DashTrackKind::Video, DashContainer::Fmp4, true)
    );
    assert!(v720.init.is_none());
    assert_eq!(
        urls(&v720.segments),
        ["https://cdn.example.test/vod/title/media/video-720p.mp4"]
    );
    assert_eq!(
        v720.segments.first().and_then(|s| s.duration_ms),
        Some(3_000)
    );
    assert_eq!(v360.id, "v360");
    assert!(v360.single_file);
    assert_eq!(
        (audio.id.as_str(), audio.kind, audio.single_file),
        ("a128", DashTrackKind::Audio, true)
    );
    assert_eq!(audio.language.as_deref(), Some("en"));
    assert_eq!(audio.label.as_deref(), Some("English"));
    assert!(audio.init.is_none());
    assert_eq!(
        urls(&audio.segments),
        ["https://cdn.example.test/vod/title/media/audio-en.mp4"]
    );
    assert_eq!(
        manifest.default_selection(),
        DashSelection {
            primary: 0,
            audio: Some(2),
        }
    );
    Ok(())
}

#[test]
fn accepts_same_resource_segment_base_init_and_representation_index() -> TestResult {
    let sets = r#"<AdaptationSet contentType="video" mimeType="video/mp4">
  <Representation id="same-init" bandwidth="500000" codecs="avc1.4d401f">
    <BaseURL>video.mp4?sig=ok</BaseURL>
    <SegmentBase indexRange="820-1247">
      <Initialization sourceURL="video.mp4?sig=ok" range="0-819"/>
    </SegmentBase>
  </Representation>
  <Representation id="rep-index" bandwidth="400000" codecs="avc1.4d401f">
    <BaseURL>video2.mp4</BaseURL>
    <SegmentBase>
      <Initialization range="0-799"/>
      <RepresentationIndex range="800-1199"/>
    </SegmentBase>
  </Representation>
</AdaptationSet>"#;
    let manifest = parse(&mpd("", sets))?;
    assert_eq!(manifest.excluded, []);
    let [same_init, rep_index] = manifest.representations.as_slice() else {
        return Err("expected two representations".into());
    };
    assert!(same_init.single_file);
    assert!(same_init.init.is_none());
    assert_eq!(
        urls(&same_init.segments),
        ["https://cdn.example.test/vod/title/video.mp4?sig=ok"]
    );
    assert!(rep_index.single_file);
    assert!(rep_index.init.is_none());
    assert_eq!(
        urls(&rep_index.segments),
        ["https://cdn.example.test/vod/title/video2.mp4"]
    );
    Ok(())
}

#[test]
fn rejects_external_segment_base_resources_and_incompatible_ranges() -> TestResult {
    let sets = r#"<AdaptationSet contentType="video" mimeType="video/mp4">
  <Representation id="ok" bandwidth="100"><BaseURL>ok.mp4</BaseURL></Representation>
  <Representation id="ext-init" bandwidth="200">
    <BaseURL>v.mp4</BaseURL>
    <SegmentBase indexRange="800-1000"><Initialization sourceURL="other-init.mp4"/></SegmentBase>
  </Representation>
  <Representation id="ext-init-range" bandwidth="300">
    <BaseURL>v.mp4</BaseURL>
    <SegmentBase indexRange="800-1000"><Initialization sourceURL="other-init.mp4" range="0-799"/></SegmentBase>
  </Representation>
  <Representation id="ext-index" bandwidth="400">
    <BaseURL>v.mp4</BaseURL>
    <SegmentBase><RepresentationIndex sourceURL="v.sidx" range="0-399"/></SegmentBase>
  </Representation>
  <Representation id="no-base" bandwidth="500">
    <SegmentBase indexRange="800-1000"><Initialization range="0-799"/></SegmentBase>
  </Representation>
</AdaptationSet>
<AdaptationSet contentType="video" mimeType="video/mp2t">
  <Representation id="ts-range" bandwidth="600">
    <BaseURL>v.ts</BaseURL>
    <SegmentBase indexRange="0-999"/>
  </Representation>
</AdaptationSet>"#;
    let manifest = parse(&mpd("", sets))?;
    assert_eq!(manifest.representations.len(), 1);
    let reasons: Vec<_> = manifest
        .excluded
        .iter()
        .map(|ex| (ex.id.as_deref(), ex.reason))
        .collect();
    assert_eq!(
        reasons,
        [
            (Some("ext-init"), DashUnsupported::ExternalSegmentBase),
            (Some("ext-init-range"), DashUnsupported::ExternalSegmentBase),
            (Some("ext-index"), DashUnsupported::ExternalSegmentBase),
            (Some("no-base"), DashUnsupported::MissingAddressing),
            (Some("ts-range"), DashUnsupported::ByteRange),
        ]
    );
    Ok(())
}

#[test]
fn rejects_malformed_segment_base_and_addressing_conflicts() {
    let cases = [
        (
            r#"<BaseURL>v.mp4</BaseURL><SegmentBase indexRange="900-800"/>"#,
            "SegmentBase@indexRange",
        ),
        (
            r#"<BaseURL>v.mp4</BaseURL><SegmentBase indexRange="0-"/>"#,
            "SegmentBase@indexRange",
        ),
        (
            r#"<BaseURL>v.mp4</BaseURL><SegmentBase indexRange="abc"/>"#,
            "SegmentBase@indexRange",
        ),
        (
            r#"<BaseURL>v.mp4</BaseURL><SegmentBase indexRangeExact="true"/>"#,
            "SegmentBase@indexRangeExact",
        ),
        (
            r#"<BaseURL>v.mp4</BaseURL><SegmentBase indexRange="800-900" indexRangeExact="yes"/>"#,
            "SegmentBase@indexRangeExact",
        ),
        (
            r#"<BaseURL>v.mp4</BaseURL><SegmentBase timescale="0" indexRange="800-900"/>"#,
            "SegmentBase@timescale",
        ),
        (
            r#"<BaseURL>v.mp4</BaseURL><SegmentBase indexRange="800-1000"><Initialization range="0-800"/></SegmentBase>"#,
            "SegmentBase@indexRange",
        ),
        (
            r#"<BaseURL>v.mp4</BaseURL><SegmentBase><Initialization range="500-100"/></SegmentBase>"#,
            "Initialization@range",
        ),
        (
            "<BaseURL>v.mp4</BaseURL><SegmentBase><Initialization/></SegmentBase>",
            "Initialization",
        ),
        (
            r#"<BaseURL>v.mp4</BaseURL><SegmentBase><Initialization sourceURL="v.mp4"/></SegmentBase>"#,
            "Initialization@sourceURL",
        ),
        (
            "<BaseURL>v.mp4</BaseURL><SegmentBase><RepresentationIndex/></SegmentBase>",
            "RepresentationIndex",
        ),
        (
            r#"<BaseURL>v.mp4</BaseURL><SegmentBase indexRange="800-1000"><RepresentationIndex range="800-1000"/></SegmentBase>"#,
            "RepresentationIndex",
        ),
        (
            r#"<BaseURL>v.mp4</BaseURL><SegmentBase/><SegmentList><SegmentURL media="a.m4s"/></SegmentList>"#,
            "segment addressing",
        ),
        (
            r#"<SegmentTemplate media="n$Number$.m4s"><SegmentTimeline><S t="0" d="1" r="-1"/><S d="1"/></SegmentTimeline></SegmentTemplate>"#,
            "S@t",
        ),
    ];
    for (body, field) in cases {
        assert_eq!(
            parse(&mpd("", &video_set(body))),
            Err(DashParseError::Malformed(field)),
            "{body}"
        );
    }
    let cross_level = r#"<AdaptationSet contentType="video" mimeType="video/mp4">
  <SegmentTemplate timescale="1" duration="2" media="$Number$.m4s"/>
  <Representation id="v1" bandwidth="500000">
    <BaseURL>v.mp4</BaseURL>
    <SegmentBase indexRange="800-1000"><Initialization range="0-799"/></SegmentBase>
  </Representation>
</AdaptationSet>"#;
    assert_eq!(
        parse(&mpd("", cross_level)),
        Err(DashParseError::Malformed("segment addressing"))
    );
}

#[test]
fn rejects_multi_period_with_changed_tracks_without_partial_output() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT20S">
  <Period id="p1" start="PT0S" duration="PT10S">
    <AdaptationSet contentType="video" mimeType="video/mp4">
      <Representation id="v1" bandwidth="500000" codecs="avc1.4d401f"><BaseURL>p1-v.mp4</BaseURL></Representation>
    </AdaptationSet>
  </Period>
  <Period id="p2" start="PT10S" duration="PT10S">
    <AdaptationSet contentType="video" mimeType="video/mp4">
      <Representation id="v2" bandwidth="900000" codecs="hvc1.1.6.L93.B0"><BaseURL>p2-v.mp4</BaseURL></Representation>
    </AdaptationSet>
    <AdaptationSet contentType="audio" mimeType="audio/mp4" lang="en">
      <Representation id="a2" bandwidth="128000" codecs="mp4a.40.2"><BaseURL>p2-a.mp4</BaseURL></Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
    assert_eq!(parse(xml), Err(DashUnsupported::MultiplePeriods.into()));
}

#[test]
fn handles_prefixed_namespace_bom_and_predefined_entities() -> TestResult {
    let xml = "\u{feff}<dash:MPD xmlns:dash=\"urn:mpeg:dash:schema:mpd:2011\" mediaPresentationDuration=\"PT1S\">\
<dash:Period><dash:AdaptationSet mimeType=\"video/mp4\"><dash:Representation id=\"v\" bandwidth=\"1\">\
<dash:BaseURL>v.mp4?a=1&amp;b=&#50;</dash:BaseURL></dash:Representation></dash:AdaptationSet></dash:Period></dash:MPD>";
    let manifest = parse(xml)?;
    assert_eq!(
        urls(&first(&manifest)?.segments),
        ["https://cdn.example.test/vod/title/v.mp4?a=1&b=2"]
    );
    Ok(())
}

#[test]
fn rejects_wrong_or_unbound_nested_namespaces() {
    // Exact reviewer repro: Period switches default namespace away from DASH.
    let foreign_period = r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" mediaPresentationDuration="PT1S">
  <Period xmlns="urn:example:other">
    <AdaptationSet contentType="video" mimeType="video/mp4">
      <Representation id="v" bandwidth="1"><BaseURL>v.mp4</BaseURL></Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
    assert_eq!(
        parse(foreign_period),
        Err(DashParseError::Malformed("Period"))
    );

    // Default namespace cleared with xmlns="".
    let unbound_period = foreign_period.replace("urn:example:other", "");
    assert_eq!(
        parse(&unbound_period),
        Err(DashParseError::Malformed("Period"))
    );

    // Prefix re-declared to another namespace on Period.
    let rebound_prefix = r#"<dash:MPD xmlns:dash="urn:mpeg:dash:schema:mpd:2011" mediaPresentationDuration="PT1S">
  <dash:Period xmlns:dash="urn:example:other">
    <dash:AdaptationSet contentType="video" mimeType="video/mp4">
      <dash:Representation id="v" bandwidth="1"><dash:BaseURL>v.mp4</dash:BaseURL></dash:Representation>
    </dash:AdaptationSet>
  </dash:Period>
</dash:MPD>"#;
    assert_eq!(
        parse(rebound_prefix),
        Err(DashParseError::Malformed("Period"))
    );

    // Prefixed root with unprefixed Period (no default xmlns).
    let unprefixed_child = r#"<dash:MPD xmlns:dash="urn:mpeg:dash:schema:mpd:2011" mediaPresentationDuration="PT1S">
  <Period><AdaptationSet contentType="video" mimeType="video/mp4"><Representation id="v" bandwidth="1"><BaseURL>v.mp4</BaseURL></Representation></AdaptationSet></Period>
</dash:MPD>"#;
    assert_eq!(
        parse(unprefixed_child),
        Err(DashParseError::Malformed("Period"))
    );

    // Nested foreign AdaptationSet / BaseURL / SegmentTemplate are never treated as DASH.
    let foreign_set = r#"<AdaptationSet xmlns="urn:example:other" contentType="video" mimeType="video/mp4">
  <Representation id="v" bandwidth="1"><BaseURL>v.mp4</BaseURL></Representation>
</AdaptationSet>"#;
    assert_eq!(
        parse(&mpd("", foreign_set)),
        Err(DashUnsupported::NoVideo.into())
    );

    let foreign_base = video_set(r#"<BaseURL xmlns="urn:example:other">v.mp4</BaseURL>"#);
    assert_eq!(
        parse(&mpd("", &foreign_base)),
        Err(DashUnsupported::MissingAddressing.into())
    );

    let foreign_template = video_set(
        r#"<SegmentTemplate xmlns="urn:example:other" duration="1" media="$Number$.m4s"/>"#,
    );
    assert_eq!(
        parse(&mpd("", &foreign_template)),
        Err(DashUnsupported::MissingAddressing.into())
    );

    // Undeclared prefixes and empty prefixed bindings are not namespace-well-formed.
    assert_eq!(
        parse(r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011"><ghost:Period/></MPD>"#),
        Err(DashParseError::NotXml)
    );
    assert_eq!(
        parse(r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" ghost:a="1"><Period/></MPD>"#),
        Err(DashParseError::NotXml)
    );
    assert_eq!(
        parse(r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" xmlns:p=""><Period/></MPD>"#),
        Err(DashParseError::NotXml)
    );
}

#[test]
fn supports_same_namespace_prefix_aliases_redeclarations_and_extensions() -> TestResult {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<dash:MPD xmlns:dash="urn:mpeg:dash:schema:mpd:2011" xmlns:ext="urn:example:ext" mediaPresentationDuration="PT2S">
  <ext:Period ext:href="https://docs.example.test/info">
    <ext:ContentProtection schemeIdUri="urn:example:ext"/>
  </ext:Period>
  <Meta xmlns="urn:example:ext"><Period><BaseURL>https://evil.example/a.mp4</BaseURL></Period></Meta>
  <d2:Period xmlns:d2="urn:mpeg:dash:schema:mpd:2011">
    <AdaptationSet xmlns="urn:mpeg:dash:schema:mpd:2011" contentType="video" mimeType="video/mp4">
      <ext:SegmentTemplate duration="1" media="ignored-$Number$.m4s"/>
      <dash:Representation id="v1" bandwidth="500000" codecs="avc1.4d401f">
        <ext:BaseURL>https://evil.example/hijack.mp4</ext:BaseURL>
        <BaseURL>real.mp4</BaseURL>
        <d2:SegmentBase indexRange="800-1000"><dash:Initialization range="0-799"/></d2:SegmentBase>
      </dash:Representation>
    </AdaptationSet>
  </d2:Period>
</dash:MPD>"#;
    let manifest = parse(xml)?;
    let rep = first(&manifest)?;
    assert!(rep.single_file);
    assert_eq!(
        urls(&rep.segments),
        ["https://cdn.example.test/vod/title/real.mp4"]
    );
    Ok(())
}

#[test]
fn detects_aliased_xlink_and_prefixed_or_cenc_drm() {
    let ok_set = video_set("<BaseURL>v.mp4</BaseURL>");
    // XLink with custom prefix alias declared after the attribute itself.
    let aliased_xlink = mpd("", &ok_set).replace(
        "<Period>",
        r#"<Period xl:href="https://evil.example.test/p.xml" xmlns:xl="http://www.w3.org/1999/xlink">"#,
    );
    assert_eq!(parse(&aliased_xlink), Err(DashUnsupported::Xlink.into()));

    // Prefixed alias DASH ContentProtection.
    let prefixed_drm = video_set(
        r#"<d2:ContentProtection xmlns:d2="urn:mpeg:dash:schema:mpd:2011" schemeIdUri="urn:mpeg:dash:mp4protection:2011"/><BaseURL>v.mp4</BaseURL>"#,
    );
    assert_eq!(
        parse(&mpd("", &prefixed_drm)),
        Err(DashUnsupported::Protected.into())
    );

    // CENC namespace element fails closed as Protected.
    let cenc_drm = video_set(
        r#"<cenc:pssh xmlns:cenc="urn:mpeg:cenc:2013">AAAA</cenc:pssh><BaseURL>v.mp4</BaseURL>"#,
    );
    assert_eq!(
        parse(&mpd("", &cenc_drm)),
        Err(DashUnsupported::Protected.into())
    );
}

#[test]
fn ignores_text_and_image_sets() -> TestResult {
    let sets = format!(
        r#"{}<AdaptationSet contentType="text" mimeType="application/mp4"><Representation id="t" bandwidth="1"><BaseURL>sub.mp4</BaseURL></Representation></AdaptationSet>
<AdaptationSet contentType="image" mimeType="image/jpeg"><Representation id="i" bandwidth="1"/></AdaptationSet>"#,
        video_set("<BaseURL>v.mp4</BaseURL>")
    );
    let manifest = parse(&mpd("", &sets))?;
    assert_eq!(manifest.representations.len(), 1);
    assert_eq!(manifest.excluded, []);
    Ok(())
}

#[test]
fn excludes_unsupported_representations_but_keeps_others() -> TestResult {
    let sets = r#"<AdaptationSet contentType="video" mimeType="video/mp4">
  <Representation id="ok" bandwidth="1"><BaseURL>ok.mp4</BaseURL></Representation>
  <Representation id="webm" bandwidth="2" mimeType="video/webm"><BaseURL>a.webm</BaseURL></Representation>
  <Representation id="range" bandwidth="3"><SegmentList><SegmentURL media="a.mp4" mediaRange="0-9"/></SegmentList></Representation>
  <Representation id="none" bandwidth="4"/>
  <Representation id="ess" bandwidth="5"><EssentialProperty schemeIdUri="urn:example:test"/><BaseURL>e.mp4</BaseURL></Representation>
  <Representation id="sub" bandwidth="6"><SegmentTemplate duration="1" media="$SubNumber$.m4s"/></Representation>
</AdaptationSet>
<AdaptationSet contentType="audio" mimeType="audio/mp4">
  <EssentialProperty schemeIdUri="urn:example:test"/>
  <Representation id="a" bandwidth="1"><BaseURL>a.mp4</BaseURL></Representation>
</AdaptationSet>"#;
    let manifest = parse(&mpd("", sets))?;
    assert_eq!(manifest.representations.len(), 1);
    let reasons: Vec<_> = manifest
        .excluded
        .iter()
        .map(|ex| (ex.id.as_deref(), ex.representation_index, ex.reason))
        .collect();
    assert_eq!(
        reasons,
        [
            (Some("webm"), Some(1), DashUnsupported::WebM),
            (Some("range"), Some(2), DashUnsupported::ByteRange),
            (Some("none"), Some(3), DashUnsupported::MissingAddressing),
            (Some("ess"), Some(4), DashUnsupported::EssentialProperty),
            (Some("sub"), Some(5), DashUnsupported::UnsupportedTemplate),
            (None, None, DashUnsupported::EssentialProperty),
        ]
    );
    Ok(())
}

#[test]
fn reports_why_no_video_is_downloadable() {
    let webm = r#"<AdaptationSet contentType="video" mimeType="video/webm"><Representation id="v" bandwidth="1"><BaseURL>v.webm</BaseURL></Representation></AdaptationSet>"#;
    assert_eq!(parse(&mpd("", webm)), Err(DashUnsupported::WebM.into()));
    let audio_only = r#"<AdaptationSet contentType="audio" mimeType="audio/mp4"><Representation id="a" bandwidth="1"><BaseURL>a.mp4</BaseURL></Representation></AdaptationSet>"#;
    assert_eq!(
        parse(&mpd("", audio_only)),
        Err(DashUnsupported::NoVideo.into())
    );
}

#[test]
fn rejects_whole_presentation_blockers() {
    let ok_set = video_set("<BaseURL>v.mp4</BaseURL>");
    assert_eq!(
        parse(&mpd(r#"type="dynamic""#, &ok_set).replace(r#"type="static" "#, "")),
        Err(DashUnsupported::Dynamic.into())
    );
    let two_periods = mpd("", &ok_set).replace("</Period>", "</Period><Period/>");
    assert_eq!(
        parse(&two_periods),
        Err(DashUnsupported::MultiplePeriods.into())
    );
    let protected = video_set(
        r#"<ContentProtection schemeIdUri="urn:mpeg:dash:mp4protection:2011" value="cenc"/><BaseURL>v.mp4</BaseURL>"#,
    );
    assert_eq!(
        parse(&mpd("", &protected)),
        Err(DashUnsupported::Protected.into())
    );
    let xlink = mpd(r#"xmlns:xlink="http://www.w3.org/1999/xlink""#, &ok_set).replace(
        "<Period>",
        r#"<Period xlink:href="https://evil.example.test/p.xml">"#,
    );
    assert_eq!(parse(&xlink), Err(DashUnsupported::Xlink.into()));
    assert_eq!(
        parse(&mpd("", &ok_set).replace("urn:mpeg:dash:schema:mpd:2011", "urn:example:other")),
        Err(DashParseError::Malformed("MPD namespace"))
    );
}

#[test]
fn rejects_dtd_entities_processing_instructions_and_xinclude() {
    let ok = mpd("", &video_set("<BaseURL>v.mp4</BaseURL>"));
    let doctype = ok.replace(
        "<MPD ",
        "<!DOCTYPE MPD [<!ENTITY x SYSTEM \"file:///etc/passwd\">]><MPD ",
    );
    assert_eq!(parse(&doctype), Err(DashForbidden::Doctype.into()));
    let entity = ok.replace("v.mp4", "&x;");
    assert_eq!(parse(&entity), Err(DashForbidden::EntityReference.into()));
    let attr_entity = ok.replace(r#"id="v1""#, r#"id="&x;""#);
    assert_eq!(
        parse(&attr_entity),
        Err(DashForbidden::EntityReference.into())
    );
    let pi = ok.replace("<Period>", "<?xml-stylesheet href=\"x\"?><Period>");
    assert_eq!(parse(&pi), Err(DashForbidden::ProcessingInstruction.into()));
    let xinclude = ok.replace(
        "<Period>",
        r#"<Period xmlns:xi="http://www.w3.org/2001/XInclude"><xi:include href="other.xml"/>"#,
    );
    assert_eq!(parse(&xinclude), Err(DashForbidden::XInclude.into()));
    assert_eq!(parse("<MPD>"), Err(DashParseError::NotXml));
    assert_eq!(parse("<MPD></Period>"), Err(DashParseError::NotXml));
    assert_eq!(
        parse_mpd(&manifest_url(), b"<MPD \xff/>"),
        Err(DashParseError::NotXml)
    );
}

#[test]
fn rejects_non_http_and_invalid_urls() {
    for base in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "data:video/mp4,AAAA",
    ] {
        let xml = mpd("", &video_set(&format!("<BaseURL>{base}</BaseURL>")));
        assert_eq!(parse(&xml), Err(DashParseError::Url), "{base}");
    }
}

#[test]
fn rejects_malformed_numbers_and_durations() {
    let cases = [
        (
            r#"<SegmentTemplate timescale="0" duration="1" media="$Number$"/>"#,
            "SegmentTemplate@timescale",
        ),
        (
            r#"<SegmentTemplate duration="0" media="$Number$"/>"#,
            "SegmentTemplate@duration",
        ),
        (
            r#"<SegmentTemplate duration="-1" media="$Number$"/>"#,
            "SegmentTemplate@duration",
        ),
        (
            r#"<SegmentTemplate media="$Number$"><SegmentTimeline><S d="0"/></SegmentTimeline></SegmentTemplate>"#,
            "S@d",
        ),
        (
            r#"<SegmentTemplate media="$Number$"><SegmentTimeline><S d="1" r="-2"/></SegmentTimeline></SegmentTemplate>"#,
            "S@r",
        ),
        (
            r#"<SegmentTemplate media="$Number$"><SegmentTimeline><S t="10" d="5"/><S t="12" d="5"/></SegmentTimeline></SegmentTemplate>"#,
            "S@t",
        ),
        (
            r#"<SegmentTemplate media="$Time$"><SegmentTimeline><S t="18446744073709551615" d="2" r="1"/></SegmentTimeline></SegmentTemplate>"#,
            "SegmentTimeline",
        ),
    ];
    for (body, field) in cases {
        assert_eq!(
            parse(&mpd("", &video_set(body))),
            Err(DashParseError::Malformed(field)),
            "{body}"
        );
    }
    let no_bandwidth = mpd(
        "",
        &video_set("<BaseURL>v.mp4</BaseURL>").replace(r#"bandwidth="500000""#, ""),
    );
    assert_eq!(
        parse(&no_bandwidth),
        Err(DashParseError::Malformed("Representation@bandwidth"))
    );
    let huge =
        mpd("", &video_set("<BaseURL>v.mp4</BaseURL>")).replace("PT10S", "PT99999999999999999999S");
    assert_eq!(
        parse(&huge),
        Err(DashParseError::Malformed("MPD@mediaPresentationDuration"))
    );
}

#[test]
fn duration_template_needs_a_period_duration() {
    let body = r#"<SegmentTemplate duration="2" media="$Number$.m4s"/>"#;
    let xml = mpd("", &video_set(body)).replace(r#"mediaPresentationDuration="PT10S""#, "");
    assert_eq!(
        parse(&xml),
        Err(DashParseError::Malformed("Period@duration"))
    );
}

#[test]
fn segment_limits_are_checked_at_the_boundary() -> TestResult {
    let max = MAX_SEGMENTS_PER_REPRESENTATION;
    let timeline = |repeat: u64| {
        mpd(
            "",
            &video_set(&format!(
                r#"<SegmentTemplate media="$Number$.m4s"><SegmentTimeline><S d="1" r="{repeat}"/></SegmentTimeline></SegmentTemplate>"#
            )),
        )
    };
    assert_eq!(
        first(&parse(&timeline(max - 1))?)?.segments.len() as u64,
        max
    );
    assert_eq!(
        parse(&timeline(max)),
        Err(DashLimit::SegmentsPerRepresentation.into())
    );
    assert_eq!(
        parse(&timeline(u64::MAX)),
        Err(DashLimit::SegmentsPerRepresentation.into())
    );
    // Duration based: 20 000 one-tick segments fit; one more tick does not.
    let by_duration = |duration: &str| {
        mpd(
            "",
            &video_set(r#"<SegmentTemplate timescale="1000" duration="1" media="$Number$.m4s"/>"#),
        )
        .replace("PT10S", duration)
    };
    assert_eq!(
        first(&parse(&by_duration("PT20S"))?)?.segments.len() as u64,
        max
    );
    assert_eq!(
        parse(&by_duration("PT20.001S")),
        Err(DashLimit::SegmentsPerRepresentation.into())
    );
    Ok(())
}

#[test]
fn total_segments_are_checked_before_expansion() {
    let rep = |id: usize| {
        format!(
            r#"<Representation id="r{id}" bandwidth="1"><SegmentTemplate media="$RepresentationID$-$Number$.m4s"><SegmentTimeline><S d="1" r="19999"/></SegmentTimeline></SegmentTemplate></Representation>"#
        )
    };
    let fits: String = (0..10).map(rep).collect();
    let set = |reps: &str| {
        format!(r#"<AdaptationSet contentType="video" mimeType="video/mp4">{reps}</AdaptationSet>"#)
    };
    assert!(parse(&mpd("", &set(&fits))).is_ok());
    let over: String = (0..11).map(rep).collect();
    assert_eq!(
        parse(&mpd("", &set(&over))),
        Err(DashLimit::TotalSegments.into())
    );
}

#[test]
fn representation_timeline_and_document_limits() {
    let rep = |i: usize| {
        format!(
            r#"<Representation id="r{i}" bandwidth="1"><BaseURL>v{i}.mp4</BaseURL></Representation>"#
        )
    };
    let reps = |n: usize| -> String { (0..n).map(rep).collect() };
    let set = |n: usize| {
        format!(
            r#"<AdaptationSet contentType="video" mimeType="video/mp4">{}</AdaptationSet>"#,
            reps(n)
        )
    };
    assert!(parse(&mpd("", &set(MAX_REPRESENTATIONS))).is_ok());
    assert_eq!(
        parse(&mpd("", &set(MAX_REPRESENTATIONS + 1))),
        Err(DashLimit::Representations.into())
    );

    let entries = |n: usize| -> String { "<S d=\"1\"/>".repeat(n) };
    let timeline = |n: usize| {
        mpd(
            "",
            &video_set(&format!(
                r#"<SegmentTemplate media="$Number$.m4s"><SegmentTimeline>{}</SegmentTimeline></SegmentTemplate>"#,
                entries(n)
            )),
        )
    };
    assert!(parse(&timeline(MAX_TIMELINE_ENTRIES)).is_ok());
    assert_eq!(
        parse(&timeline(MAX_TIMELINE_ENTRIES + 1)),
        Err(DashLimit::TimelineEntries.into())
    );

    // MPD + Period + AdaptationSet + Representation, then nested extras.
    let nested = |depth: usize| {
        let open = "<X>".repeat(depth);
        let close = "</X>".repeat(depth);
        mpd(
            "",
            &video_set(&format!("<BaseURL>v.mp4</BaseURL>{open}{close}")),
        )
    };
    assert!(parse(&nested(MAX_DEPTH - 4)).is_ok());
    assert_eq!(parse(&nested(MAX_DEPTH - 3)), Err(DashLimit::Depth.into()));

    let base = mpd("", &video_set("<BaseURL>v.mp4</BaseURL>"));
    let used = 5; // MPD, Period, AdaptationSet, Representation, BaseURL
    let with_extra =
        |n: usize| base.replace("</Period>", &format!("{}</Period>", "<X/>".repeat(n)));
    assert!(parse(&with_extra(MAX_ELEMENTS - used)).is_ok());
    assert_eq!(
        parse(&with_extra(MAX_ELEMENTS - used + 1)),
        Err(DashLimit::Elements.into())
    );

    let long_attr = base.replace(
        r#"id="v1""#,
        &format!(r#"id="{}""#, "v".repeat(8 * 1024 + 1)),
    );
    assert_eq!(parse(&long_attr), Err(DashLimit::AttributeBytes.into()));
    let long_text = base.replace("v.mp4", &"v".repeat(8 * 1024 + 1));
    assert_eq!(parse(&long_text), Err(DashLimit::TextBytes.into()));
    let too_big = vec![b' '; MAX_MPD_BYTES + 1];
    assert_eq!(
        parse_mpd(&manifest_url(), &too_big),
        Err(DashParseError::TooLarge)
    );
}

#[test]
fn errors_and_debug_never_show_urls_or_values() -> TestResult {
    let secret = "SESSIONID=synthetic-cookie-value";
    let errors = [
        parse(&mpd(
            "",
            &video_set(&format!("<BaseURL>javascript:{secret}</BaseURL>")),
        )),
        parse(&mpd(
            "",
            &video_set(&format!(r#"<SegmentTemplate media="$Bad{secret}$"/>"#)),
        )),
        parse(&mpd(&format!(r#"type="{secret}""#), "").replace(r#"type="static" "#, "")),
    ];
    for result in errors {
        let err = result.err().ok_or("expected an error")?;
        assert!(!err.to_string().contains("synthetic"), "{err}");
        assert!(!format!("{err:?}").contains("synthetic"), "{err:?}");
    }
    let manifest = parse(&mpd(
        "",
        &video_set(&format!("<BaseURL>v.mp4?{secret}</BaseURL>")),
    ))?;
    let debug = format!("{manifest:?}");
    assert!(!debug.contains("synthetic"), "{debug}");
    assert!(!debug.contains("cdn.example.test"), "{debug}");
    Ok(())
}

#[test]
fn validates_selections() -> TestResult {
    let sets = r#"<AdaptationSet mimeType="video/mp4" codecs="avc1.4d401f,mp4a.40.2"><Representation id="m" bandwidth="1"><BaseURL>m.mp4</BaseURL></Representation></AdaptationSet>
<AdaptationSet contentType="audio" mimeType="audio/mp4"><Representation id="a" bandwidth="1"><BaseURL>a.mp4</BaseURL></Representation></AdaptationSet>"#;
    let manifest = parse(&mpd("", sets))?;
    let select = |primary, audio| manifest.validate_selection(DashSelection { primary, audio });
    assert_eq!(select(0, None), Ok(()));
    assert_eq!(select(0, Some(1)), Err(DashSelectionError::AudioWithMuxed));
    assert_eq!(select(1, None), Err(DashSelectionError::NotPrimary));
    assert_eq!(select(0, Some(0)), Err(DashSelectionError::NotAudio));
    assert_eq!(select(2, None), Err(DashSelectionError::OutOfRange));
    assert_eq!(select(0, Some(9)), Err(DashSelectionError::OutOfRange));
    Ok(())
}
