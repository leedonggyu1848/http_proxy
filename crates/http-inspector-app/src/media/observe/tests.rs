use super::*;
use crate::settings::MediaQuality;
use http_inspector_exchange::{BodyLifecycle, ExchangeBuilder, ResponseFixture};

type TestResult = Result<(), Box<dyn std::error::Error>>;
const VOD: &str =
    "#EXTM3U\n#EXTINF:10,\na.ts\n#EXTINF:10,\nb.ts\n#EXTINF:10,\nc.ts\n#EXT-X-ENDLIST";
const MASTER: &str = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=2000,RESOLUTION=1920x1080\nhigh.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=1000,RESOLUTION=1280x720\nlow.m3u8";
const INIT: &str =
    "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:15,\na.m4s\n#EXTINF:15,\nb.m4s\n#EXT-X-ENDLIST";

struct Playback {
    settings: MediaSettings,
    detector: Detector,
    session: SessionId,
}

impl Playback {
    fn new(mode: DownloadMode) -> Self {
        Self {
            settings: MediaSettings {
                mode,
                ..MediaSettings::default()
            },
            detector: Detector::default(),
            session: SessionId::next(),
        }
    }

    fn get(&mut self, path: &str, body: &str) -> Result<Vec<Event>, Box<dyn std::error::Error>> {
        let url = format!("http://cdn.test/{path}");
        let record = ExchangeBuilder::http(Method::GET, &url)?
            .session(self.session)
            .respond(
                ResponseFixture::new(StatusCode::OK)
                    .body(body.as_bytes().to_vec(), BodyLifecycle::Complete),
            )?;
        Ok(self
            .detector
            .observe(&[record], &self.settings, &Storage::unavailable()))
    }

    // Simulate the end of the initial buffering burst without sleeping.
    fn after_buffering(
        &mut self,
        path: &str,
        body: &str,
    ) -> Result<Vec<Event>, Box<dyn std::error::Error>> {
        let mut events = self.get(path, body)?;
        for candidate in &mut self.detector.candidates {
            candidate.updated -= BUFFER_QUIET;
        }
        events.extend(self.detector.tick(&self.settings));
        Ok(events)
    }

    fn silent(&mut self, path: &str, body: &str) -> TestResult {
        assert!(
            self.get(path, body)?.is_empty(),
            "unexpected event for {path}"
        );
        Ok(())
    }
}

fn ready(events: Vec<Event>) -> Result<Ready, &'static str> {
    events
        .into_iter()
        .find_map(|event| match event {
            Event::Ready { job, .. } | Event::Full { job, .. } => Some(job),
            _ => None,
        })
        .ok_or("missing ready event")
}

fn recording(events: &[Event]) -> Result<RecordId, &'static str> {
    let Some(Event::Recording(r)) = events.first() else {
        return Err("missing recording");
    };
    Ok(r.id)
}

#[test]
fn only_distinct_same_session_playback_triggers_once() -> TestResult {
    let mut p = Playback::new(DownloadMode::Full);
    p.silent("a.ts", "a")?;
    p.silent("title.m3u8?sig=1", VOD)?;
    p.silent("a.ts", "a")?;
    let original = p.session;
    p.session = SessionId::next();
    p.silent("b.ts", "b")?;
    p.session = original;
    let replay = ExchangeBuilder::http(Method::GET, "http://cdn.test/b.ts")?
        .session(original)
        .replay_of(RecordId::next())
        .respond(
            ResponseFixture::new(StatusCode::OK).body(b"b".to_vec(), BodyLifecycle::Complete),
        )?;
    assert!(
        p.detector
            .observe(&[replay], &p.settings, &Storage::unavailable())
            .is_empty()
    );
    let job = ready(p.after_buffering("b.ts", "b")?)?;
    assert_eq!(job.origins.len(), 1);
    let Plan::Hls(plan) = job.plan else {
        return Err("expected HLS".into());
    };
    assert_eq!(plan.suggested_file_name, "title.mp4");
    assert_eq!((plan.cached_count, plan.missing_count), (2, 1));
    assert!(plan.reference.is_none());
    assert!(
        matches!(plan.segments.last().map(|s| &s.source),Some(hls::SegmentSource::Fetch {headers}) if headers.is_empty())
    );
    let id = p.detector.candidates.first().ok_or("missing playback")?.id;
    p.detector.cancel(id);
    p.silent("title.m3u8?sig=2", VOD)?;
    p.silent("c.ts", "c")
}

#[test]
fn rejects_off_short_protected_and_unobserved_origins() -> TestResult {
    for (mode, manifest) in [
        (DownloadMode::Off, VOD.to_owned()),
        (DownloadMode::Full, VOD.replace("10,", "9,")),
        (DownloadMode::Full, VOD.replace("10,", "NaN,")),
        (
            DownloadMode::Full,
            VOD.replace("c.ts", "https://elsewhere.test/c.ts"),
        ),
        (
            DownloadMode::Full,
            VOD.replace("#EXTM3U", "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key\""),
        ),
    ] {
        let mut p = Playback::new(mode);
        p.silent("title.m3u8", &manifest)?;
        p.silent("a.ts", "a")?;
        p.silent("b.ts", "b")?;
    }
    let mut p = Playback::new(DownloadMode::Full);
    p.settings.exclude_domains = vec!["cdn.test".to_owned()];
    p.silent("title.m3u8", VOD)?;
    p.silent("a.ts", "a")?;
    p.silent("b.ts", "b")
}

#[test]
fn protected_master_suppresses_clear_looking_child() -> TestResult {
    let mut p = Playback::new(DownloadMode::Full);
    p.silent(
        "master.m3u8",
        &MASTER.replace(
            "#EXTM3U",
            "#EXTM3U\n#EXT-X-SESSION-KEY:METHOD=SAMPLE-AES,URI=\"key\"",
        ),
    )?;
    p.silent("low.m3u8", VOD)?;
    p.silent("a.ts", "a")?;
    p.silent("b.ts", "b")
}

#[test]
fn master_uses_played_variant_or_highest_captured_within_cap() -> TestResult {
    for (quality, expected) in [
        (MediaQuality::Current, 720),
        (MediaQuality::Highest, 1080),
        (MediaQuality::UpTo720, 720),
        (MediaQuality::UpTo1080, 1080),
    ] {
        let mut p = Playback::new(DownloadMode::Full);
        p.settings.quality = quality;
        p.silent("master.m3u8", MASTER)?;
        p.silent("high.m3u8", &VOD.replace(".ts", "1.ts"))?;
        p.silent("low.m3u8", VOD)?;
        p.silent("a1.ts", "a")?;
        let job = ready(p.after_buffering("b.ts", "b")?)?;
        assert_eq!(job.quality, Some(expected));
        let id = p.detector.candidates.first().ok_or("missing playback")?.id;
        p.detector.cancel(id);
        p.silent("high.m3u8", &VOD.replace(".ts", "1.ts"))?;
        p.silent("b1.ts", "b")?;
    }
    Ok(())
}

#[test]
fn capture_requires_init_and_finishes_on_last_required_body() -> TestResult {
    let mut p = Playback::new(DownloadMode::Playback);
    p.silent("title.m3u8", INIT)?;
    p.silent("a.m4s", "a")?;
    let id = recording(&p.get("b.m4s", "b")?)?;
    assert!(matches!(p.detector.stop(id), Event::Incomplete(_)));
    let mut p = Playback::new(DownloadMode::Playback);
    p.silent("title.m3u8", INIT)?;
    p.silent("init.mp4", "init")?;
    p.silent("b.m4s", "b")?;
    let events = p.get("a.m4s", "a")?;
    let id = recording(&events)?;
    assert!(matches!(events.last(),Some(Event::Ready {recording:i,..}) if *i == id));
    let job = ready(events)?;
    assert!(job.origins.is_empty() && !job.partial);
    let Plan::Hls(plan) = job.plan else {
        return Err("expected HLS".into());
    };
    assert_eq!(plan.segments.len(), 3);
    for (index, s) in plan.segments.iter().enumerate() {
        assert!(s.is_cached());
        assert_eq!(s.segment.index, index);
    }
    Ok(())
}

#[test]
fn inactivity_saves_seek_gaps_in_manifest_order_and_never_fetches() -> TestResult {
    let mut p = Playback::new(DownloadMode::Playback);
    p.silent("title.m3u8", VOD)?;
    p.silent("c.ts", "c")?;
    let events = p.get("a.ts", "a")?;
    assert!(
        matches!(events.as_slice(), [Event::Recording(r)] if r.segments==2 && r.bytes==2 && !r.live)
    );
    for candidate in &mut p.detector.candidates {
        candidate.updated -= IDLE;
    }
    let job = ready(p.detector.tick(&p.settings))?;
    assert!(job.origins.is_empty() && job.partial);
    let Plan::Hls(plan) = job.plan else {
        return Err("expected HLS".into());
    };
    assert_eq!(plan.cached_count, 2);
    assert_eq!(plan.missing_count, 0);
    assert_eq!(
        plan.segments.first().map(|s| s.segment.url.path()),
        Some("/a.ts")
    );
    assert_eq!(
        plan.segments.last().map(|s| s.segment.url.path()),
        Some("/c.ts")
    );
    Ok(())
}

#[test]
fn live_hls_rolls_until_endlist_or_cancel() -> TestResult {
    let mut p = Playback::new(DownloadMode::Full);
    let first = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:15\n#EXTINF:3,\na.ts\n#EXTINF:3,\nb.ts";
    let second = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:16\n#EXTINF:3,\nb.ts\n#EXTINF:3,\nc.ts";
    p.silent("live.m3u8", first)?;
    p.silent("a.ts", "a")?;
    let id = recording(&p.get("b.ts", "b")?)?;
    assert_eq!(recording(&p.get("live.m3u8", second)?)?, id);
    assert_eq!(recording(&p.get("c.ts", "c")?)?, id);
    let job = ready(p.get("live.m3u8", &format!("{second}\n#EXT-X-ENDLIST"))?)?;
    assert!(job.origins.is_empty() && !job.partial);
    let Plan::Hls(plan) = job.plan else {
        return Err("expected HLS".into());
    };
    assert_eq!(plan.cached_count, 3);
    let mut p = Playback::new(DownloadMode::Playback);
    p.silent("live.m3u8", first)?;
    p.silent("a.ts", "a")?;
    let id = recording(&p.get("b.ts", "b")?)?;
    p.detector.cancel(id);
    p.silent("live.m3u8", second)
}

fn mpd(kind: &str, first: u8, audio: bool) -> String {
    let track = |t: &str, n: u8, duration: u8| {
        use std::fmt::Write;
        let mut segments = String::new();
        for i in first..first + n {
            let _ = write!(&mut segments, r#"<SegmentURL media="{t}{i}.m4s"/>"#);
        }
        format!(
            r#"<AdaptationSet contentType="{t}" mimeType="{t}/mp4"><Representation id="{t}" bandwidth="2000" height="720"><SegmentList duration="{duration}"><Initialization sourceURL="{t}.mp4"/>{segments}</SegmentList></Representation></AdaptationSet>"#
        )
    };
    let audio = if audio {
        track("audio", 6, 5)
    } else {
        String::new()
    };
    format!(
        r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="{kind}" mediaPresentationDuration="PT30S"><Period>{}{audio}</Period></MPD>"#,
        track("video", 3, 10)
    )
}

#[test]
fn dash_keeps_complete_audio_even_when_boundaries_differ() -> TestResult {
    let mut p = Playback::new(DownloadMode::Playback);
    p.silent("film.mpd", &mpd("static", 1, true))?;
    for path in [
        "audio.mp4",
        "video.mp4",
        "video1.m4s",
        "audio1.m4s",
        "audio2.m4s",
        "audio3.m4s",
        "audio4.m4s",
        "audio5.m4s",
        "audio6.m4s",
    ] {
        p.silent(path, "x")?;
    }
    let id = recording(&p.get("video2.m4s", "y")?)?;
    let events = p.get("video3.m4s", "z")?;
    assert_eq!(recording(&events)?, id);
    let job = ready(events)?;
    assert!(job.origins.is_empty() && !job.partial);
    let Plan::Dash(plan) = job.plan else {
        return Err("expected DASH".into());
    };
    assert_eq!(plan.audio.as_ref().map(|a| a.cached_count), Some(7));
    assert_eq!((plan.cached_count, plan.missing_count), (11, 0));
    Ok(())
}

#[test]
fn dash_partial_keeps_only_synchronized_audio() -> TestResult {
    for matched in [true, false] {
        let mut p = Playback::new(DownloadMode::Playback);
        p.silent("film.mpd", &mpd("static", 1, true))?;
        for path in [
            "audio.mp4",
            "video.mp4",
            "video1.m4s",
            "audio1.m4s",
            "audio2.m4s",
            "audio5.m4s",
        ] {
            p.silent(path, "x")?;
        }
        if matched {
            p.silent("audio6.m4s", "x")?;
        }
        let id = recording(&p.get("video3.m4s", "z")?)?;
        let job = ready(vec![p.detector.stop(id)])?;
        assert!(job.partial && job.origins.is_empty());
        let Plan::Dash(plan) = job.plan else {
            return Err("expected DASH".into());
        };
        assert_eq!(plan.audio.is_some(), matched);
        assert_eq!(plan.missing_count, 0);
    }
    Ok(())
}

#[test]
fn dynamic_dash_deduplicates_overlapping_windows_and_never_fetches() -> TestResult {
    let mut p = Playback::new(DownloadMode::Full);
    p.silent("live.mpd", &mpd("dynamic", 1, false))?;
    p.silent("video.mp4", "i")?;
    p.silent("video1.m4s", "a")?;
    let id = recording(&p.get("video2.m4s", "b")?)?;
    assert_eq!(
        recording(&p.get("live.mpd", &mpd("dynamic", 2, false))?)?,
        id
    );
    for path in ["video3.m4s", "video4.m4s"] {
        assert_eq!(recording(&p.get(path, "x")?)?, id);
    }
    let job = ready(vec![p.detector.stop(id)])?;
    assert!(job.origins.is_empty() && job.partial);
    let Plan::Dash(plan) = job.plan else {
        return Err("expected DASH".into());
    };
    assert_eq!((plan.cached_count, plan.missing_count), (5, 0));
    Ok(())
}

#[test]
fn dash_primary_evidence_controls_auto_fetch_and_caps() -> TestResult {
    let low = mpd("static", 1, false);
    let start = low.find("<AdaptationSet").ok_or("missing video")?;
    let end = low.find("</Period>").ok_or("missing period")?;
    let high = low
        .get(start..end)
        .ok_or("invalid fixture")?
        .replace("720", "1080")
        .replace("video1", "high1")
        .replace("video2", "high2")
        .replace("video3", "high3")
        .replace("id=\"video\"", "id=\"high\"");
    let manifest = low.replace("</Period>", &format!("{high}</Period>"));
    for (quality, height) in [
        (MediaQuality::Current, 720),
        (MediaQuality::Highest, 1080),
        (MediaQuality::UpTo720, 720),
    ] {
        let mut p = Playback::new(DownloadMode::Full);
        p.settings.quality = quality;
        p.silent("vod.mpd", &manifest)?;
        p.silent("high1.m4s", "x")?;
        let job = ready(p.after_buffering("video2.m4s", "x")?)?;
        assert_eq!(job.quality, Some(height));
        assert_eq!(job.origins.len(), 1);
    }
    Ok(())
}

#[test]
fn reordered_dash_pins_selected_track_and_finishes_before_incompatible_update() -> TestResult {
    let mut p = Playback::new(DownloadMode::Full);
    let initial = mpd("dynamic", 1, false);
    p.silent("live.mpd", &initial)?;
    p.silent("video.mp4", "init")?;
    p.silent("video1.m4s", "a")?;
    let id = recording(&p.get("video2.m4s", "b")?)?;
    let next = mpd("dynamic", 2, false);
    let other = next
        .replace("720", "1080")
        .replace("id=\"video\"", "id=\"other\"")
        .replace("media=\"video", "media=\"high")
        .replace("video.mp4", "other.mp4");
    let extra = other
        .split_once("<Period>")
        .and_then(|(_, s)| s.split_once("</Period>"))
        .ok_or("invalid fixture")?
        .0;
    let reordered = next.replace("<Period>", &format!("<Period>{extra}"));
    assert_eq!(recording(&p.get("live.mpd", &reordered)?)?, id);
    assert_eq!(recording(&p.get("video3.m4s", "c")?)?, id);
    let job = ready(p.get("live.mpd", &other)?)?;
    assert!(job.partial && job.origins.is_empty());
    let Plan::Dash(plan) = job.plan else {
        return Err("expected DASH".into());
    };
    assert_eq!(plan.primary.representation_id, "video");
    assert_eq!(plan.cached_count, 4);
    Ok(())
}

#[test]
fn hls_reorders_and_rotates_signatures_without_mixing_bodies() -> TestResult {
    let mut p = Playback::new(DownloadMode::Playback);
    let manifest = VOD
        .replace("#EXT-X-ENDLIST", "")
        .replace(".ts", ".ts?sig=old");
    p.silent("low.m3u8", &manifest)?;
    p.silent("master.m3u8", MASTER)?;
    p.silent("a.ts?sig=old", "a")?;
    let id = recording(&p.get("b.ts?sig=old", "b")?)?;
    let reordered = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1000,RESOLUTION=1280x720\nlow.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=2000,RESOLUTION=1920x1080\nhigh.m3u8";
    assert_eq!(recording(&p.get("master.m3u8", reordered)?)?, id);
    assert_eq!(
        recording(&p.get("low.m3u8", &manifest.replace("old", "new"))?)?,
        id
    );
    p.silent("c.ts?sig=old", "no")?;
    assert_eq!(recording(&p.get("c.ts?sig=new", "yes")?)?, id);
    let job = ready(p.detector.finish_all(&p.settings))?;
    assert!(job.origins.is_empty() && job.partial);
    assert_eq!(job.quality, Some(720));
    let Plan::Hls(plan) = job.plan else {
        return Err("expected HLS".into());
    };
    assert_eq!(plan.cached_count, 3);
    assert!(
        plan.segments
            .first()
            .is_some_and(|s| s.segment.url.as_str().ends_with("sig=old"))
    );
    assert!(
        plan.segments
            .last()
            .is_some_and(|s| s.segment.url.as_str().ends_with("sig=new"))
    );
    assert!(p.detector.finish_all(&p.settings).is_empty());
    Ok(())
}

#[test]
fn incompatible_init_preserves_playable_prefix() -> TestResult {
    let mut p = Playback::new(DownloadMode::Playback);
    let manifest = INIT.replace("#EXT-X-ENDLIST", "");
    p.silent("live.m3u8", &manifest)?;
    p.silent("init.mp4", "init")?;
    p.silent("a.m4s", "a")?;
    recording(&p.get("b.m4s", "b")?)?;
    let job = ready(p.get("live.m3u8", &manifest.replace("init.mp4", "changed.mp4"))?)?;
    assert!(job.partial && job.origins.is_empty());
    let Plan::Hls(plan) = job.plan else {
        return Err("expected HLS".into());
    };
    assert_eq!(plan.cached_count, 3);
    Ok(())
}

#[test]
fn highest_skips_unobserved_origins_instead_of_fetching_them() -> TestResult {
    let mut p = Playback::new(DownloadMode::Full);
    p.settings.quality = MediaQuality::Highest;
    p.silent("master.m3u8", MASTER)?;
    let high = VOD
        .replace("a.ts", "high-a.ts")
        .replace("b.ts", "high-b.ts")
        .replace("c.ts", "http://other.test/c.ts");
    p.silent("high.m3u8", &high)?;
    p.silent("low.m3u8", VOD)?;
    p.silent("a.ts", "a")?;
    let job = ready(p.after_buffering("b.ts", "b")?)?;
    assert_eq!(job.quality, Some(720));
    assert!(job.origins.iter().all(|o| o.host() == "cdn.test"));
    Ok(())
}

#[test]
fn domain_deletion_forgets_pending_evidence_and_preserves_other_recordings() -> TestResult {
    let mut p = Playback::new(DownloadMode::Playback);
    p.silent("music/index.m3u8", VOD)?;
    p.silent("music/a.ts", "a")?;
    let id = recording(&p.get("music/b.ts", "b")?)?;
    p.silent("other/index.m3u8", VOD)?;
    p.silent("other/a.ts", "a")?;
    let (_, deleted, _) = p.detector.recent.back().ok_or("missing deleted record")?;
    p.detector.records_removed(&HashSet::from([deleted.id()]));
    p.silent("other/index.m3u8", VOD)?;
    p.silent("other/b.ts", "b")?;
    assert!(matches!(p.detector.stop(id), Event::Ready {recording: found, ..} if found == id));
    Ok(())
}

const LIVE_TEMPLATE: &str = r#"<MPD type="dynamic">
 <Period>
  <SegmentTemplate duration="2000" timescale="1000" startNumber="50"
      initialization="$RepresentationID$/init.mp4"
      media="$RepresentationID$/$Number%08d$.m4s?sig=private"/>
  <AdaptationSet contentType="video" mimeType="video/mp4">
   <Representation id="v" bandwidth="1234"/>
  </AdaptationSet>
  <AdaptationSet contentType="audio" mimeType="audio/mp4">
   <Representation id="a" bandwidth="64"/>
  </AdaptationSet>
 </Period>
</MPD>"#;

#[test]
fn open_template_saves_only_observed_numbers_in_presentation_order() -> TestResult {
    for aligned in [true, false] {
        let mut p = Playback::new(DownloadMode::Full);
        p.silent("v/01234568.m4s?sig=private", "b")?;
        p.silent("live.mpd", LIVE_TEMPLATE)?;
        p.silent("v/init.mp4", "i")?;
        p.silent("a/init.mp4", "i")?;
        p.silent("v/01234567.m4s?sig=other", "bad")?;
        p.silent("v/01234568.m4s?sig=private", "repeat")?;
        p.silent("a/01234568.m4s?sig=private", "a2")?;
        let audio = if aligned {
            "a/01234567.m4s?sig=private"
        } else {
            "a/01234569.m4s?sig=private"
        };
        p.silent(audio, "a1")?;
        let id = recording(&p.get("v/01234567.m4s?sig=private", "a")?)?;
        assert_eq!(recording(&p.get("live.mpd", LIVE_TEMPLATE)?)?, id);
        assert_eq!(recording(&p.get("v/01234566.m4s?sig=private", "z")?)?, id);
        assert_eq!(recording(&p.get("a/01234566.m4s?sig=private", "a0")?)?, id);
        let job = ready(vec![p.detector.stop(id)])?;
        assert!(job.origins.is_empty() && job.partial);
        let Plan::Dash(plan) = job.plan else {
            return Err("expected DASH".into());
        };
        assert_eq!(plan.audio.is_some(), aligned);
        assert_eq!(plan.missing_count, 0);
        assert!(
            plan.tracks()
                .flat_map(|t| &t.segments)
                .all(dash::DashSegmentPlan::is_cached)
        );
        assert!(!format!("{plan:?}").contains("private"));
        let paths: Vec<_> = plan.primary.segments.iter().map(|s| s.url.path()).collect();
        assert_eq!(
            paths,
            [
                "/v/init.mp4",
                "/v/01234566.m4s",
                "/v/01234567.m4s",
                "/v/01234568.m4s"
            ]
        );
    }
    Ok(())
}

#[test]
fn open_template_requires_init_and_rejects_ambiguous_or_protected_traffic() -> TestResult {
    let mut p = Playback::new(DownloadMode::Playback);
    p.silent("live.mpd", LIVE_TEMPLATE)?;
    p.silent("v/00000051.m4s?sig=private", "a")?;
    let id = recording(&p.get("v/00000052.m4s?sig=private", "b")?)?;
    assert!(matches!(p.detector.stop(id), Event::Incomplete(_)));
    for template in [
        LIVE_TEMPLATE.replace("<Period>", "<Period><ContentProtection/>"),
        LIVE_TEMPLATE.replace(r#"media="$RepresentationID$/"#, r#"media="v/"#),
    ] {
        let mut p = Playback::new(DownloadMode::Playback);
        p.silent("live.mpd", &template)?;
        p.silent("v/init.mp4", "i")?;
        p.silent("v/00000051.m4s?sig=private", "a")?;
        p.silent("v/00000052.m4s?sig=private", "b")?;
        assert!(p.detector.finish_all(&p.settings).is_empty());
    }
    Ok(())
}

#[test]
fn final_live_manifest_waits_for_the_last_media_response() -> TestResult {
    for hls in [true, false] {
        let mut p = Playback::new(DownloadMode::Full);
        let (url, last, ended) = if hls {
            let first = VOD.split("#EXTINF:10,\nc.ts").next().ok_or("fixture")?;
            p.silent("live.m3u8", first)?;
            p.silent("a.ts", "a")?;
            recording(&p.get("b.ts", "b")?)?;
            ("live.m3u8", "c.ts", VOD.to_owned())
        } else {
            p.silent("live.mpd", &mpd("dynamic", 1, false))?;
            p.silent("video.mp4", "init")?;
            p.silent("video1.m4s", "a")?;
            recording(&p.get("video2.m4s", "b")?)?;
            ("live.mpd", "video3.m4s", mpd("static", 1, false))
        };
        assert!(matches!(
            p.get(url, &ended)?.as_slice(),
            [Event::Recording(_)]
        ));
        let job = ready(p.get(last, "c")?)?;
        assert!(job.origins.is_empty() && !job.partial);
        match job.plan {
            Plan::Hls(plan) => assert_eq!(plan.cached_count, 3),
            Plan::Dash(plan) => assert_eq!(plan.cached_count, 4),
        }
    }
    Ok(())
}

#[test]
fn full_download_reuses_the_entire_batch_and_checks_late_master_protection() -> TestResult {
    for protected in [false, true] {
        let mut p = Playback::new(DownloadMode::Full);
        p.silent("low.m3u8", VOD)?;
        let mut batch = Vec::new();
        for path in ["a.ts", "b.ts", "c.ts", "master.m3u8"] {
            let body = match path {
                "master.m3u8" if protected => MASTER.replace(
                    "#EXTM3U",
                    "#EXTM3U\n#EXT-X-SESSION-KEY:METHOD=AES-128,URI=\"secret\"",
                ),
                "master.m3u8" => MASTER.to_owned(),
                _ => path.to_owned(),
            };
            let record = ExchangeBuilder::http(Method::GET, format!("http://cdn.test/{path}"))?
                .session(p.session)
                .respond(
                    ResponseFixture::new(StatusCode::OK)
                        .body(body.into_bytes(), BodyLifecycle::Complete),
                )?;
            batch.push(record);
        }
        let events = p
            .detector
            .observe(&batch, &p.settings, &Storage::unavailable());
        if protected {
            assert!(events.is_empty());
        } else {
            let job = ready(events)?;
            assert_eq!(job.quality, Some(720));
            let Plan::Hls(plan) = job.plan else {
                return Err("expected HLS".into());
            };
            assert_eq!((plan.cached_count, plan.missing_count), (3, 0));
        }
    }
    Ok(())
}

#[test]
fn hls_and_dash_are_independent_even_in_one_session() -> TestResult {
    use crate::settings::DownloadFormat;
    for format in DownloadFormat::STREAMS {
        let mut p = Playback::new(DownloadMode::Full);
        p.settings.formats = [format].into();
        p.silent("title.m3u8", VOD)?;
        p.silent("film.mpd", &mpd("static", 1, false))?;
        p.silent("a.ts", "a")?;
        p.silent("video.mp4", "init")?;
        p.silent("video1.m4s", "a")?;
        let hls = p.after_buffering("b.ts", "b")?;
        let dash = p.after_buffering("video2.m4s", "b")?;
        if format == DownloadFormat::Hls {
            assert!(matches!(ready(hls)?.plan, Plan::Hls(_)));
            assert!(dash.is_empty());
        } else {
            assert!(hls.is_empty());
            assert!(matches!(ready(dash)?.plan, Plan::Dash(_)));
        }
    }
    Ok(())
}

#[test]
fn an_interrupted_live_recording_does_not_restart_from_recent_segments() -> TestResult {
    let mut p = Playback::new(DownloadMode::Playback);
    let live = VOD.replace("#EXT-X-ENDLIST", "");
    p.silent("concert.m3u8?sig=1", &live)?;
    p.silent("a.ts", "a")?;
    recording(&p.get("b.ts", "b")?)?;
    let partial = ready(p.get("concert.m3u8?sig=2", "#EXTM3U\n#EXT-X-TARGETDURATION:10")?)?;
    assert!(partial.partial && partial.origins.is_empty());
    p.silent("concert.m3u8?sig=3", &live)?;
    p.silent("c.ts", "c")?;
    assert!(p.detector.finish_all(&p.settings).is_empty());
    Ok(())
}

#[test]
fn dash_keeps_the_first_observed_audio_before_and_after_video_starts() -> TestResult {
    check_audio_selection(true)?;
    check_audio_selection(false)
}

fn check_audio_selection(audio_first: bool) -> TestResult {
    let mut p = Playback::new(DownloadMode::Playback);
    let initial = mpd("dynamic", 1, true);
    let start = initial
        .find(r#"<AdaptationSet contentType="audio""#)
        .ok_or("missing audio")?;
    let end = initial.find("</Period>").ok_or("missing period")?;
    let dubbed = initial
        .get(start..end)
        .ok_or("bad audio fixture")?
        .replace("id=\"audio\"", "id=\"dub\"")
        .replace("audio.mp4", "dub.mp4")
        .replace("media=\"audio", "media=\"dub");
    let manifest = initial.replace("</Period>", &format!("{dubbed}</Period>"));
    p.silent("film.mpd", &manifest)?;
    p.silent("video.mp4", "init")?;
    p.silent("video1.m4s", "v1")?;
    let mut id = if audio_first {
        None
    } else {
        Some(recording(&p.get("video2.m4s", "v2")?)?)
    };
    // Preloading a different track must not displace synchronized audio,
    // regardless of when the second video segment arrives.
    for path in [
        "dub.mp4",
        "dub1.m4s",
        "dub2.m4s",
        "dub3.m4s",
        "dub4.m4s",
        "audio.mp4",
        "audio5.m4s",
    ] {
        if let Some(expected) = id {
            assert_eq!(recording(&p.get(path, "audio")?)?, expected);
        } else {
            p.silent(path, "audio")?;
        }
    }
    if audio_first {
        id = Some(recording(&p.get("video2.m4s", "v2")?)?);
    }
    let job = ready(vec![p.detector.stop(id.ok_or("no recording")?)])?;
    let Plan::Dash(plan) = job.plan else {
        return Err("expected DASH".into());
    };
    let audio = plan.audio.ok_or("lost first audio selection")?;
    assert_eq!(audio.representation_id, "dub");
    assert_eq!(audio.cached_count, 5);
    assert_eq!(plan.missing_count, 0);
    Ok(())
}

#[test]
fn stream_segments_with_image_names_do_not_create_extra_files() -> TestResult {
    use crate::settings::DownloadFormat as F;
    for mode in [DownloadMode::Playback, DownloadMode::Full] {
        for (manifest, body, pieces) in [
            (
                "clip.m3u8",
                VOD.replace(".ts", ".jpg"),
                vec!["a.jpg", "b.jpg", "c.jpg"],
            ),
            (
                "film.mpd",
                mpd("static", 1, false).replace(".m4s", ".jpg"),
                vec!["video.mp4", "video1.jpg", "video2.jpg", "video3.jpg"],
            ),
        ] {
            let mut p = Playback::new(mode);
            p.settings.formats.extend([F::Jpeg, F::Mp4]);
            let mut events = p.get(pieces.first().ok_or("first")?, "first")?;
            events.extend(p.get(manifest, &body)?);
            for piece in pieces.iter().skip(1) {
                events.extend(p.get(piece, "segment")?);
            }
            events.extend(p.get(pieces.last().ok_or("last")?, "segment")?);
            events.extend(p.get("poster.jpg", "photo")?);
            events.extend(p.detector.finish_all(&p.settings));
            let files = events
                .iter()
                .filter_map(|e| match e {
                    Event::File(f) => Some(f.name.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(files, ["poster.jpg"], "{manifest} {mode:?}");
            assert!(super::super::cached(&ready(events)?.plan));
        }
    }
    Ok(())
}

#[test]
fn full_download_claims_only_the_selected_tracks_exact_session_and_urls() -> TestResult {
    use crate::settings::DownloadFormat as F;
    let mut p = Playback::new(DownloadMode::Full);
    p.settings.formats.insert(F::Jpeg);
    let low = VOD.replace(".ts", ".jpg?sig=one");
    p.silent("master.m3u8", MASTER)?;
    p.silent("low.m3u8", &low)?;
    p.silent("high.m3u8", &low.replace("one", "two"))?;
    p.silent("a.jpg?sig=one", "a")?;
    p.silent("b.jpg?sig=one", "b")?;
    // Even if buffering never goes quiet, the download must eventually start.
    let candidate = p
        .detector
        .candidates
        .first_mut()
        .ok_or("missing candidate")?;
    *candidate.plan_pending.as_mut().ok_or("missing deadline")? -= BUFFER_LIMIT;
    assert_eq!(p.detector.wake_after(), Some(Duration::ZERO));
    let job = ready(p.detector.tick(&p.settings))?;
    let Plan::Hls(plan) = job.plan else {
        return Err("expected HLS".into());
    };
    assert_eq!((plan.cached_count, plan.missing_count), (2, 1));
    let id = p.detector.candidates.first().ok_or("missing playback")?.id;
    p.detector.cancel(id);
    assert!(p.detector.candidates.is_empty());
    p.silent("c.jpg?sig=one", "late")?;
    p.silent("c.jpg?sig=two", "distinct URL")?;
    p.session = SessionId::next();
    p.silent("c.jpg?sig=one", "other session")?;
    let events = p.detector.finish_all(&p.settings);
    assert!(matches!(events.as_slice(), [Event::File(a), Event::File(b)]
        if a.name == "c.jpg" && b.name == "c.jpg"));
    Ok(())
}

#[test]
fn explicit_fragments_survive_stream_priority_and_unconfirmed_files_are_released() -> TestResult {
    use crate::settings::DownloadFormat as F;
    let mut p = Playback::new(DownloadMode::Playback);
    p.settings.formats.extend([F::M4s, F::Ts, F::Mp4, F::Jpeg]);
    p.silent("movie.m3u8", INIT)?;
    p.silent("init.mp4", "init")?;
    assert!(matches!(p.get("a.m4s", "a")?.as_slice(), [Event::File(f)] if f.name=="a.m4s"));
    let events = p.get("b.m4s", "b")?;
    assert!(matches!(events.first(), Some(Event::File(f)) if f.name=="b.m4s"));
    assert!(super::super::cached(&ready(events)?.plan));
    p.silent("short.m3u8", &VOD.replace(".ts", ".jpg"))?;
    p.silent("a.jpg", "unconfirmed")?;
    assert!(
        matches!(p.detector.finish_all(&p.settings).as_slice(), [Event::File(f)] if f.name=="a.jpg")
    );
    Ok(())
}

#[test]
fn removed_responses_are_not_saved_after_waiting_for_a_playlist() -> TestResult {
    use crate::settings::DownloadFormat as F;
    let mut p = Playback::new(DownloadMode::Playback);
    p.settings.formats.insert(F::Jpeg);
    p.silent("poster.jpg", "image")?;
    assert!(p.detector.wake_after().is_some());
    let (_, record, _) = p.detector.recent.back().ok_or("missing response")?;
    p.detector.records_removed(&[record.id()].into());
    assert!(p.detector.wake_after().is_none());
    assert!(p.detector.finish_all(&p.settings).is_empty());
    Ok(())
}

#[test]
fn stop_or_cancel_keeps_later_members_of_the_same_track_out_of_files() -> TestResult {
    use crate::settings::DownloadFormat as F;
    for cancel in [false, true] {
        let mut p = Playback::new(DownloadMode::Playback);
        p.settings.formats.insert(F::Jpeg);
        p.silent("movie.m3u8", &VOD.replace(".ts", ".jpg"))?;
        p.silent("a.jpg", "a")?;
        let id = recording(&p.get("b.jpg", "b")?)?;
        if cancel {
            p.detector.cancel(id);
        } else {
            assert!(ready(vec![p.detector.stop(id)])?.partial);
        }
        p.silent("c.jpg", "late")?;
        assert!(p.detector.finish_all(&p.settings).is_empty());
    }
    Ok(())
}

#[test]
fn shared_segments_and_jpeg_mime_take_precedence_over_misleading_ts_suffix() -> TestResult {
    use crate::settings::DownloadFormat as F;
    use http::{HeaderValue, header};
    let mut p = Playback::new(DownloadMode::Full);
    p.settings.formats.extend([F::Jpeg, F::Ts]);
    p.settings.quality = MediaQuality::Highest;
    p.silent("master.m3u8", MASTER)?;
    p.silent("high.m3u8", VOD)?;
    p.silent(
        "low.m3u8",
        &VOD.replace("b.ts", "low.jpg").replace("c.ts", "end.jpg"),
    )?;
    let mut batch = Vec::new();
    for path in ["a.ts", "b.ts", "c.ts", "low.jpg"] {
        let record = ExchangeBuilder::http(Method::GET, format!("http://cdn.test/{path}"))?
            .session(p.session)
            .respond(
                ResponseFixture::new(StatusCode::OK)
                    .header(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"))
                    .body("body", BodyLifecycle::Complete),
            )?;
        batch.push(record);
    }
    let events = p
        .detector
        .observe(&batch, &p.settings, &Storage::unavailable());
    assert_eq!(ready(events)?.quality, Some(1080));
    assert!(
        matches!(p.detector.finish_all(&p.settings).as_slice(), [Event::File(f)] if f.name=="low.jpg")
    );
    Ok(())
}

#[test]
fn a_full_reorder_queue_does_not_release_the_first_video_fragment() -> TestResult {
    check_gallery(0)?;
    check_gallery(crate::session::MAX_RECORDS / 2)
}

fn check_gallery(first_segment: usize) -> TestResult {
    use crate::session::MAX_RECORDS;
    use crate::settings::DownloadFormat as F;
    let mut p = Playback::new(DownloadMode::Playback);
    p.settings.formats.insert(F::Jpeg);
    p.silent("movie.m3u8", &VOD.replace(".ts", ".jpg"))?;
    // Put a full queue's worth of responses after the first segment.
    let second_segment = first_segment + MAX_RECORDS;
    let mut batch = Vec::new();
    for i in 0..=second_segment {
        let path = if i == first_segment {
            "a.jpg".to_owned()
        } else if i == second_segment {
            "b.jpg".to_owned()
        } else {
            format!("poster-{i}.jpg")
        };
        batch.push(
            ExchangeBuilder::http(Method::GET, format!("http://cdn.test/{path}"))?
                .session(p.session)
                .respond(
                    ResponseFixture::new(StatusCode::OK).body("bytes", BodyLifecycle::Complete),
                )?,
        );
    }
    let mut events = Vec::new();
    for records in batch.chunks(MAX_RECORDS) {
        events.extend(
            p.detector
                .observe(records, &p.settings, &Storage::unavailable()),
        );
    }
    events.extend(p.detector.finish_all(&p.settings));
    let mut files = 0;
    for event in &events {
        if let Event::File(file) = event {
            assert!(
                file.name.starts_with("poster-"),
                "stray file: {}",
                file.name
            );
            files += 1;
        }
    }
    assert_eq!(files, batch.len() - 2);
    let Plan::Hls(plan) = ready(events)?.plan else {
        return Err("expected HLS".into());
    };
    assert_eq!((plan.cached_count, plan.missing_count), (2, 0));
    assert_eq!(
        plan.segments.first().map(|s| s.segment.url.path()),
        Some("/a.jpg")
    );
    Ok(())
}

#[test]
fn a_queue_of_only_playlist_members_still_saves_an_unrelated_image() -> TestResult {
    use crate::session::MAX_RECORDS;
    use crate::settings::DownloadFormat as F;
    let mut p = Playback::new(DownloadMode::Playback);
    p.settings.formats.insert(F::Jpeg);
    p.silent("movie.m3u8", &VOD.replace(".ts", ".jpg"))?;
    let first = ExchangeBuilder::http(Method::GET, "http://cdn.test/a.jpg")?
        .session(p.session)
        .respond(ResponseFixture::new(StatusCode::OK).body("bytes", BodyLifecycle::Complete))?;
    let events = p.detector.observe(
        std::iter::repeat_n(&first, MAX_RECORDS),
        &p.settings,
        &Storage::unavailable(),
    );
    assert!(events.is_empty());
    assert!(
        matches!(p.get("poster.jpg", "photo")?.as_slice(), [Event::File(f)] if f.name=="poster.jpg")
    );
    recording(&p.get("b.jpg", "b")?)?;
    assert!(matches!(
        p.detector.finish_all(&p.settings).as_slice(),
        [Event::Ready { .. }]
    ));
    Ok(())
}

#[test]
fn full_download_keeps_playback_until_the_last_browser_response() -> TestResult {
    for dash in [false, true] {
        let mut p = Playback::new(DownloadMode::Full);
        let (second, last) = if dash {
            p.silent("movie.mpd", &mpd("static", 1, false))?;
            p.silent("video.mp4", "init")?;
            p.silent("video1.m4s", "one")?;
            ("video2.m4s", "video3.m4s")
        } else {
            p.silent("movie.m3u8", VOD)?;
            p.silent("a.ts", "one")?;
            ("b.ts", "c.ts")
        };
        let full = p.after_buffering(second, "two")?;
        let [
            Event::Full {
                playback: Some(info),
                job,
            },
        ] = full.as_slice()
        else {
            return Err("missing playback while fetching".into());
        };
        assert!(!super::super::cached(&job.plan));
        let events = p.get(last, "three")?;
        assert_eq!(recording(&events)?, info.id);
        let saved = ready(events)?;
        assert!(saved.origins.is_empty() && !saved.partial && super::super::cached(&saved.plan));
        assert!(p.detector.finish_all(&p.settings).is_empty());
    }
    Ok(())
}

#[test]
fn unknown_fetch_origin_automatically_uses_captured_playback() -> TestResult {
    let mut p = Playback::new(DownloadMode::Full);
    p.silent(
        "movie.m3u8",
        &VOD.replace("c.ts", "https://other.test/c.ts"),
    )?;
    p.silent("a.ts", "a")?;
    let id = recording(&p.after_buffering("b.ts", "b")?)?;
    let saved = ready(vec![p.detector.stop(id)])?;
    assert!(saved.partial && saved.origins.is_empty() && super::super::cached(&saved.plan));
    Ok(())
}

#[test]
fn automatic_playback_respects_quality_cap_after_buffering_and_on_stop() -> TestResult {
    for dash in [false, true] {
        for stop in [false, true] {
            let mut p = Playback::new(DownloadMode::Full);
            p.settings.quality = MediaQuality::UpTo720;
            let second = if dash {
                p.silent("movie.mpd", &mpd("static", 1, false).replace("720", "1080"))?;
                p.silent("video.mp4", "init")?;
                p.silent("video1.m4s", "one")?;
                "video2.m4s"
            } else {
                p.silent("master.m3u8", MASTER)?;
                p.silent("high.m3u8", VOD)?;
                p.silent("a.ts", "one")?;
                "b.ts"
            };
            if stop {
                p.silent(second, "two")?;
            } else {
                assert!(p.after_buffering(second, "two")?.is_empty());
            }
            assert!(p.detector.finish_all(&p.settings).is_empty());
        }
    }
    Ok(())
}

#[test]
fn capped_full_download_never_falls_back_to_higher_playback() -> TestResult {
    let mut p = Playback::new(DownloadMode::Full);
    p.settings.quality = MediaQuality::UpTo720;
    p.silent("master.m3u8", MASTER)?;
    p.silent("low.m3u8", &VOD.replace(".ts", "-low.ts"))?;
    p.silent("high.m3u8", VOD)?;
    p.silent("a.ts", "one")?;
    let events = p.after_buffering("b.ts", "two")?;
    assert!(
        matches!(events.as_slice(), [Event::Full {playback: None, job}] if job.quality == Some(720))
    );
    Ok(())
}
