use laravel::model::model;
use laravel::time::Timestamp;

/// One audit row for a user action, mirroring h-dashboard's
/// `ActivityLog` (`activity_logs`): actor, action type, optional
/// subject, description, IP and user agent. Only the action is
/// stored — never a password, token or national code.
#[model]
pub struct ActivityLog {
    pub id: i64,
    /// The acting user. Nullable with ON DELETE SET NULL: the trail
    /// survives a deleted account, as in h-dashboard.
    pub user_id: Option<i64>,
    /// `type` in the database (h-dashboard's column name); `type` is
    /// a Rust keyword, so the field carries a different name.
    #[column("type")]
    pub activity_type: String,
    pub subject_type: Option<String>,
    pub subject_id: Option<i64>,
    pub description: String,
    pub old_values: Option<serde_json::Value>,
    pub new_values: Option<serde_json::Value>,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
