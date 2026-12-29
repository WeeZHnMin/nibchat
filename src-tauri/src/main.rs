#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// 豆包请求体是四十多个键的大对象，json! 宏需要更高的递归上限。
#![recursion_limit = "256"]

mod agent;
mod app;
mod feature;
mod tools;

/// 建主窗口。
///
/// 以前写在 `tauri.conf.json` 的 `app.windows` 里，但那里没法按构建类型
/// 分支——`additionalBrowserArgs` 会被 dev 和 release 一起带上，等于打包版
/// 也开着 CDP 调试端口（任何本地进程都能连上去读对话、发命令）。
/// 改成代码建窗口，调试端口只在 `debug_assertions` 下加。
fn build_main_window(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // release 构建里下面那段 cfg 分支被排除，mut 就用不上了；
    // 但 dev 构建需要它，所以不能简单去掉。
    #[allow(unused_mut)]
    let mut builder =
        tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::default())
            .title("NibChat")
            .inner_size(540.0, 640.0)
            .min_inner_size(320.0, 480.0)
            .center()
            .resizable(true)
            .decorations(false)
            .transparent(true)
            .shadow(false);

    #[cfg(debug_assertions)]
    {
        builder = builder.additional_browser_args("--remote-debugging-port=9334");
    }

    builder.build()?;
    Ok(())
}

fn main() {
    tauri::Builder::default()
        // 必须最先注册：重复启动时新进程直接退出，并把已有窗口唤到前台。
        // 否则两个进程会抢全局热键、并发写 history.db / 配置文件、各挂一个托盘。
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            app::window::raise_main_window(app);
        }))
        .manage(app::shortcuts::ShortcutSettings::default())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    app::shortcuts::handle_shortcut(app, shortcut, event.state);
                })
                .build(),
        )
        .setup(|app| {
            build_main_window(app)?;
            app::bootstrap::initialize(app.handle())?;
            app::shortcuts::register(app.handle())?;
            // 装不上只是双击 Ctrl 不可用，不该拦住应用启动。
            if let Err(reason) = app::quick_translate::install(app.handle()) {
                eprintln!("[quick-translate] {reason}");
            }
            if let Err(reason) = app::screen_overlay::install(app.handle()) {
                eprintln!("[screenshot] {reason}");
            }
            app::tray::setup(app)?;
            if let Some(window) = app::window::main_window(app.handle()) {
                app::window::install_close_to_tray(&window);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app::window::hide_to_tray,
            app::window::show_window,
            app::memory::process_memory,
            app::window::minimize_window,
            app::window::toggle_always_on_top,
            app::shortcuts::get_shortcuts,
            app::shortcuts::set_shortcuts_suspended,
            app::shortcuts::update_shortcut,
            app::storage::create_conversation,
            app::storage::list_conversations,
            app::storage::set_conversation_provider,
            app::storage::append_message,
            app::storage::edit_user_message,
            app::storage::delete_messages_after,
            app::storage::switch_message_version,
            app::storage::get_message_versions,
            app::storage::load_messages,
            app::storage::load_message,
            agent::projection::get_system_prompt,
            agent::projection::set_system_prompt,
            agent::models::get_model_config,
            agent::models::save_model_config,
            agent::models::clear_model_api_key,
            agent::models::model_config_path,
            agent::models::test_model_config,
            agent::models::list_models,
            agent::models::set_reasoning_effort,
            agent::models::set_active_model,
            agent::models::list_saved_models,
            agent::chat::send_chat,
            agent::chat::cancel_stream,
            agent::chat::queue_user_input,
            tools::mcp::commands::get_mcp_servers,
            tools::mcp::commands::save_mcp_servers,
            tools::mcp::commands::refresh_mcp,
            tools::mcp::commands::get_workspace,
            tools::mcp::commands::set_workspace,
            tools::mcp::commands::get_workspace_history,
            tools::mcp::commands::forget_workspace,
            tools::mcp::commands::save_attachment,
            tools::mcp::commands::save_folder,
            tools::mcp::commands::import_folder,
            tools::mcp::commands::open_workspace_file,
            tools::mcp::commands::reveal_workspace,
            tools::mcp::commands::reveal_in_workspace,
            tools::mcp::commands::probe_workspace_file,
            agent::permissions::respond_approval,
            agent::permissions::get_permission_state,
            agent::permissions::set_approval_mode,
            feature::title::generate_conversation_title,
            feature::translate::translate_text,
            feature::translate::translate_engine,
            feature::translate::list_translations,
            feature::translate_config::get_translate_config,
            feature::translate_config::set_translate_config,
            app::speech::speak_text,
            app::speech::stop_speech,
            feature::memory::list_memories,
            feature::memory::create_memory,
            feature::memory::update_memory,
            feature::memory::remove_memory,
            feature::memory::clear_memories,
            feature::skills::get_skills_dir,
            feature::skills::reveal_skills_dir,
            feature::skills::list_skills,
            feature::account::get_account_state,
            feature::account::account_refresh,
            feature::account::account_login,
            feature::account::account_register_request_code,
            feature::account::account_register_verify,
            feature::account::account_logout,
            feature::account::account_change_password,
            feature::account::account_change_username,
            feature::account::get_remembered_login,
            feature::account::get_remembered_accounts,
            feature::account::remember_account,
            feature::account::record_account,
            feature::account::remember_account,
            feature::account::forget_account,
            feature::account::account_reset_password_request_code,
            feature::account::account_reset_password_verify,
            feature::cloud::rag_list_documents,
            feature::cloud::rag_document_detail,
            feature::cloud::rag_document_chunks,
            feature::cloud::rag_create_document,
            feature::cloud::rag_update_document,
            feature::cloud::rag_delete_document,
            feature::cloud::rag_stats,
            feature::cloud::rag_jobs,
            feature::cloud::rag_job,
            feature::cloud::rag_preview_chunks,
            feature::cloud::rag_search,
            feature::cloud::rag_wait_job,
            feature::cloud::rag_import_document,
            feature::chat_recall::schedule_chat_recall_summary,
            feature::chat_recall::chat_recall_status,
            feature::chat_recall::chat_recall_flush_now,
            app::clipboard::clipboard_has_image,
            app::clipboard::read_clipboard_image,
            app::clipboard::read_clipboard_text,
            app::clipboard::copy_text_to_clipboard,
            app::screen_overlay::begin_screen_capture,
            app::screen_overlay::take_screenshot,
            app::screen_overlay::get_capture_config,
            app::screen_overlay::set_capture_config,
            app::clipboard::copy_image_to_clipboard,
            app::open::open_external,
            agent::doubao::doubao_login,
            agent::doubao::doubao_login_state,
            agent::doubao::doubao_account,
            agent::doubao::doubao_logout,
            agent::doubao::client::doubao_probe,
            agent::doubao::turn::doubao_send_chat,
            agent::doubao::turn::doubao_status,
            agent::doubao::turn::doubao_catch_up_preview,
            agent::doubao::risk::doubao_risk_state,
            agent::doubao::risk::doubao_clear_risk,
            agent::doubao::memory::get_doubao_memory_state,
            agent::doubao::memory::set_doubao_memory_switch,
            agent::doubao::memory::delete_doubao_memory,
            agent::doubao::memory::clear_doubao_memories,
            agent::doubao::work::doubao_work_models,
            agent::doubao::work::doubao_work_quota,
            agent::doubao::work::doubao_work_send_chat,
        ])
        .run(tauri::generate_context!())
        .expect("error while running NibChat");
}
