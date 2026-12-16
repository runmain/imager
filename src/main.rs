use imageclient::core::default_db_path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let db_path = std::env::var_os("IMAGECLIENT_DB")
        .map(Into::into)
        .unwrap_or_else(default_db_path);
    match imageclient::gpui_ui::run_app(db_path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
