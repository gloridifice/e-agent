pub(crate) async fn save_temp_paste(text: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let path = e_runtime::temp_paste::save_text(&text)?;
        let path = path.to_string_lossy();
        // A leading slash in an unquoted Unix path would route to a command.
        #[cfg(unix)]
        let path = path.replace('\\', "\\\\");
        Ok(format!("\"{}\"", path.replace('"', "\\\"")))
    })
    .await
    .map_err(|error| error.to_string())?
}
