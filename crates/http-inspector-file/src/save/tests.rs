use super::*;

#[test]
fn missing_directory_is_typed_and_keeps_its_message() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let missing = directory.path().join("absent");
    let Err(error) = unique_file_path(&missing, "p", "txt") else {
        return Err(io::Error::other("missing directory accepted"));
    };
    assert!(is_missing_directory(&error));
    assert_eq!(
        error.to_string(),
        "Choose an existing save directory in the Save menu"
    );
    let other = io::Error::new(io::ErrorKind::NotADirectory, "other");
    assert!(!is_missing_directory(&other));
    Ok(())
}

#[test]
fn a_file_is_not_a_save_directory() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let file = directory.path().join("file.txt");
    std::fs::write(&file, b"x")?;
    assert!(existing_directory(&file).is_err_and(|error| is_missing_directory(&error)));
    assert_eq!(
        existing_directory(directory.path())?,
        directory.path().to_path_buf()
    );
    Ok(())
}

#[test]
fn unique_file_paths_never_collide() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let first = unique_file_path(directory.path(), "http-inspector", "png")?;
    let second = unique_file_path(directory.path(), "http-inspector", "png")?;
    assert_ne!(first, second);
    assert_eq!(first.parent(), Some(directory.path()));
    let name = first.file_name().map(|n| n.to_string_lossy().into_owned());
    let name = name.unwrap_or_default();
    assert!(name.starts_with("http-inspector-"));
    assert!(first.extension().is_some_and(|ext| ext == "png"));
    Ok(())
}

#[test]
fn new_folders_never_reuse_an_existing_name() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let first = new_folder_path(directory.path(), BODIES_FOLDER_PREFIX);
    std::fs::create_dir(&first)?;
    let second = new_folder_path(directory.path(), BODIES_FOLDER_PREFIX);
    assert_ne!(first, second);
    assert!(second.starts_with(directory.path()));
    Ok(())
}

#[test]
fn text_save_preserves_content_and_existing_files() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("url-map.txt");
    save_bytes_new(&path, b"first version\n")?;
    assert_eq!(std::fs::read_to_string(&path)?, "first version\n");
    assert!(save_bytes_new(&path, b"overwrite attempt\n").is_err());
    assert_eq!(std::fs::read_to_string(&path)?, "first version\n");
    Ok(())
}

#[test]
fn png_preserves_pixels_and_existing_files() -> io::Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("window.png");
    let rgba = [255, 0, 0, 255, 0, 0, 255, 255];
    save_rgba_png(&path, 2, 1, &rgba)?;
    let original = std::fs::read(&path)?;
    let decoder = png::Decoder::new(io::Cursor::new(&original));
    let mut reader = decoder.read_info().map_err(io::Error::other)?;
    let mut pixels = vec![0; 8];
    let info = reader.next_frame(&mut pixels).map_err(io::Error::other)?;
    assert_eq!((info.width, info.height), (2, 1));
    assert_eq!(pixels, rgba);
    assert!(save_rgba_png(&path, 2, 1, &rgba).is_err());
    assert_eq!(std::fs::read(&path)?, original);
    Ok(())
}
