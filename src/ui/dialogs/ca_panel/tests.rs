use super::*;

#[test]
fn registration_displays_the_prepared_send_error_verbatim() -> std::io::Result<()> {
    let directory = tempfile::tempdir()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    drop(receiver);
    let error = registration(Action::Check, &directory.path().join("ca"), |info| {
        sender
            .send(Event::Prepared(info))
            .map_err(|_| SendError(()))
    })
    .err();
    assert_eq!(
        error.map(|error| error.to_string()),
        Some(SendError(()).to_string())
    );
    Ok(())
}

#[test]
fn badge_offers_registration_until_the_ca_is_trusted() {
    assert_eq!(Badge::Busy(Action::Check).primary(), None);
    assert_eq!(Badge::Unknown.primary(), Some(Action::Install));
    assert_eq!(Badge::Failed.primary(), Some(Action::Install));
    for (status, action) in [
        (CaTrustStatus::NotInstalled, Some(Action::Install)),
        (CaTrustStatus::Untrusted, Some(Action::Install)),
        (CaTrustStatus::Trusted, None),
    ] {
        assert_eq!(Badge::Status(status).primary(), action);
    }
}

#[test]
fn badge_tones_follow_severity() {
    assert_eq!(
        Badge::Status(CaTrustStatus::Trusted).tone(),
        Some(Tone::Success)
    );
    assert_eq!(
        Badge::Status(CaTrustStatus::NotInstalled).tone(),
        Some(Tone::Warning)
    );
    assert_eq!(
        Badge::Status(CaTrustStatus::Untrusted).tone(),
        Some(Tone::Danger)
    );
    assert_eq!(Badge::Failed.tone(), Some(Tone::Danger));
    assert_eq!(Badge::Busy(Action::Check).tone(), None);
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
fn details_popup_text_is_not_justified_inside_menu_layout() {
    let panel = CaPanel {
        registration: Some(Registration {
            location: PathBuf::from(
                "/tmp/http-inspector-test-trust-store/very/long/path/pki/nssdb",
            ),
            status: CaTrustStatus::NotInstalled,
        }),
        ..CaPanel::default()
    };
    let directory = PathBuf::from("/tmp/http-inspector-test-ca/very/long/directory/path");
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
            panel.details(ui, &directory, Language::English);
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
        texts.iter().any(|(text, _)| text.contains("root-ca.pem")),
        "expected CA certificate path to render"
    );
    assert!(
        texts.iter().any(|(text, _)| text.contains("pki/nssdb")),
        "expected trust store path to render"
    );
    assert!(
        texts.iter().all(|(_, justified)| !justified),
        "expected no justified text in CA details popup: {texts:?}"
    );
}
