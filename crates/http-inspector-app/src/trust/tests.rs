use super::*;

#[test]
fn register_displays_the_prepared_send_error_verbatim() -> std::io::Result<()> {
    let directory = tempfile::tempdir()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    drop(receiver);
    let error = register(Action::Check, &directory.path().join("ca"), |info| {
        sender.send(info).map_err(|_| SendError(()))
    })
    .err();
    assert_eq!(
        error.map(|error| error.to_string()),
        Some(SendError(()).to_string())
    );
    Ok(())
}
