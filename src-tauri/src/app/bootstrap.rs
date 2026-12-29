use super::{paths, storage};
use tauri::{AppHandle, Manager};

pub fn initialize(app: &AppHandle) -> Result<(), String> {
    // 必须最先做：reqwest 用的是 rustls-no-provider，没装 provider 时
    // 任何 HTTPS 客户端一旦 build 就会 panic（No rustls crypto provider is configured）。
    crate::agent::doubao::util::install_crypto_provider();

    let _ = paths::ensure(app);

    let workspace = paths::ensure_workspace(app)?;
    let _ = crate::feature::skills::ensure(app);
    app.manage(storage::Storage::initialize(app)?);
    app.manage(crate::agent::models::ModelSettings::load(app));
    app.manage(crate::agent::chat::ActiveStreams::default());
    app.manage(crate::agent::chat::QueuedInput::default());
    app.manage(crate::agent::media::QueuedImages::default());
    app.manage(crate::tools::mcp::McpManager::new(workspace));
    app.manage(crate::agent::permissions::Permissions::load(app));
    app.manage(crate::agent::doubao::risk::RiskState::default());
    crate::tools::mcp::commands::initialize(app);
    crate::feature::chat_recall::start_flush_loop(app);
    Ok(())
}
