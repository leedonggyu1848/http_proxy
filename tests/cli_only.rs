#![cfg(not(feature = "gui"))]

use std::process::Command;

#[test]
fn no_gui_invocation_explains_missing_feature() -> Result<(), Box<dyn std::error::Error>> {
    for args in [vec![], vec!["--port", "8080"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_http-proxy"))
            .args(args)
            .output()?;
        assert_eq!(output.status.code(), Some(2));
        assert!(
            String::from_utf8(output.stderr)?.contains("does not include the GUI"),
            "CLI-only binary must explain why the desktop app cannot open"
        );
        assert_eq!(output.stdout, Vec::<u8>::new());
    }
    Ok(())
}

#[test]
fn schema_remains_available_without_gui() -> Result<(), Box<dyn std::error::Error>> {
    let output = Command::new(env!("CARGO_BIN_EXE_http-proxy"))
        .arg("schema")
        .output()?;
    assert!(output.status.success());
    let schema: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(
        schema.get("schema").and_then(serde_json::Value::as_u64),
        Some(1)
    );
    Ok(())
}
