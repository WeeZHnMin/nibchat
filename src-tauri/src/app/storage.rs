use rusqlite::{params, Connection};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::AppHandle;

#[derive(Clone, serde::Serialize)]
pub struct Conversation {
    id: String,
    title: String,
    created_at: i64,
    updated_at: i64,

    protocol: String,

    doubao_mode: Option<String>,
}

/// 一条翻译记录。图片只留张数——data URL 太大，存进去数据库会爆炸，
/// 而且重放一张几 MB 的图也没人真的需要。
#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslationEntry {
    #[serde(default)]
    pub id: String,
    pub source_lang: String,
    pub target_lang: String,
    pub domain: String,
    pub input: String,
    #[serde(default)]
    pub image_count: i64,
    pub output: String,
    pub phonetic: Option<String>,
    pub engine: String,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Clone, serde::Serialize)]
pub struct StoredMessage {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    pub parts: serde_json::Value,
    pub created_at: i64,
}

pub struct Storage {
    connection: std::sync::Mutex<Connection>,
}

fn timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn database_path(app: &AppHandle) -> Result<PathBuf, String> {
    crate::app::paths::config_dir(app).map(|path| path.join("history.db"))
}

// 迁移只加表/加列，保证旧版本打开新库也能正常跑。
const SCHEMA_VERSION: i64 = 6;

fn migrate(connection: &Connection) -> Result<(), String> {
    let version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|error| error.to_string())?;
    if version >= SCHEMA_VERSION {
        return Ok(());
    }

    if version < 1 {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS provider_sessions (
                     conversation_id TEXT PRIMARY KEY,
                     provider TEXT NOT NULL,
                     remote_id TEXT NOT NULL,
                     section_id TEXT NOT NULL,
                     last_index INTEGER,
                     created_at INTEGER NOT NULL,
                     updated_at INTEGER NOT NULL,
                     FOREIGN KEY (conversation_id) REFERENCES conversations(id) ON DELETE CASCADE
                 );
                 PRAGMA user_version = 1;",
            )
            .map_err(|error| error.to_string())?;
    }

    if version < 2 {
        connection
            .execute_batch(
                "ALTER TABLE conversations ADD COLUMN protocol TEXT NOT NULL DEFAULT 'openai';
                 ALTER TABLE conversations ADD COLUMN doubao_mode TEXT;
                 PRAGMA user_version = 2;",
            )
            .map_err(|error| error.to_string())?;
    }

    if version < 3 {
        connection
            .execute_batch(
                "ALTER TABLE provider_sessions ADD COLUMN synced_message_id TEXT;
                 PRAGMA user_version = 3;",
            )
            .map_err(|error| error.to_string())?;
    }

    // 工具清单是否已经发给过豆包。用「新会话」判断不可靠：第一条消息可能是
    // 音乐/图片技能请求（那种请求不能带 manifest），之后会话不再是新的，
    // 就再也没有机会把完整工具清单发过去了。
    if version < 4 {
        connection
            .execute_batch(
                "ALTER TABLE provider_sessions ADD COLUMN tools_introduced INTEGER NOT NULL DEFAULT 0;
                 PRAGMA user_version = 4;",
            )
            .map_err(|error| error.to_string())?;
    }

    // 翻译记录。图片只存张数不存内容——一张 data URL 动辄几 MB，
    // 而且真正的图还在用户自己的剪贴板/文件里，重放的意义不大。
    if version < 5 {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS translate_history (
                     id TEXT PRIMARY KEY,
                     source_lang TEXT NOT NULL,
                     target_lang TEXT NOT NULL,
                     domain TEXT NOT NULL,
                     input TEXT NOT NULL,
                     image_count INTEGER NOT NULL DEFAULT 0,
                     output TEXT NOT NULL,
                     phonetic TEXT,
                     engine TEXT NOT NULL,
                     created_at INTEGER NOT NULL
                 );
                 CREATE INDEX IF NOT EXISTS idx_translate_history_created
                     ON translate_history(created_at DESC);
                 PRAGMA user_version = 5;",
            )
            .map_err(|error| error.to_string())?;
    }

    // 会话列表按 updated_at 倒序取全部（没有 LIMIT）。表上没有这个索引时，
    // SQLite 每次都要把整表读出来再排序；会话说攒到几百条会有感知。
    if version < 6 {
        connection
            .execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_conversations_updated
                     ON conversations(updated_at DESC);
                 PRAGMA user_version = 6;",
            )
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

impl Storage {
    pub fn initialize(app: &AppHandle) -> Result<Self, String> {
        let path = database_path(app)?;
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
        }
        Self::open_at(&path)
    }

    pub fn open_at(path: &std::path::Path) -> Result<Self, String> {
        let connection = Connection::open(path).map_err(|error| error.to_string())?;
        connection
            .busy_timeout(Duration::from_secs(3))
            .map_err(|error| error.to_string())?;
        connection
            .execute_batch(
                "PRAGMA foreign_keys = ON;
                 PRAGMA journal_mode = WAL;
                 CREATE TABLE IF NOT EXISTS conversations (
                     id TEXT PRIMARY KEY,
                     title TEXT NOT NULL,
                     created_at INTEGER NOT NULL,
                     updated_at INTEGER NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS messages (
                     id TEXT PRIMARY KEY,
                     conversation_id TEXT NOT NULL,
                     role TEXT NOT NULL,
                     parts TEXT NOT NULL,
                     created_at INTEGER NOT NULL,
                     FOREIGN KEY (conversation_id) REFERENCES conversations(id) ON DELETE CASCADE
                 );
                 CREATE INDEX IF NOT EXISTS messages_conversation_index
                 ON messages(conversation_id, created_at);",
            )
            .map_err(|error| error.to_string())?;
        migrate(&connection)?;
        Ok(Self {
            connection: std::sync::Mutex::new(connection),
        })
    }
}

fn normalize_protocol(raw: Option<&str>) -> String {
    match raw.map(str::trim).unwrap_or("") {
        "doubao" => "doubao".to_string(),
        _ => "openai".to_string(),
    }
}

fn normalize_doubao_mode(raw: Option<&str>) -> Option<String> {
    match raw.map(str::trim).unwrap_or("") {
        "expert" | "专家" | "3" | "deep" => Some("expert".to_string()),
        "fast" | "快速" | "0" => Some("fast".to_string()),
        _ => None,
    }
}

#[tauri::command]
pub fn create_conversation(
    title: Option<String>,
    protocol: Option<String>,
    doubao_mode: Option<String>,
    state: tauri::State<Storage>,
) -> Result<Conversation, String> {
    state.new_conversation(title, protocol.as_deref(), doubao_mode.as_deref())
}

#[tauri::command]
pub fn set_conversation_provider(
    conversation_id: String,
    protocol: String,
    doubao_mode: Option<String>,
    state: tauri::State<Storage>,
) -> Result<(), String> {
    state.update_provider(&conversation_id, &protocol, doubao_mode.as_deref())
}

impl Storage {
    pub fn new_conversation(
        &self,
        title: Option<String>,
        protocol: Option<&str>,
        doubao_mode: Option<&str>,
    ) -> Result<Conversation, String> {
        let now = timestamp();
        let conversation = Conversation {
            id: uuid::Uuid::new_v4().to_string(),
            title: title
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "新对话".into()),
            created_at: now,
            updated_at: now,
            protocol: normalize_protocol(protocol),
            doubao_mode: normalize_doubao_mode(doubao_mode),
        };
        self.connection
            .lock()
            .map_err(|error| error.to_string())?
            .execute(
                "INSERT INTO conversations (id, title, created_at, updated_at, protocol, doubao_mode)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    conversation.id,
                    conversation.title,
                    conversation.created_at,
                    conversation.updated_at,
                    conversation.protocol,
                    conversation.doubao_mode
                ],
            )
            .map_err(|error| error.to_string())?;
        Ok(conversation)
    }

    pub fn update_provider(
        &self,
        conversation_id: &str,
        protocol: &str,
        doubao_mode: Option<&str>,
    ) -> Result<(), String> {
        self.connection
            .lock()
            .map_err(|error| error.to_string())?
            .execute(
                "UPDATE conversations SET protocol = ?1, doubao_mode = ?2 WHERE id = ?3",
                params![
                    normalize_protocol(Some(protocol)),
                    normalize_doubao_mode(doubao_mode),
                    conversation_id
                ],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn conversation_provider(
        &self,
        conversation_id: &str,
    ) -> Result<Option<(String, Option<String>)>, String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT protocol, doubao_mode FROM conversations WHERE id = ?1")
            .map_err(|error| error.to_string())?;
        let mut rows = statement
            .query_map([conversation_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|error| error.to_string())?;
        match rows.next() {
            Some(row) => row.map(Some).map_err(|error| error.to_string()),
            None => Ok(None),
        }
    }
}

#[tauri::command]
pub fn list_conversations(state: tauri::State<Storage>) -> Result<Vec<Conversation>, String> {
    let connection = state.connection.lock().map_err(|error| error.to_string())?;
    let mut statement = connection
        .prepare(
            "SELECT id, title, created_at, updated_at, protocol, doubao_mode
             FROM conversations ORDER BY updated_at DESC",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok(Conversation {
                id: row.get(0)?,
                title: row.get(1)?,
                created_at: row.get(2)?,
                updated_at: row.get(3)?,
                protocol: row.get(4)?,
                doubao_mode: row.get(5)?,
            })
        })
        .map_err(|error| error.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())
}

impl Storage {
    pub fn insert_message(
        &self,
        conversation_id: String,
        role: String,
        parts: serde_json::Value,
    ) -> Result<StoredMessage, String> {
        if !["user", "assistant"].contains(&role.as_str()) || !parts.is_array() {
            return Err("无效的消息内容".into());
        }
        let now = timestamp();
        let message = StoredMessage {
            id: uuid::Uuid::new_v4().to_string(),
            conversation_id,
            role,
            parts,
            created_at: now,
        };
        let serialized = serde_json::to_string(&message.parts).map_err(|error| error.to_string())?;
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        connection
            .execute(
                "INSERT INTO messages (id, conversation_id, role, parts, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![message.id, message.conversation_id, message.role, serialized, message.created_at],
            )
            .map_err(|error| error.to_string())?;
        connection
            .execute(
                "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
                params![now, message.conversation_id],
            )
            .map_err(|error| error.to_string())?;
        Ok(message)
    }

    /// 只改标题，不动 `updated_at`——生成标题不该让会话在列表里跳到最前。
    pub fn set_conversation_title(&self, conversation_id: &str, title: &str) -> Result<(), String> {
        self.connection
            .lock()
            .map_err(|error| error.to_string())?
            .execute(
                "UPDATE conversations SET title = ?1 WHERE id = ?2",
                params![title, conversation_id],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    /// 记一条翻译。图片只存张数，不存 data URL。
    pub fn save_translation(&self, entry: &TranslationEntry) -> Result<(), String> {
        self.connection
            .lock()
            .map_err(|error| error.to_string())?
            .execute(
                "INSERT INTO translate_history
                   (id, source_lang, target_lang, domain, input, image_count, output, phonetic, engine, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    entry.id,
                    entry.source_lang,
                    entry.target_lang,
                    entry.domain,
                    entry.input,
                    entry.image_count,
                    entry.output,
                    entry.phonetic,
                    entry.engine,
                    entry.created_at
                ],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn translations(&self, limit: i64) -> Result<Vec<TranslationEntry>, String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT id, source_lang, target_lang, domain, input, image_count,
                        output, phonetic, engine, created_at
                 FROM translate_history
                 ORDER BY created_at DESC
                 LIMIT ?1",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![limit], |row| {
                Ok(TranslationEntry {
                    id: row.get(0)?,
                    source_lang: row.get(1)?,
                    target_lang: row.get(2)?,
                    domain: row.get(3)?,
                    input: row.get(4)?,
                    image_count: row.get(5)?,
                    output: row.get(6)?,
                    phonetic: row.get(7)?,
                    engine: row.get(8)?,
                    created_at: row.get(9)?,
                })
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())
    }

    pub fn messages(&self, conversation_id: &str) -> Result<Vec<StoredMessage>, String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT id, conversation_id, role, parts, created_at FROM messages WHERE conversation_id = ?1 ORDER BY created_at, rowid")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([conversation_id], |row| {
                let parts: String = row.get(3)?;
                Ok(StoredMessage {
                    id: row.get(0)?,
                    conversation_id: row.get(1)?,
                    role: row.get(2)?,
                    parts: serde_json::from_str(&parts).unwrap_or(serde_json::Value::Array(vec![])),
                    created_at: row.get(4)?,
                })
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())
    }
}

#[tauri::command]
pub fn append_message(
    conversation_id: String,
    role: String,
    parts: serde_json::Value,
    state: tauri::State<Storage>,
) -> Result<StoredMessage, String> {
    state.insert_message(conversation_id, role, parts)
}

/// 改写一条用户消息的内容。只允许用户消息，避免误改回答。
#[tauri::command]
pub fn edit_user_message(
    message_id: String,
    parts: serde_json::Value,
    state: tauri::State<Storage>,
) -> Result<(), String> {
    if !parts.is_array() {
        return Err("无效的消息内容".into());
    }
    let serialized = serde_json::to_string(&parts).map_err(|error| error.to_string())?;
    let connection = state.connection.lock().map_err(|error| error.to_string())?;
    let updated = connection
        .execute(
            "UPDATE messages SET parts = ?1 WHERE id = ?2 AND role = 'user'",
            params![serialized, message_id],
        )
        .map_err(|error| error.to_string())?;
    if updated == 0 {
        return Err("没有这条用户消息".into());
    }
    Ok(())
}

/// 删掉这条消息之后的所有消息。编辑后旧回答已经和问题脱节，要一起清掉。
#[tauri::command]
pub fn delete_messages_after(
    conversation_id: String,
    message_id: String,
    state: tauri::State<Storage>,
) -> Result<usize, String> {
    let connection = state.connection.lock().map_err(|error| error.to_string())?;
    let removed = connection
        .execute(
            "DELETE FROM messages
             WHERE conversation_id = ?1
               AND rowid > (SELECT rowid FROM messages WHERE id = ?2)",
            params![conversation_id, message_id],
        )
        .map_err(|error| error.to_string())?;
    Ok(removed)
}

#[tauri::command]
pub fn load_messages(
    conversation_id: String,
    state: tauri::State<Storage>,
) -> Result<Vec<StoredMessage>, String> {
    state.messages(&conversation_id)
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSession {
    pub conversation_id: String,
    pub provider: String,
    pub remote_id: String,
    pub section_id: String,
    pub last_index: Option<i64>,

    pub synced_message_id: Option<String>,

    /// 完整工具清单是否已经发给过远端。只在普通对话时置位，技能请求不算。
    pub tools_introduced: bool,
}

impl Storage {
    pub fn clear_provider_sessions(&self, provider: &str) -> Result<(), String> {
        self.connection
            .lock()
            .map_err(|error| error.to_string())?
            .execute(
                "DELETE FROM provider_sessions WHERE provider = ?1",
                [provider],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn remote_session(&self, conversation_id: &str) -> Result<Option<RemoteSession>, String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT conversation_id, provider, remote_id, section_id, last_index, synced_message_id, tools_introduced
                 FROM provider_sessions WHERE conversation_id = ?1",
            )
            .map_err(|error| error.to_string())?;
        let mut rows = statement
            .query_map([conversation_id], |row| {
                Ok(RemoteSession {
                    conversation_id: row.get(0)?,
                    provider: row.get(1)?,
                    remote_id: row.get(2)?,
                    section_id: row.get(3)?,
                    last_index: row.get(4)?,
                    synced_message_id: row.get(5)?,
                    tools_introduced: row.get::<_, i64>(6)? != 0,
                })
            })
            .map_err(|error| error.to_string())?;
        match rows.next() {
            Some(row) => row.map(Some).map_err(|error| error.to_string()),
            None => Ok(None),
        }
    }

    pub fn save_remote_session(&self, session: &RemoteSession) -> Result<(), String> {
        let now = timestamp();
        self.connection
            .lock()
            .map_err(|error| error.to_string())?
            .execute(
                "INSERT INTO provider_sessions
                     (conversation_id, provider, remote_id, section_id, last_index, synced_message_id, tools_introduced, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
                 ON CONFLICT(conversation_id) DO UPDATE SET
                     provider = excluded.provider,
                     remote_id = excluded.remote_id,
                     section_id = excluded.section_id,
                     last_index = excluded.last_index,
                     synced_message_id = excluded.synced_message_id,
                     tools_introduced = excluded.tools_introduced,
                     updated_at = excluded.updated_at",
                params![
                    session.conversation_id,
                    session.provider,
                    session.remote_id,
                    session.section_id,
                    session.last_index,
                    session.synced_message_id,
                    if session.tools_introduced { 1 } else { 0 },
                    now
                ],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_falls_back_to_openai_for_anything_unknown() {
        assert_eq!(normalize_protocol(Some("doubao")), "doubao");
        assert_eq!(normalize_protocol(Some("  doubao  ")), "doubao");
        assert_eq!(normalize_protocol(Some("openai")), "openai");
        // 老库、拼错、空值都落到 openai——这是历史默认，不能变成其他值。
        assert_eq!(normalize_protocol(None), "openai");
        assert_eq!(normalize_protocol(Some("")), "openai");
        assert_eq!(normalize_protocol(Some("豆包")), "openai");
    }

    #[test]
    fn doubao_mode_accepts_every_spelling() {
        for expert in ["expert", "专家", "3", "deep", " expert "] {
            assert_eq!(
                normalize_doubao_mode(Some(expert)).as_deref(),
                Some("expert"),
                "{expert} 应归一成 expert"
            );
        }
        for fast in ["fast", "快速", "0"] {
            assert_eq!(
                normalize_doubao_mode(Some(fast)).as_deref(),
                Some("fast"),
                "{fast} 应归一成 fast"
            );
        }
        // 认不出来返回 None，由调用方自己决定默认值。
        assert_eq!(normalize_doubao_mode(None), None);
        assert_eq!(normalize_doubao_mode(Some("")), None);
        assert_eq!(normalize_doubao_mode(Some("ultra")), None);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nibchat-storage-{tag}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seed_conversation(storage: &Storage) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        storage
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO conversations (id, title, created_at, updated_at) VALUES (?1, 't', 1, 1)",
                [&id],
            )
            .unwrap();
        id
    }

    #[test]
    fn migration_sets_version_and_creates_table() {
        let dir = temp_dir("migrate");
        let path = dir.join("history.db");
        let storage = Storage::open_at(&path).unwrap();
        let version: i64 = storage
            .connection
            .lock()
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let count: i64 = storage
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='provider_sessions'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn legacy_database_keeps_working_after_migration() {
        let dir = temp_dir("legacy");
        let path = dir.join("history.db");

        {
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE conversations (
                         id TEXT PRIMARY KEY, title TEXT NOT NULL,
                         created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
                     );
                     CREATE TABLE messages (
                         id TEXT PRIMARY KEY, conversation_id TEXT NOT NULL,
                         role TEXT NOT NULL, parts TEXT NOT NULL, created_at INTEGER NOT NULL
                     );
                     INSERT INTO conversations VALUES ('c1', '旧会话', 1, 1);
                     INSERT INTO messages VALUES ('m1', 'c1', 'user', '[{\"type\":\"text\",\"text\":\"你好\"}]', 1);
                     PRAGMA user_version = 0;",
                )
                .unwrap();
        }

        let storage = Storage::open_at(&path).unwrap();

        let messages = storage.messages("c1").unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, "user");

        assert!(storage.remote_session("c1").unwrap().is_none());
    }

    #[test]
    fn remote_session_roundtrip() {
        let dir = temp_dir("session");
        let storage = Storage::open_at(&dir.join("history.db")).unwrap();
        let conversation = seed_conversation(&storage);

        let session = RemoteSession {
            conversation_id: conversation.clone(),
            provider: "doubao".into(),
            remote_id: "remote-1".into(),
            section_id: "sec-1".into(),
            last_index: Some(4),
            synced_message_id: Some("m-4".into()),
            tools_introduced: false,
        };
        storage.save_remote_session(&session).unwrap();

        let loaded = storage.remote_session(&conversation).unwrap().unwrap();
        assert_eq!(loaded.remote_id, "remote-1");
        assert_eq!(loaded.last_index, Some(4));
        assert_eq!(loaded.synced_message_id.as_deref(), Some("m-4"));
        assert!(!loaded.tools_introduced, "默认还没介绍过工具");

        let updated = RemoteSession {
            last_index: Some(5),
            synced_message_id: Some("m-9".into()),
            ..session
        };
        storage.save_remote_session(&updated).unwrap();
        let reloaded = storage.remote_session(&conversation).unwrap().unwrap();
        assert_eq!(reloaded.last_index, Some(5));
        assert_eq!(reloaded.synced_message_id.as_deref(), Some("m-9"));
    }

    #[test]
    fn conversations_carry_their_own_protocol() {
        let dir = temp_dir("provider");
        let storage = Storage::open_at(&dir.join("history.db")).unwrap();

        let plain = storage.new_conversation(Some("普通".into()), None, None).unwrap();
        assert_eq!(plain.protocol, "openai");
        assert_eq!(plain.doubao_mode, None);

        let doubao = storage
            .new_conversation(Some("豆包".into()), Some("doubao"), Some("expert"))
            .unwrap();
        assert_eq!(
            storage.conversation_provider(&doubao.id).unwrap(),
            Some(("doubao".to_string(), Some("expert".to_string())))
        );

        assert_eq!(
            storage.conversation_provider(&plain.id).unwrap(),
            Some(("openai".to_string(), None))
        );

        storage.update_provider(&plain.id, "doubao", Some("fast")).unwrap();
        assert_eq!(
            storage.conversation_provider(&plain.id).unwrap(),
            Some(("doubao".to_string(), Some("fast".to_string())))
        );

        storage.update_provider(&doubao.id, "gemini", None).unwrap();
        assert_eq!(
            storage.conversation_provider(&doubao.id).unwrap(),
            Some(("openai".to_string(), None))
        );

        assert_eq!(storage.conversation_provider("nope").unwrap(), None);
    }

    #[test]
    fn legacy_rows_default_to_openai_after_migration() {
        let dir = temp_dir("provider-legacy");
        let path = dir.join("history.db");
        {
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE conversations (
                         id TEXT PRIMARY KEY, title TEXT NOT NULL,
                         created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
                     );
                     CREATE TABLE provider_sessions (
                         conversation_id TEXT PRIMARY KEY,
                         provider TEXT NOT NULL,
                         remote_id TEXT NOT NULL,
                         section_id TEXT NOT NULL,
                         last_index INTEGER,
                         created_at INTEGER NOT NULL,
                         updated_at INTEGER NOT NULL
                     );
                     INSERT INTO conversations VALUES ('c-old', '老会话', 1, 1);
                     PRAGMA user_version = 1;",
                )
                .unwrap();
        }
        let storage = Storage::open_at(&path).unwrap();
        assert_eq!(
            storage.conversation_provider("c-old").unwrap(),
            Some(("openai".to_string(), None))
        );
    }

    #[test]
    fn messages_still_roundtrip_with_parts_json() {        let dir = temp_dir("message");
        let storage = Storage::open_at(&dir.join("history.db")).unwrap();
        let conversation = seed_conversation(&storage);
        let parts = serde_json::json!([{"type":"text","text":"hi"}]);
        let stored = storage
            .insert_message(conversation.clone(), "user".into(), parts.clone())
            .unwrap();
        assert_eq!(stored.parts, parts);
        assert_eq!(storage.messages(&conversation).unwrap().len(), 1);

        assert!(storage
            .insert_message(conversation, "system".into(), parts)
            .is_err());
    }
}
