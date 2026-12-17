//! State, rendering, localization, and manual-credential security tests for [`DashDialog`].
//! Every credential, token, and host here is synthetic.

use eframe::egui::{self, Key};
use http::{HeaderName, HeaderValue, Method, StatusCode};
use http_inspector_app::dash::{
    self, DashDownloadError, DashDownloadOutcome, DashDownloadSummary, DashInspectError,
    DashParseError, DashResource, DashSegmentRole, DashSelection, DashTrackKind, DashUnsupported,
    SegmentStatus,
};
use http_inspector_app::exchange::{
    BodyLifecycle, Exchange, ExchangeBuilder, ResponseFixture, SessionId,
};
use http_inspector_app::media::{MediaManager, Status};
use http_inspector_app::storage::Storage;

use super::segments::SegmentTrack;
use super::{DashAction, DashDialog, DashInspectFailure, FinishedDownload};
use crate::dialogs::manual_auth::{ManualInput, cookie_id, input_id};
use crate::dialogs::save::SaveControls;
use crate::i18n::Language;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SECRET_COOKIE: &str = "synthetic-dash-cookie";
const SECRET_AUTH: &str = "Bearer synthetic-dash-token";
const SIGNED_QUERY_TOKEN: &str = "synthetic-url-token";
const RENDER_HOST: &str = "cdn.test";
const UNAVAILABLE_EN: &str = "Not available for this manifest";
const UNAVAILABLE_KO: &str = "이 매니페스트에는 쓸 수 없음";
const HTTPS_ONLY_EN: &str = "Cookie and Authorization need an HTTPS manifest";
const HTTPS_ONLY_KO: &str = "Cookie와 Authorization은 HTTPS 매니페스트에서만 입력할 수 있습니다";

fn static_vod_mpd(include_muxed: bool, include_webm: bool, signed_query: bool) -> String {
    let q = if signed_query {
        format!("?sig={SIGNED_QUERY_TOKEN}")
    } else {
        String::new()
    };
    let muxed = if include_muxed {
        format!(
            r#"<AdaptationSet id="1" contentType="video" mimeType="video/mp2t">
  <Representation id="muxed-ts" mimeType="video/mp2t" codecs="avc1.64001f,mp4a.40.2" bandwidth="1500000" width="1280" height="720">
    <SegmentTemplate timescale="1000" media="muxed-$Number$.ts{q}" startNumber="1">
      <SegmentTimeline><S t="0" d="3000" /></SegmentTimeline>
    </SegmentTemplate>
  </Representation>
</AdaptationSet>"#
        )
    } else {
        String::new()
    };
    let webm = if include_webm {
        r#"<AdaptationSet id="3" contentType="video" mimeType="video/webm">
  <Representation id="v_webm" mimeType="video/webm" codecs="vp9" bandwidth="900000" width="640" height="360">
    <SegmentTemplate timescale="1000" initialization="init-webm.webm" media="webm-$Number$.webm" startNumber="1">
      <SegmentTimeline><S t="0" d="3000" /></SegmentTimeline>
    </SegmentTemplate>
  </Representation>
</AdaptationSet>"#
    } else {
        ""
    };
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT3.0S">
  <Period id="0" start="PT0.0S">
    <AdaptationSet id="0" contentType="video" mimeType="video/mp4">
      <Representation id="v1080" mimeType="video/mp4" codecs="avc1.640028" bandwidth="2500000" width="1920" height="1080">
        <SegmentTemplate timescale="1000" initialization="init-v1080.m4s{q}" media="v1080-$Number$.m4s{q}" startNumber="1">
          <SegmentTimeline><S t="0" d="1500" r="1" /></SegmentTimeline>
        </SegmentTemplate>
      </Representation>
      <Representation id="v720" mimeType="video/mp4" codecs="avc1.64001f" bandwidth="1200000" width="1280" height="720">
        <SegmentTemplate timescale="1000" initialization="init-v720.m4s{q}" media="v720-$Number$.m4s{q}" startNumber="1">
          <SegmentTimeline><S t="0" d="3000" /></SegmentTimeline>
        </SegmentTemplate>
      </Representation>
    </AdaptationSet>
    {muxed}
    <AdaptationSet id="2" contentType="audio" mimeType="audio/mp4" lang="en">
      <Representation id="a_en" mimeType="audio/mp4" codecs="mp4a.40.2" bandwidth="128000">
        <SegmentTemplate timescale="1000" initialization="init-a_en.m4s{q}" media="a_en-$Number$.m4s{q}" startNumber="1">
          <SegmentTimeline><S t="0" d="3000" /></SegmentTimeline>
        </SegmentTemplate>
      </Representation>
    </AdaptationSet>
    <AdaptationSet id="2b" contentType="audio" mimeType="audio/mp4" lang="ko">
      <Representation id="a_ko" mimeType="audio/mp4" codecs="mp4a.40.2" bandwidth="96000">
        <SegmentTemplate timescale="1000" initialization="init-a_ko.m4s{q}" media="a_ko-$Number$.m4s{q}" startNumber="1">
          <SegmentTimeline><S t="0" d="3000" /></SegmentTimeline>
        </SegmentTemplate>
      </Representation>
    </AdaptationSet>
    {webm}
  </Period>
</MPD>"#
    )
}

fn cross_origin_mpd() -> &'static str {
    r#"<?xml version="1.0" encoding="utf-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT3.0S">
  <BaseURL>https://cross-origin.test/media/</BaseURL>
  <Period id="0" start="PT0.0S">
    <AdaptationSet id="0" contentType="video" mimeType="video/mp4">
      <Representation id="v1080" mimeType="video/mp4" codecs="avc1.640028" bandwidth="2500000" width="1920" height="1080">
        <SegmentTemplate timescale="1000" initialization="init-v1080.m4s" media="v1080-$Number$.m4s" startNumber="1">
          <SegmentTimeline><S t="0" d="1500" r="1" /></SegmentTimeline>
        </SegmentTemplate>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#
}

fn fixture_exchange(
    session: SessionId,
    url: &str,
    content_type: &str,
    body: &[u8],
) -> Result<Exchange, Box<dyn std::error::Error>> {
    let builder = if url.starts_with("https://") {
        ExchangeBuilder::inspected_https(Method::GET, url)?
    } else {
        ExchangeBuilder::http(Method::GET, url)?
    }
    .session(session);
    let resp = ResponseFixture::new(StatusCode::OK)
        .header(
            HeaderName::from_static("content-type"),
            HeaderValue::from_str(content_type)?,
        )
        .body(body.to_vec(), BodyLifecycle::Complete);
    Ok(builder.respond(resp)?)
}

fn make_dialog(
    records: &[Exchange],
    manifest: &Exchange,
) -> Result<DashDialog, Box<dyn std::error::Error>> {
    let storage = Storage::unavailable();
    let session = dash::inspect_captured(manifest, &storage)?;
    let selection = session.default_selection;
    let plan = dash::build_plan(&session, selection, records, &storage)?;
    Ok(DashDialog {
        source_record_id: Some(manifest.id()),
        inspecting: None,
        session: Some(session),
        selection: Some(selection),
        plan: Some(plan),
        inspect_error: None,
        selection_error: None,
        segment_track: SegmentTrack::Primary,
        download: None,
        last_result: None,
        manual: ManualInput::default(),
    })
}

fn dialog_for(
    scheme: &str,
    authority: &str,
    mpd: &str,
    signed_manifest_query: bool,
) -> Result<(Vec<Exchange>, Exchange, DashDialog), Box<dyn std::error::Error>> {
    let session = SessionId::next();
    let query = if signed_manifest_query {
        format!("?sig={SIGNED_QUERY_TOKEN}")
    } else {
        String::new()
    };
    let url = format!("{scheme}://{authority}/vod/demo.mpd{query}");
    let manifest = fixture_exchange(session, &url, "application/dash+xml", mpd.as_bytes())?;
    let records = vec![manifest.clone()];
    let dialog = make_dialog(&records, &manifest)?;
    Ok((records, manifest, dialog))
}

#[expect(
    clippy::disallowed_types,
    reason = "test reserves a loopback port so a started worker cannot reach any external host"
)]
struct Loopback {
    _listener: std::net::TcpListener,
    authority: String,
}

#[expect(
    clippy::disallowed_types,
    reason = "test reserves a loopback port so a started worker cannot reach any external host"
)]
impl Loopback {
    fn bind() -> std::io::Result<Self> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let authority = format!("127.0.0.1:{}", listener.local_addr()?.port());
        Ok(Self {
            _listener: listener,
            authority,
        })
    }

    fn dialog(&self) -> Result<(Vec<Exchange>, Exchange, DashDialog), Box<dyn std::error::Error>> {
        let mpd = static_vod_mpd(false, false, false);
        dialog_for("https", &self.authority, &mpd, false)
    }
}

fn at(time: f64, events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        time: Some(time),
        events,
        ..egui::RawInput::default()
    }
}

fn frame_output(
    ctx: &egui::Context,
    dialog: &mut DashDialog,
    input: egui::RawInput,
) -> (Vec<DashAction>, Vec<egui::OutputCommand>) {
    let save = SaveControls::new();
    let mut actions = Vec::new();
    let mut out = ctx.run_ui(input, |ui| {
        actions = dialog.show(
            ui.ctx(),
            true,
            &save,
            Language::English,
            &MediaManager::default(),
        );
    });
    out.textures_delta.clear();
    (actions, out.platform_output.commands)
}

fn frame(ctx: &egui::Context, dialog: &mut DashDialog, input: egui::RawInput) -> Vec<DashAction> {
    frame_output(ctx, dialog, input).0
}

fn shape_text(shape: &egui::epaint::Shape, out: &mut String) {
    match shape {
        egui::epaint::Shape::Text(text) => {
            out.push_str(text.galley.text());
            out.push('\n');
        }
        egui::epaint::Shape::Vec(shapes) => {
            for shape in shapes {
                shape_text(shape, out);
            }
        }
        _ => {}
    }
}

fn frame_text(
    ctx: &egui::Context,
    dialog: &mut DashDialog,
    input: egui::RawInput,
    lang: Language,
) -> String {
    let save = SaveControls::new();
    let warm_time = input.time.unwrap_or(0.0);
    let mut warm = ctx.run_ui(at(warm_time, Vec::new()), |ui| {
        let _ = dialog.show(ui.ctx(), true, &save, lang, &MediaManager::default());
    });
    warm.textures_delta.clear();
    let mut out = ctx.run_ui(
        egui::RawInput {
            time: Some(warm_time + 0.1),
            ..input
        },
        |ui| {
            let _ = dialog.show(ui.ctx(), true, &save, lang, &MediaManager::default());
        },
    );
    out.textures_delta.clear();
    let mut text = String::new();
    for clipped in &out.shapes {
        shape_text(&clipped.shape, &mut text);
    }
    text
}

fn type_secret(ctx: &egui::Context, dialog: &mut DashDialog, text: &str) {
    frame(ctx, dialog, at(0.0, Vec::new()));
    ctx.memory_mut(|memory| memory.request_focus(cookie_id("dash")));
    frame(ctx, dialog, at(0.05, Vec::new()));
    frame(
        ctx,
        dialog,
        at(0.1, vec![egui::Event::Text(text.to_owned())]),
    );
}

fn start(
    dialog: &mut DashDialog,
    ctx: &egui::Context,
    out: &tempfile::TempDir,
    manager: &mut MediaManager,
) {
    dialog.start_download(
        out.path().to_path_buf(),
        &Storage::unavailable(),
        None,
        ctx,
        manager,
    );
}

#[test]
fn default_selection_picks_highest_video_and_audio_and_none_audio_updates_plan() -> TestResult {
    let mpd = static_vod_mpd(false, false, false);
    let (records, _, mut dialog) = dialog_for("https", RENDER_HOST, &mpd, false)?;
    let storage = Storage::unavailable();

    let session = dialog.session.as_ref().ok_or("missing session")?;
    let selection = dialog.selection.ok_or("missing selection")?;
    let primary = session
        .manifest
        .representations
        .get(selection.primary)
        .ok_or("missing primary")?;
    assert_eq!(primary.id, "v1080");
    let audio_idx = selection.audio.ok_or("missing default audio")?;
    let audio = session
        .manifest
        .representations
        .get(audio_idx)
        .ok_or("missing audio rep")?;
    assert_eq!(audio.id, "a_en");
    assert!(dialog.plan.as_ref().is_some_and(|p| p.audio.is_some()));

    dialog.segment_track = SegmentTrack::Audio;
    dialog.select_audio(None, &records, &storage);
    assert_eq!(
        dialog.selection,
        Some(DashSelection {
            primary: selection.primary,
            audio: None,
        })
    );
    assert!(dialog.plan.as_ref().is_some_and(|p| p.audio.is_none()));
    assert_eq!(dialog.segment_track, SegmentTrack::Primary);
    Ok(())
}

#[test]
fn muxed_selection_clears_audio_and_restores_default_on_video_switch() -> TestResult {
    let mpd = static_vod_mpd(true, false, false);
    let (records, _, mut dialog) = dialog_for("https", RENDER_HOST, &mpd, false)?;
    let storage = Storage::unavailable();
    let session = dialog.session.clone().ok_or("missing session")?;
    let muxed_idx = session
        .manifest
        .representations
        .iter()
        .position(|r| r.kind == DashTrackKind::Muxed)
        .ok_or("missing muxed rep")?;

    dialog.select_primary(muxed_idx, &records, &storage);
    assert_eq!(dialog.selection.and_then(|s| s.audio), None);
    assert!(dialog.plan.as_ref().is_some_and(|p| p.audio.is_none()));

    // Selecting audio while muxed is active is ignored.
    let audio_idx = session
        .manifest
        .audio_candidates()
        .next()
        .map(|(idx, _)| idx);
    dialog.select_audio(audio_idx, &records, &storage);
    assert_eq!(dialog.selection.and_then(|s| s.audio), None);

    // Switching back to a separate video representation restores default audio.
    dialog.select_primary(0, &records, &storage);
    assert_eq!(
        dialog.selection.and_then(|s| s.audio),
        session.default_selection.audio
    );
    Ok(())
}

#[test]
fn renders_metadata_duration_excluded_and_both_languages() -> TestResult {
    let ctx = egui::Context::default();
    let mpd = static_vod_mpd(false, true, false);
    let (_, _, mut dialog) = dialog_for("https", RENDER_HOST, &mpd, false)?;

    for (lang, heading, none_label, excluded_label) in [
        (Language::English, "DASH media", "None", "Unsupported"),
        (Language::Korean, "DASH 미디어", "없음", "미지원"),
    ] {
        let text = frame_text(&ctx, &mut dialog, at(0.0, Vec::new()), lang);
        assert!(text.contains(heading), "{lang:?}: {text}");
        assert!(text.contains("1920x1080"), "{lang:?}: {text}");
        assert!(text.contains("2.50 Mbps"), "{lang:?}: {text}");
        assert!(text.contains("avc1.640028"), "{lang:?}: {text}");
        assert!(text.contains("v1080"), "{lang:?}: {text}");
        assert!(text.contains("en"), "{lang:?}: {text}");
        assert!(text.contains("128 kbps"), "{lang:?}: {text}");
        assert!(text.contains("mp4a.40.2"), "{lang:?}: {text}");
        assert!(text.contains(none_label), "{lang:?}: {text}");
        assert!(text.contains(excluded_label), "{lang:?}: {text}");
        assert!(text.contains("0:03"), "{lang:?}: {text}");
    }

    // Exercise outcome rendering states without panicking.
    let sel = dialog.selection.ok_or("missing selection")?;
    for outcome in [
        DashDownloadOutcome::Completed(DashDownloadSummary {
            path: std::path::PathBuf::from("/tmp/demo-1080p.mp4"),
            total_bytes: 44_061,
            total_segments: 5,
            reused_segments: 1,
            downloaded_segments: 4,
        }),
        DashDownloadOutcome::Cancelled,
        DashDownloadOutcome::Failed(DashDownloadError::HttpStatus {
            resource: DashResource {
                track: DashTrackKind::Video,
                role: DashSegmentRole::Media(0),
            },
            status: 403,
        }),
    ] {
        dialog.last_result = Some(FinishedDownload {
            selection: sel,
            outcome: Some(outcome),
            track_statuses: vec![vec![
                SegmentStatus::Cached,
                SegmentStatus::Done,
                SegmentStatus::Failed {
                    status: Some(403),
                    message: "HTTP 403 on video segment #2".to_owned(),
                },
            ]],
        });
        for lang in [Language::English, Language::Korean] {
            let _ = frame_text(&ctx, &mut dialog, at(1.0, Vec::new()), lang);
        }
    }
    Ok(())
}

#[test]
fn signed_url_query_never_appears_in_rendered_text_or_debug() -> TestResult {
    let ctx = egui::Context::default();
    let mpd = static_vod_mpd(false, false, true);
    let (_, _, mut dialog) = dialog_for("https", RENDER_HOST, &mpd, true)?;

    for lang in [Language::English, Language::Korean] {
        let text = frame_text(&ctx, &mut dialog, at(0.0, Vec::new()), lang);
        assert!(
            !text.contains(SIGNED_QUERY_TOKEN),
            "signed URL query leaked into rendered UI ({lang:?}): {text}"
        );
        assert!(text.contains("https://cdn.test/vod/demo.mpd"));
    }

    let session_dbg = format!("{:?}", dialog.session);
    let plan_dbg = format!("{:?}", dialog.plan);
    assert!(!session_dbg.contains(SIGNED_QUERY_TOKEN), "{session_dbg}");
    assert!(!plan_dbg.contains(SIGNED_QUERY_TOKEN), "{plan_dbg}");

    type_secret(&ctx, &mut dialog, SECRET_COOKIE);
    let actions = frame(&ctx, &mut dialog, at(0.3, Vec::new()));
    assert!(!format!("{actions:?}").contains("synthetic"));
    Ok(())
}

#[test]
fn unsupported_manifest_shows_reason_and_disables_download() -> TestResult {
    let ctx = egui::Context::default();
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::default();
    let mut dialog = DashDialog {
        source_record_id: Some(http_inspector_app::exchange::RecordId::new(1)),
        inspect_error: Some(DashInspectFailure::Inspect(DashInspectError::Parse(
            DashParseError::Unsupported(DashUnsupported::Dynamic),
        ))),
        ..DashDialog::default()
    };

    let en = frame_text(&ctx, &mut dialog, at(0.0, Vec::new()), Language::English);
    assert!(
        en.contains("Live (dynamic) manifests are not supported"),
        "{en}"
    );
    let ko = frame_text(&ctx, &mut dialog, at(0.1, Vec::new()), Language::Korean);
    assert!(
        ko.contains("라이브(동적) 매니페스트는 지원하지 않습니다"),
        "{ko}"
    );

    dialog.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    start(&mut dialog, &ctx, &out, &mut manager);
    assert!(!dialog.is_downloading());
    assert!(dialog.manual.values_empty());
    Ok(())
}

#[test]
fn https_origin_shows_inputs_and_http_or_ineligible_hides_them() -> TestResult {
    let ctx = egui::Context::default();
    let mpd = static_vod_mpd(false, false, false);

    let (_, _, mut https) = dialog_for("https", RENDER_HOST, &mpd, false)?;
    frame(&ctx, &mut https, at(0.0, Vec::new()));
    assert!(https.manual.is_shown());
    assert_eq!(https.manual_origin().as_deref(), Some("https://cdn.test"));

    let (_, _, mut http) = dialog_for("http", RENDER_HOST, &mpd, false)?;
    let en = frame_text(&ctx, &mut http, at(0.0, Vec::new()), Language::English);
    assert!(!http.manual.is_shown());
    assert_eq!(http.manual_origin(), None);
    assert_eq!(en.matches(HTTPS_ONLY_EN).count(), 1, "{en}");
    let ko = frame_text(&ctx, &mut http, at(0.1, Vec::new()), Language::Korean);
    assert_eq!(ko.matches(HTTPS_ONLY_KO).count(), 1, "{ko}");

    // Cross-origin uncached segments must NOT enable manual credentials on MPD origin.
    let (_, _, mut cross) = dialog_for("https", RENDER_HOST, cross_origin_mpd(), false)?;
    frame(&ctx, &mut cross, at(0.0, Vec::new()));
    assert!(!cross.manual.is_shown());
    assert_eq!(cross.manual_origin(), None);

    // Cache-only HTTPS plan hides inputs as well.
    let session = SessionId::next();
    let manifest_url = format!("https://{RENDER_HOST}/vod/demo.mpd");
    let manifest = fixture_exchange(
        session,
        &manifest_url,
        "application/dash+xml",
        mpd.as_bytes(),
    )?;
    let mut records = vec![manifest.clone()];
    for name in [
        "init-v1080.m4s",
        "v1080-1.m4s",
        "v1080-2.m4s",
        "init-a_en.m4s",
        "a_en-1.m4s",
    ] {
        records.push(fixture_exchange(
            session,
            &format!("https://{RENDER_HOST}/vod/{name}"),
            "video/mp4",
            b"cached",
        )?);
    }
    let mut cached = make_dialog(&records, &manifest)?;
    frame(&ctx, &mut cached, at(0.0, Vec::new()));
    assert!(!cached.manual.is_shown());
    assert_eq!(cached.manual_origin(), None);
    Ok(())
}

#[test]
fn every_transition_drops_manual_values() -> TestResult {
    let ctx = egui::Context::default();
    let storage = Storage::unavailable();
    let mpd = static_vod_mpd(false, false, false);
    let (records, manifest, mut dialog) = dialog_for("https", RENDER_HOST, &mpd, false)?;

    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    let current = dialog.selection.ok_or("missing selection")?;

    // Re-selecting the same representation is not a change.
    dialog.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    dialog.select_primary(current.primary, &records, &storage);
    assert!(!dialog.manual.values_empty());

    // Changing video representation drops values even on the same origin.
    dialog.select_primary(1, &records, &storage);
    assert!(dialog.manual.values_empty(), "primary change");

    // Changing audio representation (to None) drops values.
    dialog.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    dialog.select_audio(None, &records, &storage);
    assert!(dialog.manual.values_empty(), "audio change");

    // Cancel drops values.
    dialog.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    dialog.cancel_download(&mut MediaManager::default());
    assert!(dialog.manual.values_empty(), "cancel");

    // Save-folder error path drops values.
    dialog.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    dialog.discard_manual();
    assert!(dialog.manual.values_empty(), "discard");

    // Refresh drops values and hides inputs while inspecting.
    dialog.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    dialog.open(manifest, records, Storage::unavailable(), &ctx);
    assert!(dialog.manual.values_empty(), "refresh");
    assert_eq!(dialog.manual_origin(), None);
    frame(&ctx, &mut dialog, at(0.1, Vec::new()));
    assert!(!dialog.manual.is_shown());

    // Close drops values.
    dialog.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    dialog.close();
    assert!(dialog.manual.values_empty(), "close");

    // Origin change drops values.
    let (_, _, mut other) = dialog_for("https", RENDER_HOST, &mpd, false)?;
    frame(&ctx, &mut other, at(0.0, Vec::new()));
    other.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    other.manual.follow(Some("https://other.test".to_owned()));
    assert!(other.manual.values_empty(), "origin change");
    Ok(())
}

#[test]
fn undo_copy_and_cut_cannot_leak_or_restore_manual_secret() -> TestResult {
    let ctx = egui::Context::default();
    let mpd = static_vod_mpd(false, false, false);
    let (_, _, mut dialog) = dialog_for("https", RENDER_HOST, &mpd, false)?;
    type_secret(&ctx, &mut dialog, SECRET_COOKIE);
    assert_eq!(dialog.manual.cookie_value(), SECRET_COOKIE);

    let select_all = egui::Event::Key {
        key: Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::default()
        },
    };
    let (_, commands) = frame_output(&ctx, &mut dialog, at(0.2, vec![select_all]));
    let (_, copied) = frame_output(&ctx, &mut dialog, at(0.3, vec![egui::Event::Copy]));
    let (_, cut) = frame_output(&ctx, &mut dialog, at(0.4, vec![egui::Event::Cut]));
    for command in commands.iter().chain(&copied).chain(&cut) {
        let shown = format!("{command:?}");
        assert!(!shown.contains("synthetic"), "{shown}");
        assert!(!matches!(command, egui::OutputCommand::CopyText(_)));
        assert!(!matches!(
            command,
            egui::OutputCommand::TextSelectionSettled(_)
        ));
    }
    assert!(dialog.manual.values_empty(), "cut cleared the value");

    let undo = egui::Event::Key {
        key: Key::Z,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers {
            ctrl: true,
            command: true,
            ..egui::Modifiers::default()
        },
    };
    ctx.memory_mut(|memory| memory.request_focus(cookie_id("dash")));
    frame(&ctx, &mut dialog, at(2.0, vec![undo]));
    assert!(
        dialog.manual.values_empty(),
        "undo must not restore dropped text"
    );
    Ok(())
}

#[test]
fn arrow_keys_in_manual_field_do_not_change_video_representation() -> TestResult {
    let ctx = egui::Context::default();
    let mpd = static_vod_mpd(false, false, false);
    let (_, _, mut dialog) = dialog_for("https", RENDER_HOST, &mpd, false)?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));

    ctx.memory_mut(|memory| memory.request_focus(cookie_id("dash")));
    frame(&ctx, &mut dialog, at(0.05, Vec::new()));
    let down = egui::Event::Key {
        key: Key::ArrowDown,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::default(),
    };
    let actions = frame(&ctx, &mut dialog, at(0.1, vec![down.clone()]));
    assert!(!actions.contains(&DashAction::SelectPrimary(1)));

    ctx.memory_mut(|memory| memory.surrender_focus(cookie_id("dash")));
    frame(&ctx, &mut dialog, at(0.2, Vec::new()));
    let actions = frame(&ctx, &mut dialog, at(0.3, vec![down]));
    assert!(actions.contains(&DashAction::SelectPrimary(1)));
    Ok(())
}

#[test]
fn dash_and_hls_manual_inputs_use_exclusive_widget_ids() {
    assert_ne!(cookie_id("dash"), cookie_id("hls"));
    assert_ne!(
        input_id("dash", "Authorization"),
        input_id("hls", "Authorization")
    );
}

#[test]
fn rejected_credentials_survive_next_render_and_never_duplicate_http_notice() -> TestResult {
    let ctx = egui::Context::default();
    let loopback = Loopback::bind()?;
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::default();

    // Invalid cookie control char survives renders until edited.
    let (_, _, mut dialog) = loopback.dialog()?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    dialog
        .manual
        .set_values("synthetic\r\nX-Injected: 1", SECRET_AUTH);
    start(&mut dialog, &ctx, &out, &mut manager);
    assert!(!dialog.is_downloading());
    assert!(dialog.manual.values_empty());
    assert_eq!(dialog.manual.invalid_flags(), (true, false));

    frame(&ctx, &mut dialog, at(0.2, Vec::new()));
    assert_eq!(dialog.manual.invalid_flags(), (true, false));
    type_secret(&ctx, &mut dialog, "fresh");
    frame(&ctx, &mut dialog, at(0.4, Vec::new()));
    assert_eq!(dialog.manual.invalid_flags(), (false, false));

    // Stale origin rejection survives next frames in EN/KO.
    let (_, _, mut stale) = loopback.dialog()?;
    frame(&ctx, &mut stale, at(0.0, Vec::new()));
    stale.manual.follow(Some("https://stale.test".to_owned()));
    stale.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    start(&mut stale, &ctx, &out, &mut manager);
    assert!(!stale.is_downloading());
    assert!(stale.manual.values_empty());
    for (time, lang, expected) in [
        (1.0, Language::English, UNAVAILABLE_EN),
        (1.1, Language::Korean, UNAVAILABLE_KO),
    ] {
        let text = frame_text(&ctx, &mut stale, at(time, Vec::new()), lang);
        assert_eq!(text.matches(expected).count(), 1, "{lang:?}: {text}");
    }

    // HTTP manifest shows only the HTTP-only notice, never duplicated with unavailable.
    let mpd = static_vod_mpd(false, false, false);
    let (_, _, mut http) = dialog_for("http", &loopback.authority, &mpd, false)?;
    frame(&ctx, &mut http, at(0.0, Vec::new()));
    http.manual.follow(Some("https://stale.test".to_owned()));
    http.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    start(&mut http, &ctx, &out, &mut manager);
    assert!(!http.is_downloading());
    let text = frame_text(&ctx, &mut http, at(1.0, Vec::new()), Language::English);
    assert_eq!(text.matches(HTTPS_ONLY_EN).count(), 1, "{text}");
    assert!(!text.contains(UNAVAILABLE_EN), "{text}");
    Ok(())
}

#[test]
fn valid_start_moves_values_out_hides_inputs_and_locks_selection() -> TestResult {
    let ctx = egui::Context::default();
    let loopback = Loopback::bind()?;
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::default();
    let (records, _, mut dialog) = loopback.dialog()?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    dialog.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    start(&mut dialog, &ctx, &out, &mut manager);
    assert!(dialog.manual.values_empty());
    assert!(dialog.is_downloading());

    frame(&ctx, &mut dialog, at(0.1, Vec::new()));
    assert!(!dialog.manual.is_shown());

    // Selection is locked while downloading.
    let before = dialog.selection;
    dialog.select_primary(1, &records, &Storage::unavailable());
    dialog.select_audio(None, &records, &Storage::unavailable());
    assert_eq!(dialog.selection, before);

    // Second start while active drops any forced values.
    dialog.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    start(&mut dialog, &ctx, &out, &mut manager);
    assert!(dialog.manual.values_empty());

    assert_eq!(manager.jobs().len(), 1);
    let id = dialog.download.as_ref().ok_or("missing job")?.id;
    let job = manager.job(id).ok_or("missing job")?;
    assert_eq!(job.quality, Some(1080));
    assert!(
        dialog
            .segment_statuses_for_track(SegmentTrack::Primary, Some(job))
            .is_some()
    );
    assert!(
        dialog
            .segment_statuses_for_track(SegmentTrack::Audio, Some(job))
            .is_some()
    );
    dialog.cancel_download(&mut manager);
    assert_eq!(
        manager.job(id).map(|job| job.status),
        Some(Status::Cancelling)
    );
    dialog.close();
    assert!(!dialog.is_open());
    assert!(!dialog.is_downloading());
    Ok(())
}

#[test]
fn closing_keeps_the_job_and_busy_credentials_require_auth_in_downloads() -> TestResult {
    let ctx = egui::Context::default();
    let loopback = Loopback::bind()?;
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::new(http_inspector_app::settings::MediaSettings {
        concurrency: 1,
        ..Default::default()
    });
    let (_, _, mut first) = loopback.dialog()?;
    start(&mut first, &ctx, &out, &mut manager);
    let id = first.download.as_ref().ok_or("missing job")?.id;
    first.close();
    assert_eq!(manager.job(id).map(|job| job.status), Some(Status::Running));
    let (records, _, mut waiting) = loopback.dialog()?;
    frame(&ctx, &mut waiting, at(0.0, Vec::new()));
    waiting.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
    start(&mut waiting, &ctx, &out, &mut manager);
    assert_eq!(
        manager.jobs().last().map(|job| job.status),
        Some(Status::Auth)
    );
    assert!(!waiting.is_downloading());
    assert!(waiting.manual.values_empty());
    let text = frame_text(&ctx, &mut waiting, at(0.2, Vec::new()), Language::Korean);
    assert!(text.contains("다운로드 · 인증 필요"), "{text}");
    assert!(!waiting.manual.is_shown());
    start(&mut waiting, &ctx, &out, &mut manager);
    assert_eq!(manager.jobs().len(), 2);
    waiting.select_primary(1, &records, &Storage::unavailable());
    assert!(waiting.can_start());
    manager.cancel(id);
    Ok(())
}

#[test]
fn renders_ffmpeg_demo_and_single_file_segment_base_fixtures() -> TestResult {
    let ctx = egui::Context::default();
    let ffmpeg_demo = r#"<?xml version="1.0" encoding="utf-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT3.0S">
  <Period id="0" start="PT0.0S">
    <AdaptationSet id="0" contentType="video">
      <Representation id="0" mimeType="video/mp4" codecs="avc1.64000c" bandwidth="45960" width="320" height="180">
        <SegmentTemplate timescale="10240" initialization="init-stream$RepresentationID$.m4s" media="chunk-stream$RepresentationID$-$Number%05d$.m4s" startNumber="1">
          <SegmentTimeline><S t="0" d="10240" r="2" /></SegmentTimeline>
        </SegmentTemplate>
      </Representation>
    </AdaptationSet>
    <AdaptationSet id="1" contentType="audio">
      <Representation id="1" mimeType="audio/mp4" codecs="mp4a.40.2" bandwidth="69000">
        <SegmentTemplate timescale="48000" initialization="init-stream$RepresentationID$.m4s" media="chunk-stream$RepresentationID$-$Number%05d$.m4s" startNumber="1">
          <SegmentTimeline><S t="0" d="38912" /><S d="48128" r="1" /><S d="8832" /></SegmentTimeline>
        </SegmentTemplate>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
    let (_, _, mut demo) = dialog_for("https", RENDER_HOST, ffmpeg_demo, false)?;
    let text = frame_text(&ctx, &mut demo, at(0.0, Vec::new()), Language::English);
    assert!(text.contains("320x180"), "{text}");
    assert!(text.contains("0:03"), "{text}");
    assert!(text.contains("chunk-stream0-00001.m4s"), "{text}");

    let single_file = r#"<?xml version="1.0" encoding="utf-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT3.0S">
  <Period id="0" start="PT0.0S">
    <AdaptationSet id="0" contentType="video">
      <Representation id="v0" mimeType="video/mp4" codecs="avc1.64001f" bandwidth="800000" width="640" height="360">
        <BaseURL>video.mp4</BaseURL>
        <SegmentBase />
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
    let (_, _, mut whole) = dialog_for("https", RENDER_HOST, single_file, false)?;
    let whole_text = frame_text(&ctx, &mut whole, at(1.0, Vec::new()), Language::Korean);
    assert!(whole_text.contains("640x360"), "{whole_text}");
    assert!(whole_text.contains("video.mp4"), "{whole_text}");
    Ok(())
}
