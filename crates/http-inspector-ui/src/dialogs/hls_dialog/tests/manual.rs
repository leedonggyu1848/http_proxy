//! Manual credential input: lifetime, scoping, and egui state hygiene.
//! Every value here is synthetic.

use super::*;
use crate::dialogs::manual_auth::cookie_id;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SECRET_COOKIE: &str = "synthetic-cookie-value";
const SECRET_AUTH: &str = "Bearer synthetic-token-value";

/// Host used by tests that never start a worker; nothing connects to it.
const RENDER_HOST: &str = "cdn.test";

/// Two captured media playlists on one origin, each with its first segment cached.
fn playlist_exchanges(
    scheme: &str,
    authority: &str,
) -> Result<(Vec<Exchange>, Exchange), Box<dyn std::error::Error>> {
    let session = SessionId::next();
    let url = |path: &str| format!("{scheme}://{authority}/live/{path}");
    let master = fixture_exchange(
        session,
        &url("master.m3u8"),
        CHROME_UA,
        "application/vnd.apple.mpegurl",
        b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\n720p/index.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=900000\n360p/index.m3u8\n",
    )?;
    let mut records = vec![master.clone()];
    for quality in ["720p", "360p"] {
        records.push(fixture_exchange(
            session,
            &url(&format!("{quality}/index.m3u8")),
            CHROME_UA,
            "application/vnd.apple.mpegurl",
            b"#EXTM3U\n#EXTINF:4.0,\nseg0.ts\n#EXTINF:4.0,\nseg1.ts\n#EXT-X-ENDLIST\n",
        )?);
        records.push(fixture_exchange(
            session,
            &url(&format!("{quality}/seg0.ts")),
            CHROME_UA,
            "video/mp2t",
            &[0x47; 188],
        )?);
    }
    Ok((records, master))
}

fn dialog(scheme: &str) -> Result<HlsDialog, Box<dyn std::error::Error>> {
    let (records, master) = playlist_exchanges(scheme, RENDER_HOST)?;
    make_dialog_with_plan(&records, &master)
}

/// A loopback listener that keeps the ephemeral port reserved, so a worker that
/// starts in a test can only ever reach 127.0.0.1 and never resolves a name.
#[expect(
    clippy::disallowed_types,
    reason = "test reserves a loopback port so a started worker cannot reach any other host"
)]
struct Loopback {
    _listener: std::net::TcpListener,
    authority: String,
}

#[expect(
    clippy::disallowed_types,
    reason = "test reserves a loopback port so a started worker cannot reach any other host"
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

    fn dialog(&self) -> Result<HlsDialog, Box<dyn std::error::Error>> {
        let (records, master) = playlist_exchanges("https", &self.authority)?;
        let dialog = make_dialog_with_plan(&records, &master)?;
        assert_loopback(&dialog)?;
        Ok(dialog)
    }
}

fn assert_loopback(dialog: &HlsDialog) -> TestResult {
    let media = dialog
        .selected_entry()
        .and_then(HlsVariantEntry::media)
        .ok_or("missing media plan")?;
    assert_eq!(media.playlist.url.host(), "127.0.0.1");
    for segment in &media.segments {
        assert_eq!(segment.segment.url.host(), "127.0.0.1");
    }
    Ok(())
}

fn start(
    dialog: &mut HlsDialog,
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

fn frame(ctx: &egui::Context, dialog: &mut HlsDialog, input: egui::RawInput) -> Vec<HlsAction> {
    frame_output(ctx, dialog, input).0
}

/// Runs one real frame and returns the actions with the platform commands it emitted.
fn frame_output(
    ctx: &egui::Context,
    dialog: &mut HlsDialog,
    input: egui::RawInput,
) -> (Vec<HlsAction>, Vec<egui::OutputCommand>) {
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

/// Runs one frame and returns every text the dialog painted in it.
fn frame_text(
    ctx: &egui::Context,
    dialog: &mut HlsDialog,
    input: egui::RawInput,
    lang: Language,
) -> String {
    managed_frame_text(ctx, dialog, input, lang, &MediaManager::default())
}

fn managed_frame_text(
    ctx: &egui::Context,
    dialog: &mut HlsDialog,
    input: egui::RawInput,
    lang: Language,
    manager: &MediaManager,
) -> String {
    let save = SaveControls::new();
    let mut out = ctx.run_ui(input, |ui| {
        let _ = dialog.show(ui.ctx(), true, &save, lang, manager);
    });
    out.textures_delta.clear();
    let mut text = String::new();
    for clipped in &out.shapes {
        shape_text(&clipped.shape, &mut text);
    }
    text
}

fn at(time: f64, events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        time: Some(time),
        events,
        ..egui::RawInput::default()
    }
}

fn type_secret(ctx: &egui::Context, dialog: &mut HlsDialog, text: &str) {
    frame(ctx, dialog, at(0.0, Vec::new()));
    ctx.memory_mut(|memory| memory.request_focus(cookie_id("hls")));
    frame(ctx, dialog, at(0.05, Vec::new()));
    frame(
        ctx,
        dialog,
        at(0.1, vec![egui::Event::Text(text.to_owned())]),
    );
}

fn fill(dialog: &mut HlsDialog) {
    dialog.manual.set_values(SECRET_COOKIE, SECRET_AUTH);
}

fn is_empty(dialog: &HlsDialog) -> bool {
    dialog.manual.values_empty()
}

#[test]
fn https_origin_shows_inputs_and_http_shows_one_line() -> TestResult {
    let ctx = egui::Context::default();
    let mut https = dialog("https")?;
    frame(&ctx, &mut https, at(0.0, Vec::new()));
    assert!(https.manual.is_shown());
    assert_eq!(https.manual_origin().as_deref(), Some("https://cdn.test"));

    let mut http = dialog("http")?;
    frame(&ctx, &mut http, at(0.0, Vec::new()));
    assert!(!http.manual.is_shown());
    assert_eq!(http.manual_origin(), None);
    Ok(())
}

#[test]
fn every_transition_drops_values() -> TestResult {
    let ctx = egui::Context::default();
    let mut dialog = dialog("https")?;

    fill(&mut dialog);
    dialog.select_variant(1);
    assert!(is_empty(&dialog), "variant change");

    fill(&mut dialog);
    dialog.cancel_download(&mut MediaManager::default());
    assert!(is_empty(&dialog), "cancel");

    fill(&mut dialog);
    dialog.discard_manual();
    assert!(is_empty(&dialog), "folder error");

    fill(&mut dialog);
    dialog.close();
    assert!(is_empty(&dialog), "close");

    let mut dialog = self::dialog("https")?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    fill(&mut dialog);
    dialog.manual.follow(Some("https://other.test".to_owned()));
    assert!(is_empty(&dialog), "origin change");
    Ok(())
}

#[test]
fn manual_auth_debug_hides_values() {
    let auth = hls::ManualAuth {
        displayed_origin: "https://cdn.test".to_owned(),
        cookie: SECRET_COOKIE.to_owned(),
        authorization: SECRET_AUTH.to_owned(),
    };
    let shown = format!("{auth:?}");
    assert!(!shown.contains(SECRET_COOKIE));
    assert!(!shown.contains("synthetic-token"));
}

#[test]
fn actions_never_carry_values() -> TestResult {
    let ctx = egui::Context::default();
    let mut dialog = dialog("https")?;
    type_secret(&ctx, &mut dialog, SECRET_COOKIE);
    assert_eq!(dialog.manual.cookie_value(), SECRET_COOKIE);
    let actions = frame(&ctx, &mut dialog, at(0.3, Vec::new()));
    assert!(!format!("{actions:?}").contains("synthetic"));
    Ok(())
}

#[test]
fn undo_cannot_restore_dropped_text() -> TestResult {
    let ctx = egui::Context::default();
    let mut dialog = dialog("https")?;
    type_secret(&ctx, &mut dialog, SECRET_COOKIE);
    frame(&ctx, &mut dialog, at(2.0, Vec::new()));
    assert_eq!(dialog.manual.cookie_value(), SECRET_COOKIE);

    dialog.manual.clear();
    frame(&ctx, &mut dialog, at(2.1, Vec::new()));
    assert!(is_empty(&dialog));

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
    ctx.memory_mut(|memory| memory.request_focus(cookie_id("hls")));
    frame(&ctx, &mut dialog, at(4.0, vec![undo]));
    assert!(is_empty(&dialog), "undo must not bring dropped text back");
    Ok(())
}

#[test]
fn arrow_keys_in_a_field_do_not_change_the_variant() -> TestResult {
    let ctx = egui::Context::default();
    let mut dialog = dialog("https")?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    ctx.memory_mut(|memory| memory.request_focus(cookie_id("hls")));
    frame(&ctx, &mut dialog, at(0.05, Vec::new()));
    let down = egui::Event::Key {
        key: Key::ArrowDown,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::default(),
    };
    let actions = frame(&ctx, &mut dialog, at(0.1, vec![down.clone()]));
    assert!(!actions.contains(&HlsAction::SelectVariant(1)));

    ctx.memory_mut(|memory| memory.surrender_focus(cookie_id("hls")));
    frame(&ctx, &mut dialog, at(0.2, Vec::new()));
    let actions = frame(&ctx, &mut dialog, at(0.3, vec![down]));
    assert!(actions.contains(&HlsAction::SelectVariant(1)));
    Ok(())
}

#[test]
fn refresh_drops_values_and_hides_inputs() -> TestResult {
    let ctx = egui::Context::default();
    let mut dialog = dialog("https")?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    fill(&mut dialog);
    let (records, master) = playlist_exchanges("https", RENDER_HOST)?;
    dialog.open(master, records, Storage::unavailable(), &ctx);
    assert!(is_empty(&dialog), "refresh must drop typed values");
    assert_eq!(dialog.manual_origin(), None);
    frame(&ctx, &mut dialog, at(0.1, Vec::new()));
    assert!(!dialog.manual.is_shown());
    Ok(())
}

#[test]
fn rejected_cookie_survives_the_next_render() -> TestResult {
    let ctx = egui::Context::default();
    let loopback = Loopback::bind()?;
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::default();
    let mut dialog = loopback.dialog()?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    dialog
        .manual
        .set_values("synthetic\r\nX-Injected: 1", SECRET_AUTH);
    start(&mut dialog, &ctx, &out, &mut manager);
    assert!(!dialog.is_downloading());
    assert!(!matches!(dialog.download, Download::Finished(_)));
    assert!(
        is_empty(&dialog),
        "both values leave the dialog on a start attempt"
    );
    assert_eq!(dialog.manual.invalid_flags(), (true, false));

    for time in [0.2, 0.3] {
        frame(&ctx, &mut dialog, at(time, Vec::new()));
        assert!(dialog.manual.is_shown());
        assert_eq!(dialog.manual.invalid_flags(), (true, false), "after render");
        assert!(is_empty(&dialog));
    }

    // Typing in the rejected field clears its message.
    type_secret(&ctx, &mut dialog, "fresh");
    frame(&ctx, &mut dialog, at(0.5, Vec::new()));
    assert_eq!(dialog.manual.invalid_flags(), (false, false));
    Ok(())
}

#[test]
fn valid_start_moves_values_out_and_a_second_start_is_refused() -> TestResult {
    let ctx = egui::Context::default();
    let loopback = Loopback::bind()?;
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::default();
    let mut dialog = loopback.dialog()?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    fill(&mut dialog);
    start(&mut dialog, &ctx, &out, &mut manager);
    assert!(is_empty(&dialog));
    assert!(dialog.is_downloading());
    frame(&ctx, &mut dialog, at(0.1, Vec::new()));
    assert!(
        !dialog.manual.is_shown(),
        "hidden while the task owns the values"
    );

    // Values forced in while downloading are dropped and never start a second task.
    fill(&mut dialog);
    start(&mut dialog, &ctx, &out, &mut manager);
    assert!(is_empty(&dialog));
    assert_eq!(manager.jobs().len(), 1);
    let id = dialog.download.active_id().ok_or("missing job")?;
    assert!(
        dialog
            .segment_statuses_for_selected(manager.job(id))
            .is_some()
    );
    dialog.close();
    assert!(matches!(dialog.download, Download::Idle));
    let job = manager.job(id).ok_or("close removed job")?;
    assert_eq!(job.status(), Status::Running);
    assert_eq!(job.quality, Some(720));
    manager.cancel(id);
    Ok(())
}

#[test]
fn queued_and_paused_jobs_remain_locked_until_explicit_cancel() -> TestResult {
    let ctx = egui::Context::default();
    let loopback = Loopback::bind()?;
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::new(http_inspector_app::settings::MediaSettings {
        concurrency: 1,
        ..Default::default()
    });
    let mut first = loopback.dialog()?;
    start(&mut first, &ctx, &out, &mut manager);
    let mut queued = loopback.dialog()?;
    frame(&ctx, &mut queued, at(0.0, Vec::new()));
    start(&mut queued, &ctx, &out, &mut manager);
    let id = queued.download.active_id().ok_or("missing queued job")?;
    for (time, paused, expected) in [(0.1, false, "Queued"), (0.2, true, "Paused")] {
        manager.pause(id, paused);
        queued.poll(&ctx, &manager);
        let text = managed_frame_text(
            &ctx,
            &mut queued,
            at(time, Vec::new()),
            Language::English,
            &manager,
        );
        assert!(text.contains(expected), "{text}");
        assert!(!queued.manual.is_shown());
        queued.select_variant(1);
        assert_eq!(queued.selected_variant, 0);
    }
    queued.cancel_download(&mut manager);
    queued.poll(&ctx, &manager);
    assert!(!queued.is_downloading());
    assert!(matches!(
        queued
            .download
            .finished_for(Some(queued.selected_variant))
            .and_then(|result| result.outcome.as_ref()),
        Some(HlsDownloadOutcome::Cancelled)
    ));
    assert_eq!(manager.active_count(), 1);
    first.cancel_download(&mut manager);
    Ok(())
}

#[test]
fn start_without_a_usable_plan_still_drops_values() -> TestResult {
    let ctx = egui::Context::default();
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::default();

    // No plan at all.
    let mut empty = HlsDialog::default();
    empty.manual.follow(Some("https://127.0.0.1:1".to_owned()));
    fill(&mut empty);
    start(&mut empty, &ctx, &out, &mut manager);
    assert!(is_empty(&empty));
    assert!(!empty.is_downloading());

    // Refresh in flight keeps the old plan but must not start from it.
    let loopback = Loopback::bind()?;
    let mut dialog = loopback.dialog()?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    let (records, master) = playlist_exchanges("https", &loopback.authority)?;
    dialog.open(master, records, Storage::unavailable(), &ctx);
    assert!(dialog.inspecting.is_some());
    dialog
        .manual
        .follow(Some(format!("https://{}", loopback.authority)));
    fill(&mut dialog);
    start(&mut dialog, &ctx, &out, &mut manager);
    assert!(is_empty(&dialog));
    assert!(!dialog.is_downloading(), "no start while inspecting");
    Ok(())
}

#[test]
fn stale_displayed_origin_fails_closed_without_a_job() -> TestResult {
    let ctx = egui::Context::default();
    let loopback = Loopback::bind()?;
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::default();
    let mut dialog = loopback.dialog()?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    dialog.manual.follow(Some("https://other.test".to_owned()));
    fill(&mut dialog);
    start(&mut dialog, &ctx, &out, &mut manager);
    assert!(!dialog.is_downloading(), "no job for a stale origin");
    assert!(!matches!(dialog.download, Download::Finished(_)));
    assert!(is_empty(&dialog));
    assert!(dialog.manual.is_unavailable());

    // Values without any displayed origin fail closed too.
    let mut hidden = loopback.dialog()?;
    hidden.manual.set_values(SECRET_COOKIE, "");
    start(&mut hidden, &ctx, &out, &mut manager);
    assert!(!hidden.is_downloading());
    assert!(is_empty(&hidden));
    assert!(hidden.manual.is_unavailable());
    Ok(())
}

#[test]
fn blank_values_with_a_stale_origin_use_the_anonymous_path() -> TestResult {
    let ctx = egui::Context::default();
    let loopback = Loopback::bind()?;
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::default();
    let mut dialog = loopback.dialog()?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    dialog.manual.follow(Some("https://other.test".to_owned()));
    dialog.manual.set_values("  ", "");
    start(&mut dialog, &ctx, &out, &mut manager);
    assert!(dialog.is_downloading());
    dialog.close();
    Ok(())
}

#[test]
fn variant_change_drops_values_even_on_the_same_origin() -> TestResult {
    let ctx = egui::Context::default();
    let mut dialog = dialog("https")?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    let before = dialog.manual_origin();
    fill(&mut dialog);
    dialog.select_variant(dialog.selected_variant);
    assert!(
        !is_empty(&dialog),
        "selecting the same variant is not a change"
    );
    dialog.select_variant(1);
    assert!(is_empty(&dialog));
    assert_eq!(
        dialog.manual_origin(),
        before,
        "both variants share the origin"
    );
    frame(&ctx, &mut dialog, at(0.1, Vec::new()));
    assert!(is_empty(&dialog), "still empty after the next render");
    Ok(())
}

#[test]
fn copy_and_cut_never_reach_the_clipboard_or_selection() -> TestResult {
    let ctx = egui::Context::default();
    let mut dialog = dialog("https")?;
    type_secret(&ctx, &mut dialog, SECRET_COOKIE);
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
    assert!(is_empty(&dialog), "cut still removes the selection");
    Ok(())
}

const UNAVAILABLE_EN: &str = "Not available for this playlist";
const UNAVAILABLE_KO: &str = "이 재생목록에는 쓸 수 없음";
const HTTPS_ONLY_EN: &str = "Cookie and Authorization need an HTTPS playlist";

/// An HTTPS plan whose segments are all cached: no fetch, so no credential origin.
fn cache_only_dialog(loopback: &Loopback) -> Result<HlsDialog, Box<dyn std::error::Error>> {
    let (mut records, master) = playlist_exchanges("https", &loopback.authority)?;
    let session = master.session();
    records.push(fixture_exchange(
        session,
        &format!("https://{}/live/720p/seg1.ts", loopback.authority),
        CHROME_UA,
        "video/mp2t",
        &[0x47; 188],
    )?);
    make_dialog_with_plan(&records, &master)
}

#[test]
fn rejection_on_an_eligible_plan_survives_the_next_frames_until_a_field_changes() -> TestResult {
    let ctx = egui::Context::default();
    let loopback = Loopback::bind()?;
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::default();
    for field in ["Cookie", "Authorization"] {
        let mut dialog = loopback.dialog()?;
        frame(&ctx, &mut dialog, at(0.0, Vec::new()));
        dialog.manual.follow(Some("https://stale.test".to_owned()));
        fill(&mut dialog);
        start(&mut dialog, &ctx, &out, &mut manager);
        assert!(!dialog.is_downloading());
        assert!(is_empty(&dialog));

        for (time, lang, message) in [
            (1.0, Language::English, UNAVAILABLE_EN),
            (1.1, Language::Korean, UNAVAILABLE_KO),
        ] {
            let text = frame_text(&ctx, &mut dialog, at(time, Vec::new()), lang);
            assert!(dialog.manual.is_shown(), "inputs stay for the current plan");
            assert_eq!(text.matches(message).count(), 1, "{lang:?}: {text}");
        }

        // Changing either field clears the message on the following frame.
        let id = crate::dialogs::manual_auth::input_id("hls", field);
        ctx.memory_mut(|memory| memory.request_focus(id));
        frame(&ctx, &mut dialog, at(2.0, Vec::new()));
        frame(
            &ctx,
            &mut dialog,
            at(2.1, vec![egui::Event::Text("x".to_owned())]),
        );
        let text = frame_text(&ctx, &mut dialog, at(2.2, Vec::new()), Language::English);
        assert!(!text.contains(UNAVAILABLE_EN), "{field}: {text}");
        assert!(!dialog.manual.is_unavailable());
    }
    Ok(())
}

#[test]
fn rejection_on_an_ineligible_plan_shows_the_fixed_reason_once() -> TestResult {
    let ctx = egui::Context::default();
    let loopback = Loopback::bind()?;
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::default();
    let mut dialog = cache_only_dialog(&loopback)?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    assert!(!dialog.manual.is_shown(), "cache-only plan has no inputs");
    dialog.manual.follow(Some("https://stale.test".to_owned()));
    fill(&mut dialog);
    start(&mut dialog, &ctx, &out, &mut manager);
    assert!(!dialog.is_downloading());
    assert!(is_empty(&dialog));

    for (time, lang, message) in [
        (1.0, Language::English, UNAVAILABLE_EN),
        (1.1, Language::Korean, UNAVAILABLE_KO),
        (1.2, Language::English, UNAVAILABLE_EN),
    ] {
        let text = frame_text(&ctx, &mut dialog, at(time, Vec::new()), lang);
        assert!(!dialog.manual.is_shown());
        assert_eq!(text.matches(message).count(), 1, "{lang:?}: {text}");
        assert!(!text.contains(HTTPS_ONLY_EN));
    }

    // A lifecycle transition clears it.
    dialog.select_variant(1);
    let text = frame_text(&ctx, &mut dialog, at(2.0, Vec::new()), Language::English);
    assert!(!text.contains(UNAVAILABLE_EN), "{text}");
    Ok(())
}

#[test]
fn http_notice_is_not_duplicated_by_a_rejection() -> TestResult {
    let ctx = egui::Context::default();
    let loopback = Loopback::bind()?;
    let out = tempfile::tempdir()?;
    let mut manager = MediaManager::default();
    let (records, master) = playlist_exchanges("http", &loopback.authority)?;
    let mut dialog = make_dialog_with_plan(&records, &master)?;
    frame(&ctx, &mut dialog, at(0.0, Vec::new()));
    dialog.manual.follow(Some("https://stale.test".to_owned()));
    fill(&mut dialog);
    start(&mut dialog, &ctx, &out, &mut manager);
    assert!(!dialog.is_downloading());
    let text = frame_text(&ctx, &mut dialog, at(1.0, Vec::new()), Language::English);
    assert_eq!(text.matches(HTTPS_ONLY_EN).count(), 1, "{text}");
    assert!(!text.contains(UNAVAILABLE_EN), "{text}");
    Ok(())
}
