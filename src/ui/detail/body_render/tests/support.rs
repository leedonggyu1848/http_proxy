//! Frame-running and galley lookup helpers shared by the body view tests.

use super::super::*;
use eframe::egui::Galley;

pub(super) fn run(
    cache: &mut BodyViewCache,
    ctx: &egui::Context,
    source: &BodySource<'_>,
    mode: ViewMode,
) {
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let _ = cache.show(ui, source, mode, Language::English);
    });
    output.textures_delta.clear();
}

pub(super) fn cached_text_galley(
    cache: &BodyViewCache,
) -> Result<(&LayoutJob, Arc<Galley>), String> {
    match &cache.response.shown {
        Some(Content::Ready {
            job,
            galley: Some((_, galley)),
            ..
        }) => Ok((job, Arc::clone(galley))),
        _ => Err("expected laid-out text body".to_owned()),
    }
}
