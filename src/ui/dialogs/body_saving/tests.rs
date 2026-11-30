use super::*;

#[test]
fn parses_only_valid_limits() {
    assert_eq!(parse_limit("limit_mib=512\n"), Some(512));
    assert_eq!(parse_limit("other=1\n limit_mib = 64 \n"), Some(64));
    for text in ["", "limit_mib=0", "limit_mib=x", "limit_mib=99999999"] {
        assert_eq!(parse_limit(text), None, "{text}");
    }
}

#[test]
fn saves_and_replaces_limit_settings() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("settings").join(SETTINGS_FILE);
    let mut saving = BodySaving {
        store: None,
        init_error: None,
        limit_mib: 64,
        settings_path: Some(path.clone()),
        settings_error: None,
        pending: None,
        status: None,
        confirmation: None,
        privacy_acknowledged: false,
        bulk: crate::ui::dialogs::bulk_save::BulkControls::default(),
        merge: crate::ui::dialogs::range_merge::MergeControls::default(),
    };
    for limit in [64, 128] {
        saving.limit_mib = limit;
        saving
            .save_settings()
            .map_err(|err| err.localized(Language::English))?;
        assert_eq!(parse_limit(&std::fs::read_to_string(&path)?), Some(limit));
    }
    Ok(())
}

#[test]
fn limit_save_errors_localize_in_english_and_korean() {
    assert_eq!(
        LimitSaveError::DirectoryUnavailable.localized(Language::English),
        "settings directory unavailable"
    );
    assert_eq!(
        LimitSaveError::DirectoryUnavailable.localized(Language::Korean),
        "설정 폴더를 사용할 수 없습니다"
    );
    assert_eq!(
        LimitSaveError::InvalidPath.localized(Language::English),
        "invalid settings path"
    );
    assert_eq!(
        LimitSaveError::InvalidPath.localized(Language::Korean),
        "유효하지 않은 설정 경로입니다"
    );
}

#[test]
fn a_running_save_blocks_a_new_request() -> io::Result<()> {
    let (task, _starter) = BackgroundTask::deferred();
    let mut saving = BodySaving {
        store: None,
        init_error: None,
        limit_mib: 1,
        settings_path: None,
        settings_error: None,
        pending: Some(task),
        status: Some(SaveStatus::Failed(BodySaveFailure::Other(
            "earlier".to_owned(),
        ))),
        confirmation: None,
        privacy_acknowledged: true,
        bulk: crate::ui::dialogs::bulk_save::BulkControls::default(),
        merge: crate::ui::dialogs::range_merge::MergeControls::default(),
    };
    assert!(saving.is_busy());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let exchange = runtime.block_on(sample_exchange())?;
    saving.request(
        &exchange,
        BodySide::Request,
        SaveFormat::Decoded,
        Ok(PathBuf::new()),
    );
    assert!(saving.pending.is_some(), "the running save is kept");
    assert_eq!(
        saving.status,
        Some(SaveStatus::Failed(BodySaveFailure::Other(
            "earlier".to_owned(),
        )))
    );
    Ok(())
}

/// Captures one rejected request through a real proxy.
async fn sample_exchange() -> io::Result<Exchange> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut proxy = http_inspector_core::interception::ProxyHandle::start(
        http_inspector_core::interception::ProxyConfig::loopback(0),
    )
    .map_err(io::Error::other)?;
    let mut client = tokio::net::TcpStream::connect(proxy.local_addr()).await?;
    client
        .write_all(b"GET ftp://example.invalid/ HTTP/1.1\r\nHost: example.invalid\r\nConnection: close\r\n\r\n")
        .await?;
    let mut response = Vec::new();
    client.read_to_end(&mut response).await?;
    let exchange = proxy
        .receive()
        .await
        .ok_or_else(|| io::Error::other("no capture"))?;
    proxy.stop().map_err(io::Error::other)?;
    Ok(exchange)
}

fn collect_text_shapes(shapes: &[egui::Shape], out: &mut Vec<(String, bool)>) {
    for shape in shapes {
        match shape {
            egui::Shape::Text(text) => {
                out.push((text.galley.text().to_owned(), text.galley.job.justify));
            }
            egui::Shape::Vec(nested) => collect_text_shapes(nested, out),
            _ => {}
        }
    }
}

#[test]
fn settings_menu_text_is_not_justified_inside_menu_layout() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let store = BodyStore::with_limits(directory.path(), 64 * MIB, 0)?;
    let saving = BodySaving {
        store: Some(store),
        init_error: None,
        limit_mib: 64,
        settings_path: None,
        settings_error: None,
        pending: None,
        status: None,
        confirmation: None,
        privacy_acknowledged: false,
        bulk: crate::ui::dialogs::bulk_save::BulkControls::default(),
        merge: crate::ui::dialogs::range_merge::MergeControls::default(),
    };
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
            let _ = saving.settings_menu(ui, Language::English);
        });
    });
    output.textures_delta.clear();
    let shapes: Vec<_> = output
        .shapes
        .into_iter()
        .map(|clipped| clipped.shape)
        .collect();
    let mut texts = Vec::new();
    collect_text_shapes(&shapes, &mut texts);
    assert!(
        texts.iter().any(|(text, _)| text.contains("stored in")),
        "expected body store summary text to render"
    );
    assert!(
        texts.iter().all(|(_, justified)| !justified),
        "expected no justified text in settings menu: {texts:?}"
    );
    Ok(())
}
