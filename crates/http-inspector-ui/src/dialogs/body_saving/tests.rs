use super::*;

#[test]
fn saves_limit_settings_through_the_core_settings() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let settings = directory.path().join("settings");
    let mut saving = BodySaving::without_store();
    saving.settings = Settings::at(settings.clone());
    saving.set_limit(128);
    assert_eq!(saving.settings_error, None);
    assert_eq!(Settings::at(&settings).body_store_limit_mib(), Some(128));
    Ok(())
}

#[test]
fn without_a_settings_directory_saving_the_limit_fails() {
    let mut saving = BodySaving::without_store();
    saving.set_limit(128);
    assert_eq!(
        saving.settings_error,
        Some(LimitSaveError::DirectoryUnavailable)
    );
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
}

#[test]
fn a_running_save_blocks_a_new_request() -> io::Result<()> {
    let (task, _starter) = BackgroundTask::deferred();
    let mut saving = BodySaving {
        storage: Storage::unavailable(),
        init_error: None,
        limit_mib: 1,
        settings: Settings::unavailable(),
        settings_error: None,
        pending: Some(task),
        status: Some(ResultNotice::new(
            SaveStatus::Failed(BodySaveFailure::Other("earlier".to_owned())),
            true,
        )),
        confirmation: None,
        privacy_acknowledged: true,
        bulk: crate::dialogs::bulk_save::BulkControls::default(),
        merge: crate::dialogs::range_merge::MergeControls::default(),
    };
    assert!(saving.is_busy());
    let exchange =
        http_inspector_app::test_support::rejected_exchange().map_err(io::Error::other)?;
    saving.request(
        &exchange,
        BodySide::Request,
        SaveFormat::Decoded,
        Ok(PathBuf::new()),
    );
    assert!(saving.pending.is_some(), "the running save is kept");
    assert!(matches!(
        saving.status.as_ref().map(ResultNotice::body),
        Some(SaveStatus::Failed(BodySaveFailure::Other(detail))) if detail == "earlier"
    ));
    Ok(())
}

#[test]
fn failed_body_save_is_a_notice_and_not_a_status_item() -> io::Result<()> {
    let mut saving = BodySaving::without_store();
    let exchange =
        http_inspector_app::test_support::rejected_exchange().map_err(io::Error::other)?;
    saving.request(
        &exchange,
        BodySide::Request,
        SaveFormat::Decoded,
        Err(io::Error::other("unwritable folder")),
    );

    assert!(saving.has_notice());
    assert_eq!(
        saving.status_items(Language::English),
        Vec::<StatusItem>::new()
    );
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        saving.notice(ui, Language::English);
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
        texts
            .iter()
            .any(|(text, _)| text.contains("unwritable folder"))
    );
    Ok(())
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
    let storage = Storage::at(directory.path(), 64, 0);
    assert!(storage.is_available());
    let saving = BodySaving {
        storage,
        init_error: None,
        limit_mib: 64,
        settings: Settings::unavailable(),
        settings_error: None,
        pending: None,
        status: None,
        confirmation: None,
        privacy_acknowledged: false,
        bulk: crate::dialogs::bulk_save::BulkControls::default(),
        merge: crate::dialogs::range_merge::MergeControls::default(),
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
