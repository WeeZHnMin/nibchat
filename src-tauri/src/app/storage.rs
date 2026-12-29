use rusqlite::{params, Connection, OptionalExtension};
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
    #[serde(default)]
    pub alternatives: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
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

/// 一条个人记忆（全局，跨会话共享）。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEntry {
    pub id: String,
    pub content: String,
    pub kind: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 会话检索用的一行消息：带 rowid 才能做「总结到哪了」的游标。
#[derive(Clone, Debug)]
pub struct RecallMessage {
    pub rowid: i64,
    pub role: String,
    pub parts: serde_json::Value,
}

/// 未登录 / 入库失败时留在本地的待补传摘要。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecallPendingDoc {
    pub id: i64,
    pub conversation_id: String,
    pub title: String,
    pub content: String,
    pub attempts: i64,
    pub last_error: Option<String>,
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
const SCHEMA_VERSION: i64 = 10;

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

    // 消息编辑的多版本。messages 表始终只放当前生效的那一版，
    // 旧版本连同它之后的对话快照归档在 message_versions 里。
    //
    // 逐句执行而不是整段 batch：ALTER 加列在 SQLite 里没有 IF NOT EXISTS，
    // 半途失败会让 user_version 停在旧值，下次启动重跑时又因为列已存在而报错。
    if version < 7 {
        let has_column = |table: &str, column: &str| -> bool {
            connection
                .prepare(&format!("PRAGMA table_info({table})"))
                .and_then(|mut statement| {
                    let names = statement
                        .query_map([], |row| row.get::<_, String>(1))?
                        .filter_map(Result::ok)
                        .collect::<Vec<_>>();
                    Ok(names.iter().any(|name| name == column))
                })
                .unwrap_or(false)
        };
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS message_versions (
                     slot_id TEXT NOT NULL,
                     version_index INTEGER NOT NULL,
                     parts TEXT NOT NULL,
                     tail TEXT NOT NULL,
                     created_at INTEGER NOT NULL,
                     PRIMARY KEY (slot_id, version_index)
                 );",
            )
            .map_err(|error| error.to_string())?;
        if !has_column("messages", "version_index") {
            connection
                .execute_batch(
                    "ALTER TABLE messages ADD COLUMN version_index INTEGER NOT NULL DEFAULT 1;",
                )
                .map_err(|error| error.to_string())?;
        }
        if !has_column("messages", "slot_id") {
            connection
                .execute_batch("ALTER TABLE messages ADD COLUMN slot_id TEXT;")
                .map_err(|error| error.to_string())?;
        }
        connection
            .execute_batch("PRAGMA user_version = 7;")
            .map_err(|error| error.to_string())?;
    }

    // 翻译结果的结构化附加信息：备选译法（JSON 数组）和说明。
    if version < 8 {
        let has_column = |table: &str, column: &str| -> bool {
            connection
                .prepare(&format!("PRAGMA table_info({table})"))
                .and_then(|mut statement| {
                    let names = statement
                        .query_map([], |row| row.get::<_, String>(1))?
                        .filter_map(Result::ok)
                        .collect::<Vec<_>>();
                    Ok(names.iter().any(|name| name == column))
                })
                .unwrap_or(false)
        };
        if !has_column("translate_history", "alternatives") {
            connection
                .execute_batch("ALTER TABLE translate_history ADD COLUMN alternatives TEXT;")
                .map_err(|error| error.to_string())?;
        }
        if !has_column("translate_history", "notes") {
            connection
                .execute_batch("ALTER TABLE translate_history ADD COLUMN notes TEXT;")
                .map_err(|error| error.to_string())?;
        }
        connection
            .execute_batch("PRAGMA user_version = 8;")
            .map_err(|error| error.to_string())?;
    }

    // 个人记忆：全局，跨会话共享，最多 50 条（上限在 feature::memory 里管）。
    if version < 9 {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS memories (
                     id TEXT PRIMARY KEY,
                     content TEXT NOT NULL,
                     kind TEXT NOT NULL DEFAULT 'fact',
                     created_at INTEGER NOT NULL,
                     updated_at INTEGER NOT NULL
                 );
                 PRAGMA user_version = 9;",
            )
            .map_err(|error| error.to_string())?;
    }

    // 全局会话检索：游标（总结到哪条消息）和离线待补传队列。
    // 文档本身的归属靠服务端的 source/source_id，不再在本机存映射。
    if version < 10 {
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS chat_recall_state (
                     conversation_id TEXT PRIMARY KEY,
                     last_summarized_rowid INTEGER NOT NULL DEFAULT 0,
                     updated_at INTEGER NOT NULL
                 );
                 CREATE TABLE IF NOT EXISTS chat_recall_pending (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     conversation_id TEXT NOT NULL,
                     title TEXT NOT NULL,
                     content TEXT NOT NULL,
                     created_at INTEGER NOT NULL,
                     attempts INTEGER NOT NULL DEFAULT 0,
                     last_error TEXT
                 );
                 PRAGMA user_version = 10;",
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
        repair_work_boundaries(&connection)?;
        Ok(Self {
            connection: std::sync::Mutex::new(connection),
        })
    }
}

fn repair_work_boundaries(connection: &Connection) -> Result<(), String> {
    let operation = "%\"type\":\"work-operation\"%";
    let elapsed = "%\"type\":\"work-elapsed\"%";
    connection
        .execute(
            "UPDATE conversations
             SET protocol = 'doubao_work', doubao_mode = NULL
             WHERE id IN (
                 SELECT DISTINCT conversation_id FROM messages
                 WHERE role = 'assistant' AND (parts LIKE ?1 OR parts LIKE ?2)
             )",
            params![operation, elapsed],
        )
        .map_err(|error| error.to_string())?;
    connection
        .execute(
            "UPDATE conversations
             SET protocol = CASE
                     WHEN (SELECT provider FROM provider_sessions WHERE conversation_id = conversations.id) = 'doubao'
                     THEN 'doubao' ELSE 'openai' END,
                 doubao_mode = CASE
                     WHEN (SELECT provider FROM provider_sessions WHERE conversation_id = conversations.id) = 'doubao'
                     THEN 'fast' ELSE NULL END
             WHERE protocol = 'doubao_work'
               AND NOT EXISTS (
                   SELECT 1 FROM messages
                   WHERE conversation_id = conversations.id AND role = 'assistant'
                     AND (parts LIKE ?1 OR parts LIKE ?2)
               )
               AND COALESCE(
                   (SELECT provider FROM provider_sessions WHERE conversation_id = conversations.id), ''
               ) <> 'doubao_work'",
            params![operation, elapsed],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn normalize_protocol(raw: Option<&str>) -> String {
    match raw.map(str::trim).unwrap_or("") {
        "doubao" => "doubao".to_string(),
        "doubao_work" => "doubao_work".to_string(),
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
        let next = normalize_protocol(Some(protocol));
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        let current = connection
            .query_row(
                "SELECT protocol FROM conversations WHERE id = ?1",
                [conversation_id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        if let Some(current) = current {
            if current != next && (current == "doubao_work" || next == "doubao_work") {
                return Err("豆包云电脑与其他模式互相隔离，请新建对话后再切换执行环境".into());
            }
        }
        connection
            .execute(
                "UPDATE conversations SET protocol = ?1, doubao_mode = ?2 WHERE id = ?3",
                params![
                    next,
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
        let alternatives = if entry.alternatives.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&entry.alternatives).unwrap_or_else(|_| "[]".into()))
        };
        self.connection
            .lock()
            .map_err(|error| error.to_string())?
            .execute(
                "INSERT INTO translate_history
                   (id, source_lang, target_lang, domain, input, image_count, output, phonetic, alternatives, notes, engine, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    entry.id,
                    entry.source_lang,
                    entry.target_lang,
                    entry.domain,
                    entry.input,
                    entry.image_count,
                    entry.output,
                    entry.phonetic,
                    alternatives,
                    entry.notes,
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
                        output, phonetic, alternatives, notes, engine, created_at
                 FROM translate_history
                 ORDER BY created_at DESC
                 LIMIT ?1",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![limit], |row| {
                let alternatives: Option<String> = row.get(8)?;
                Ok(TranslationEntry {
                    id: row.get(0)?,
                    source_lang: row.get(1)?,
                    target_lang: row.get(2)?,
                    domain: row.get(3)?,
                    input: row.get(4)?,
                    image_count: row.get(5)?,
                    output: row.get(6)?,
                    phonetic: row.get(7)?,
                    alternatives: alternatives
                        .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
                        .unwrap_or_default(),
                    notes: row.get(9)?,
                    engine: row.get(10)?,
                    created_at: row.get(11)?,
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

    pub fn memories(&self) -> Result<Vec<MemoryEntry>, String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare("SELECT id, content, kind, created_at, updated_at FROM memories ORDER BY created_at DESC")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok(MemoryEntry {
                    id: row.get(0)?,
                    content: row.get(1)?,
                    kind: row.get(2)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())
    }

    pub fn memory_count(&self) -> Result<i64, String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        connection
            .query_row("SELECT COUNT(*) FROM memories", [], |row| row.get(0))
            .map_err(|error| error.to_string())
    }

    pub fn insert_memory(&self, content: &str, kind: &str) -> Result<MemoryEntry, String> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = timestamp();
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        connection
            .execute(
                "INSERT INTO memories (id, content, kind, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
                params![id, content, kind, now],
            )
            .map_err(|error| error.to_string())?;
        Ok(MemoryEntry {
            id,
            content: content.to_string(),
            kind: kind.to_string(),
            created_at: now,
            updated_at: now,
        })
    }

    pub fn update_memory(&self, id: &str, content: &str) -> Result<MemoryEntry, String> {
        let now = timestamp();
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        let changed = connection
            .execute(
                "UPDATE memories SET content = ?1, updated_at = ?2 WHERE id = ?3",
                params![content, now, id],
            )
            .map_err(|error| error.to_string())?;
        if changed == 0 {
            return Err(format!("没有 id 为 {id} 的记忆"));
        }
        let mut statement = connection
            .prepare("SELECT id, content, kind, created_at, updated_at FROM memories WHERE id = ?1")
            .map_err(|error| error.to_string())?;
        statement
            .query_row([id], |row| {
                Ok(MemoryEntry {
                    id: row.get(0)?,
                    content: row.get(1)?,
                    kind: row.get(2)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            })
            .map_err(|error| error.to_string())
    }

    pub fn delete_memory(&self, id: &str) -> Result<(), String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        let changed = connection
            .execute("DELETE FROM memories WHERE id = ?1", [id])
            .map_err(|error| error.to_string())?;
        if changed == 0 {
            return Err(format!("没有 id 为 {id} 的记忆"));
        }
        Ok(())
    }

    pub fn clear_memories(&self) -> Result<(), String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        connection
            .execute("DELETE FROM memories", [])
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn recall_cursor(&self, conversation_id: &str) -> Result<i64, String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        let rowid: Option<i64> = connection
            .query_row(
                "SELECT last_summarized_rowid FROM chat_recall_state WHERE conversation_id = ?1",
                [conversation_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        Ok(rowid.unwrap_or(0))
    }

    pub fn set_recall_cursor(&self, conversation_id: &str, rowid: i64) -> Result<(), String> {
        self.connection
            .lock()
            .map_err(|error| error.to_string())?
            .execute(
                "INSERT INTO chat_recall_state (conversation_id, last_summarized_rowid, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(conversation_id) DO UPDATE SET
                     last_summarized_rowid = excluded.last_summarized_rowid,
                     updated_at = excluded.updated_at",
                params![conversation_id, rowid, timestamp()],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }


    pub fn recall_messages_after(
        &self,
        conversation_id: &str,
        after_rowid: i64,
    ) -> Result<Vec<RecallMessage>, String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT rowid, role, parts FROM messages
                 WHERE conversation_id = ?1 AND rowid > ?2
                 ORDER BY rowid",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![conversation_id, after_rowid], |row| {
                let parts: String = row.get(2)?;
                Ok(RecallMessage {
                    rowid: row.get(0)?,
                    role: row.get(1)?,
                    parts: serde_json::from_str(&parts).unwrap_or(serde_json::Value::Array(vec![])),
                })
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())
    }

    pub fn conversation_title(&self, conversation_id: &str) -> Result<Option<String>, String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        connection
            .query_row(
                "SELECT title FROM conversations WHERE id = ?1",
                [conversation_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())
    }

    pub fn insert_recall_pending(
        &self,
        conversation_id: &str,
        title: &str,
        content: &str,
    ) -> Result<i64, String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        connection
            .execute(
                "INSERT INTO chat_recall_pending (conversation_id, title, content, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![conversation_id, title, content, timestamp()],
            )
            .map_err(|error| error.to_string())?;
        Ok(connection.last_insert_rowid())
    }

    pub fn recall_pending_count(&self) -> Result<i64, String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        connection
            .query_row("SELECT COUNT(*) FROM chat_recall_pending", [], |row| row.get(0))
            .map_err(|error| error.to_string())
    }

    pub fn recall_pending(&self, limit: i64) -> Result<Vec<RecallPendingDoc>, String> {
        let connection = self.connection.lock().map_err(|error| error.to_string())?;
        let mut statement = connection
            .prepare(
                "SELECT id, conversation_id, title, content, attempts, last_error
                 FROM chat_recall_pending ORDER BY id LIMIT ?1",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map(params![limit], |row| {
                Ok(RecallPendingDoc {
                    id: row.get(0)?,
                    conversation_id: row.get(1)?,
                    title: row.get(2)?,
                    content: row.get(3)?,
                    attempts: row.get(4)?,
                    last_error: row.get(5)?,
                })
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())
    }

    pub fn delete_recall_pending(&self, id: i64) -> Result<(), String> {
        self.connection
            .lock()
            .map_err(|error| error.to_string())?
            .execute("DELETE FROM chat_recall_pending WHERE id = ?1", [id])
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn fail_recall_pending(&self, id: i64, error: &str) -> Result<(), String> {
        self.connection
            .lock()
            .map_err(|error| error.to_string())?
            .execute(
                "UPDATE chat_recall_pending SET attempts = attempts + 1, last_error = ?1 WHERE id = ?2",
                params![error, id],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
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

/// 编辑一条用户消息：把当前版本连同它之后的对话归档，再替换成新内容。
///
/// `messages` 表始终只放当前生效的一版，所以查询、上下文构建、历史加载
/// 全都不用改；旧版本只是搬进 `message_versions`，切换时换回来。
#[tauri::command]
pub fn edit_user_message(
    message_id: String,
    parts: serde_json::Value,
    state: tauri::State<Storage>,
) -> Result<i64, String> {
    if !parts.is_array() {
        return Err("无效的消息内容".into());
    }
    let serialized = serde_json::to_string(&parts).map_err(|error| error.to_string())?;
    let connection = state.connection.lock().map_err(|error| error.to_string())?;

    let (conversation_id, slot_id, version_index, created_at, role) = connection
        .query_row(
            "SELECT conversation_id, COALESCE(slot_id, id), version_index, created_at, role
             FROM messages WHERE id = ?1",
            [&message_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                ))
            },
        )
        .map_err(|error| format!("没有这条消息：{error}"))?;
    if role != "user" {
        return Err("只能编辑用户消息".into());
    }

    archive_current(&connection, &slot_id, &conversation_id, created_at)?;

    let next = version_index + 1;
    connection
        .execute(
            "UPDATE messages SET parts = ?1, version_index = ?2, slot_id = ?3 WHERE id = ?4",
            params![serialized, next, slot_id, message_id],
        )
        .map_err(|error| error.to_string())?;
    connection
        .execute(
            "DELETE FROM messages WHERE conversation_id = ?1 AND rowid > (SELECT rowid FROM messages WHERE id = ?2)",
            params![conversation_id, message_id],
        )
        .map_err(|error| error.to_string())?;
    let head: i64 = connection
        .query_row(
            "SELECT rowid FROM messages WHERE id = ?1",
            [&message_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    clamp_recall_cursor(&connection, &conversation_id, head)?;
    connection
        .execute(
            "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
            params![timestamp(), conversation_id],
        )
        .map_err(|error| error.to_string())?;
    Ok(next)
}

/// 把当前版本的用户消息内容和它之后的对话一起存进归档表。
///
/// 已经归档过同一版本就跳过——重复编辑同一版不该覆盖更早的快照。
fn clamp_recall_cursor(connection: &Connection, conversation_id: &str, rowid: i64) -> Result<(), String> {
    connection
        .execute(
            "UPDATE chat_recall_state SET last_summarized_rowid = ?1
             WHERE conversation_id = ?2 AND last_summarized_rowid > ?1",
            params![rowid, conversation_id],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn archive_current(
    connection: &Connection,
    slot_id: &str,
    conversation_id: &str,
    created_at: i64,
) -> Result<(), String> {
    // 第一版的消息 slot_id 还是 NULL，所以用 COALESCE 兜底。
    let row: Option<(String, i64)> = connection
        .query_row(
            "SELECT parts, version_index FROM messages
             WHERE COALESCE(slot_id, id) = ?1 AND role = 'user'
             ORDER BY version_index DESC LIMIT 1",
            [slot_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok();
    let Some((parts, version_index)) = row else {
        return Ok(());
    };

    let mut tail = Vec::new();
    let mut statement = connection
        .prepare(
            "SELECT role, parts, created_at FROM messages
             WHERE conversation_id = ?1
               AND rowid > (SELECT rowid FROM messages WHERE COALESCE(slot_id, id) = ?2 AND role = 'user')
             ORDER BY rowid",
        )
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map(params![conversation_id, slot_id], |row| {
            Ok(serde_json::json!({
                "role": row.get::<_, String>(0)?,
                "parts": serde_json::from_str::<serde_json::Value>(&row.get::<_, String>(1)?)
                    .unwrap_or(serde_json::Value::Array(vec![])),
                "createdAt": row.get::<_, i64>(2)?,
            }))
        })
        .map_err(|error| error.to_string())?;
    for item in rows {
        tail.push(item.map_err(|error| error.to_string())?);
    }

    connection
        .execute(
            "INSERT OR REPLACE INTO message_versions (slot_id, version_index, parts, tail, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                slot_id,
                version_index,
                parts,
                serde_json::to_string(&tail).map_err(|error| error.to_string())?,
                created_at
            ],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// 切换到这条消息的另一个版本。当前版本归档，目标版本连同它的回答换回来。
#[tauri::command]
pub fn switch_message_version(
    message_id: String,
    version_index: i64,
    state: tauri::State<Storage>,
) -> Result<(), String> {
    let connection = state.connection.lock().map_err(|error| error.to_string())?;
    let (conversation_id, slot_id, current, created_at): (String, String, i64, i64) = connection
        .query_row(
            "SELECT conversation_id, COALESCE(slot_id, id), version_index, created_at
             FROM messages WHERE id = ?1",
            [&message_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(|error| format!("没有这条消息：{error}"))?;
    if current == version_index {
        return Ok(());
    }

    archive_current(&connection, &slot_id, &conversation_id, created_at)?;

    let (parts, tail): (String, String) = connection
        .query_row(
            "SELECT parts, tail FROM message_versions WHERE slot_id = ?1 AND version_index = ?2",
            params![slot_id, version_index],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| format!("没有这个版本：{error}"))?;

    connection
        .execute(
            "DELETE FROM messages WHERE conversation_id = ?1 AND rowid >= (SELECT rowid FROM messages WHERE id = ?2)",
            params![conversation_id, message_id],
        )
        .map_err(|error| error.to_string())?;
    connection
        .execute(
            "INSERT INTO messages (id, conversation_id, role, parts, created_at, version_index, slot_id)
             VALUES (?1, ?2, 'user', ?3, ?4, ?5, ?6)",
            params![message_id, conversation_id, parts, created_at, version_index, slot_id],
        )
        .map_err(|error| error.to_string())?;

    connection
        .execute(
            "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
            params![timestamp(), conversation_id],
        )
        .map_err(|error| error.to_string())?;

    let tail: serde_json::Value = serde_json::from_str(&tail).unwrap_or(serde_json::Value::Array(vec![]));
    if let Some(items) = tail.as_array() {
        for item in items {
            let role = item.get("role").and_then(|value| value.as_str()).unwrap_or("assistant");
            let body = item.get("parts").cloned().unwrap_or(serde_json::Value::Array(vec![]));
            let at = item.get("createdAt").and_then(|value| value.as_i64()).unwrap_or(created_at);
            connection
                .execute(
                    "INSERT INTO messages (id, conversation_id, role, parts, created_at, version_index, slot_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        uuid::Uuid::new_v4().to_string(),
                        conversation_id,
                        role,
                        serde_json::to_string(&body).map_err(|error| error.to_string())?,
                        at,
                        version_index,
                        slot_id
                    ],
                )
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

/// 这条消息有几个版本、当前是第几版。
#[tauri::command]
pub fn get_message_versions(
    message_id: String,
    state: tauri::State<Storage>,
) -> Result<(i64, i64), String> {
    let connection = state.connection.lock().map_err(|error| error.to_string())?;
    let (slot_id, current): (String, i64) = connection
        .query_row(
            "SELECT COALESCE(slot_id, id), version_index FROM messages WHERE id = ?1",
            [&message_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| error.to_string())?;
    let archived: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM message_versions WHERE slot_id = ?1",
            [&slot_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    // 当前生效那版不一定归档过，总数取「归档数 + 1」和当前版本号里较大的。
    Ok((archived.max(current), current))
}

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
    if removed > 0 {
        if let Ok(head) = connection.query_row(
            "SELECT rowid FROM messages WHERE id = ?1",
            [&message_id],
            |row| row.get::<_, i64>(0),
        ) {
            clamp_recall_cursor(&connection, &conversation_id, head)?;
        }
    }
    Ok(removed)
}

#[tauri::command]
pub fn load_messages(
    conversation_id: String,
    state: tauri::State<Storage>,
) -> Result<Vec<StoredMessage>, String> {
    state.messages(&conversation_id)
}

/// 读一条消息的完整内容。编辑时用它拿回原有附件，避免只改文字把附件丢掉。
#[tauri::command]
pub fn load_message(
    message_id: String,
    state: tauri::State<Storage>,
) -> Result<serde_json::Value, String> {
    let connection = state.connection.lock().map_err(|error| error.to_string())?;
    let parts: String = connection
        .query_row(
            "SELECT parts FROM messages WHERE id = ?1",
            [&message_id],
            |row| row.get(0),
        )
        .map_err(|error| format!("没有这条消息：{error}"))?;
    serde_json::from_str(&parts).map_err(|error| error.to_string())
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
        assert_eq!(normalize_protocol(Some("doubao_work")), "doubao_work");
        assert_eq!(normalize_protocol(Some(" doubao_work ")), "doubao_work");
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

    #[test]
    fn recall_cursor_and_pending_roundtrip() {
        let dir = temp_dir("recall");
        let storage = Storage::open_at(&dir.join("history.db")).unwrap();
        let conversation = seed_conversation(&storage);
        let message = |text: &str| serde_json::json!([{"type":"text","text":text}]);
        storage
            .insert_message(conversation.clone(), "user".into(), message("第一条"))
            .unwrap();
        storage
            .insert_message(conversation.clone(), "assistant".into(), message("第二条"))
            .unwrap();
        storage
            .insert_message(conversation.clone(), "user".into(), message("第三条"))
            .unwrap();

        assert_eq!(storage.recall_cursor(&conversation).unwrap(), 0);
        let rows = storage.recall_messages_after(&conversation, 0).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].rowid < rows[1].rowid && rows[1].rowid < rows[2].rowid);

        storage.set_recall_cursor(&conversation, rows[1].rowid).unwrap();
        assert_eq!(storage.recall_cursor(&conversation).unwrap(), rows[1].rowid);
        let after = storage.recall_messages_after(&conversation, rows[1].rowid).unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].rowid, rows[2].rowid);

        assert_eq!(storage.conversation_title(&conversation).unwrap().as_deref(), Some("t"));
        assert_eq!(storage.recall_pending_count().unwrap(), 0);
        let first = storage
            .insert_recall_pending(&conversation, "会话记忆 · t", "摘要一")
            .unwrap();
        let second = storage
            .insert_recall_pending(&conversation, "会话记忆 · t", "摘要二")
            .unwrap();
        assert_eq!(storage.recall_pending_count().unwrap(), 2);
        storage.fail_recall_pending(first, "embedding service unavailable").unwrap();
        let pending = storage.recall_pending(10).unwrap();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].attempts, 1);
        assert_eq!(pending[0].last_error.as_deref(), Some("embedding service unavailable"));
        assert_eq!(pending[1].attempts, 0);
        storage.delete_recall_pending(first).unwrap();
        assert_eq!(storage.recall_pending_count().unwrap(), 1);
        let remaining = storage.recall_pending(10).unwrap();
        assert_eq!(remaining[0].id, second);
    }

    #[test]
    fn edit_clamps_recall_cursor_so_new_versions_are_summarized() {
        let dir = temp_dir("recall-edit");
        let storage = Storage::open_at(&dir.join("history.db")).unwrap();
        let conversation = seed_conversation(&storage);
        let text = |value: &str| serde_json::json!([{"type":"text","text":value}]);
        let first = storage
            .insert_message(conversation.clone(), "user".into(), text("第一条"))
            .unwrap();
        storage
            .insert_message(conversation.clone(), "assistant".into(), text("回答"))
            .unwrap();
        storage
            .insert_message(conversation.clone(), "user".into(), text("第三条"))
            .unwrap();
        let rows = storage.recall_messages_after(&conversation, 0).unwrap();
        let last_rowid = rows.last().unwrap().rowid;
        storage.set_recall_cursor(&conversation, last_rowid).unwrap();

        let connection = storage.connection.lock().unwrap();
        connection
            .execute(
                "UPDATE messages SET parts = ?1, version_index = 2 WHERE id = ?2",
                params![serde_json::to_string(&text("第一条改过")).unwrap(), first.id],
            )
            .unwrap();
        connection
            .execute(
                "DELETE FROM messages WHERE conversation_id = ?1 AND rowid > (SELECT rowid FROM messages WHERE id = ?2)",
                params![conversation, first.id],
            )
            .unwrap();
        let head: i64 = connection
            .query_row("SELECT rowid FROM messages WHERE id = ?1", [&first.id], |row| row.get(0))
            .unwrap();
        clamp_recall_cursor(&connection, &conversation, head).unwrap();
        drop(connection);

        assert_eq!(storage.recall_cursor(&conversation).unwrap(), head);
        assert_eq!(storage.recall_messages_after(&conversation, head).unwrap().len(), 0);
        storage
            .insert_message(conversation.clone(), "assistant".into(), text("新回答"))
            .unwrap();
        let after = storage.recall_messages_after(&conversation, head).unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(extract_of(&after[0].parts), "新回答");
    }

    fn extract_of(parts: &serde_json::Value) -> String {
        parts[0]["text"].as_str().unwrap_or("").to_string()
    }
}
