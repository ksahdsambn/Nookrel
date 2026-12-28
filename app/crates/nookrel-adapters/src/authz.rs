//! Unified authorization policy engine (PRD 3.2 role matrix, independent team project-creation
//! permission, explicit-deny-wins, and SQLite project/membership backing) (T021).

use crate::db::{DbError, DbPool};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashSet;
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum AuthzError {
    #[error("permission denied: {0}")]
    Denied(&'static str),
    #[error("project not found")]
    NotFound,
    #[error("database error: {0}")]
    Db(String),
}

impl From<DbError> for AuthzError {
    fn from(e: DbError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProjectRole {
    ProjectAdmin,
    Editor,
    Viewer,
    Agent,
}

impl ProjectRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ProjectAdmin => "project_admin",
            Self::Editor => "editor",
            Self::Viewer => "viewer",
            Self::Agent => "agent",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "project_admin" => Some(Self::ProjectAdmin),
            "editor" => Some(Self::Editor),
            "viewer" => Some(Self::Viewer),
            "agent" => Some(Self::Agent),
            _ => None,
        }
    }
}

/// All 8 PRD 3.2 matrix actions plus team-level `CreateProject`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    CreateProject,
    ViewProject,
    EditContent,
    ExportDownload,
    DeleteOrRestore,
    EditSharedLayout,
    ManageMembers,
    ArchiveDeleteProject,
    ConfigureGlobalSecretsBackup,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CreateProject => "create_project",
            Self::ViewProject => "view_project",
            Self::EditContent => "edit_content",
            Self::ExportDownload => "export_download",
            Self::DeleteOrRestore => "delete_or_restore",
            Self::EditSharedLayout => "edit_shared_layout",
            Self::ManageMembers => "manage_members",
            Self::ArchiveDeleteProject => "archive_delete_project",
            Self::ConfigureGlobalSecretsBackup => "configure_global_secrets_backup",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PolicyFlags {
    pub allow_export: bool,
    pub allow_delete_own: bool,
    pub is_own_content: bool,
    pub allow_shared_layout: bool,
    pub agent_granted_actions: HashSet<Action>,
}

#[derive(Debug, Clone)]
pub struct SubjectContext {
    pub subject_uid: String,
    pub is_active: bool,
    pub is_agent: bool,
    pub is_root_admin: bool,
    pub can_create_project: bool,
    pub project_role: Option<ProjectRole>,
    pub explicit_denies: HashSet<Action>,
    pub flags: PolicyFlags,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthzDecision {
    Allow,
    Deny(&'static str),
}

/// Evaluate PRD 3.2 authorization rules with strict explicit-deny-wins semantics.
pub fn evaluate_policy(subject: &SubjectContext, action: Action) -> AuthzDecision {
    if !subject.is_active {
        return AuthzDecision::Deny("account_inactive");
    }
    if subject.explicit_denies.contains(&action) {
        return AuthzDecision::Deny("explicit_deny");
    }

    // Hard invariant: Agents can NEVER be root_admin, archive/delete projects, or configure global secrets/backups.
    let effective_root_admin = subject.is_root_admin && !subject.is_agent;

    match action {
        Action::ConfigureGlobalSecretsBackup => {
            if effective_root_admin {
                AuthzDecision::Allow
            } else {
                AuthzDecision::Deny("root_admin_required")
            }
        }
        Action::CreateProject => {
            // Independent team-level permission; Agents can NEVER create projects, and
            // merely having ProjectAdmin/Editor on another project does NOT grant it!
            if !subject.is_agent && (effective_root_admin || subject.can_create_project) {
                AuthzDecision::Allow
            } else {
                AuthzDecision::Deny("team_create_project_required")
            }
        }
        _ => {
            // Hard invariant: an Agent's effective role is ALWAYS capped at ProjectRole::Agent
            // even if a caller mis-populates project_role or is_root_admin.
            let effective_role = if subject.is_agent {
                subject.project_role.map(|_| ProjectRole::Agent)
            } else if effective_root_admin {
                Some(ProjectRole::ProjectAdmin)
            } else {
                subject.project_role
            };

            let Some(role) = effective_role else {
                return AuthzDecision::Deny("not_project_member");
            };

            match (role, action) {
                // Row 1: View project & ordinary resources
                (
                    ProjectRole::ProjectAdmin | ProjectRole::Editor | ProjectRole::Viewer,
                    Action::ViewProject,
                ) => AuthzDecision::Allow,
                (ProjectRole::Agent, Action::ViewProject) => {
                    if subject
                        .flags
                        .agent_granted_actions
                        .contains(&Action::ViewProject)
                    {
                        AuthzDecision::Allow
                    } else {
                        AuthzDecision::Deny("agent_not_granted")
                    }
                }

                // Row 2: Create, edit, comment, upload
                (ProjectRole::ProjectAdmin | ProjectRole::Editor, Action::EditContent) => {
                    AuthzDecision::Allow
                }
                (ProjectRole::Viewer, Action::EditContent) => {
                    AuthzDecision::Deny("viewer_readonly")
                }
                (ProjectRole::Agent, Action::EditContent) => {
                    if subject
                        .flags
                        .agent_granted_actions
                        .contains(&Action::EditContent)
                    {
                        AuthzDecision::Allow
                    } else {
                        AuthzDecision::Deny("agent_not_granted")
                    }
                }

                // Row 3: Export & download
                (ProjectRole::ProjectAdmin, Action::ExportDownload) => AuthzDecision::Allow,
                (ProjectRole::Editor | ProjectRole::Viewer, Action::ExportDownload) => {
                    if subject.flags.allow_export {
                        AuthzDecision::Allow
                    } else {
                        AuthzDecision::Deny("project_export_policy_denied")
                    }
                }
                (ProjectRole::Agent, Action::ExportDownload) => {
                    if subject
                        .flags
                        .agent_granted_actions
                        .contains(&Action::ExportDownload)
                    {
                        AuthzDecision::Allow
                    } else {
                        AuthzDecision::Deny("agent_export_disabled_by_default")
                    }
                }

                // Row 4: Delete content & restore version
                (ProjectRole::ProjectAdmin, Action::DeleteOrRestore) => AuthzDecision::Allow,
                (ProjectRole::Editor, Action::DeleteOrRestore) => {
                    if subject.flags.allow_delete_own && subject.flags.is_own_content {
                        AuthzDecision::Allow
                    } else {
                        AuthzDecision::Deny("editor_delete_policy_denied")
                    }
                }
                (ProjectRole::Viewer, Action::DeleteOrRestore) => {
                    AuthzDecision::Deny("viewer_cannot_delete")
                }
                (ProjectRole::Agent, Action::DeleteOrRestore) => {
                    if subject
                        .flags
                        .agent_granted_actions
                        .contains(&Action::DeleteOrRestore)
                    {
                        AuthzDecision::Allow
                    } else {
                        AuthzDecision::Deny("agent_delete_disabled_by_default")
                    }
                }

                // Row 5: Edit shared homepage & shared views
                (ProjectRole::ProjectAdmin, Action::EditSharedLayout) => AuthzDecision::Allow,
                (ProjectRole::Editor, Action::EditSharedLayout) => {
                    if subject.flags.allow_shared_layout {
                        AuthzDecision::Allow
                    } else {
                        AuthzDecision::Deny("editor_shared_layout_not_granted")
                    }
                }
                (ProjectRole::Viewer, Action::EditSharedLayout) => {
                    AuthzDecision::Deny("viewer_cannot_edit_layout")
                }
                (ProjectRole::Agent, Action::EditSharedLayout) => {
                    if subject
                        .flags
                        .agent_granted_actions
                        .contains(&Action::EditSharedLayout)
                    {
                        AuthzDecision::Allow
                    } else {
                        AuthzDecision::Deny("agent_layout_disabled_by_default")
                    }
                }

                // Row 6: Manage project members & project grants
                (ProjectRole::ProjectAdmin, Action::ManageMembers) => AuthzDecision::Allow,
                (ProjectRole::Editor | ProjectRole::Viewer, Action::ManageMembers) => {
                    AuthzDecision::Deny("project_admin_required")
                }
                (ProjectRole::Agent, Action::ManageMembers) => {
                    if subject
                        .flags
                        .agent_granted_actions
                        .contains(&Action::ManageMembers)
                    {
                        AuthzDecision::Allow
                    } else {
                        AuthzDecision::Deny("agent_member_mgmt_disabled_by_default")
                    }
                }

                // Row 7: Archive or delete project (NEVER allowed for Editor, Viewer, or Agent)
                (ProjectRole::ProjectAdmin, Action::ArchiveDeleteProject) => {
                    if subject.is_agent {
                        AuthzDecision::Deny("agent_cannot_archive_or_delete_project")
                    } else {
                        AuthzDecision::Allow
                    }
                }
                (_, Action::ArchiveDeleteProject) => AuthzDecision::Deny("project_admin_required"),

                // Handled above
                (_, Action::CreateProject | Action::ConfigureGlobalSecretsBackup) => {
                    AuthzDecision::Deny("unreachable")
                }
            }
        }
    }
}

fn random_hex(bytes_len: usize) -> Result<String, AuthzError> {
    let mut buf = vec![0u8; bytes_len];
    getrandom::fill(&mut buf).map_err(|e| AuthzError::Db(format!("CSPRNG failed: {e}")))?;
    let mut out = String::with_capacity(bytes_len * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRecord {
    pub id: i64,
    pub project_uid: String,
    pub name: String,
    pub visibility: String,
}

#[derive(Clone)]
pub struct ProjectAuthzService {
    pool: Arc<DbPool>,
}

impl ProjectAuthzService {
    pub fn new(pool: Arc<DbPool>) -> Self {
        Self { pool }
    }

    /// Grant or revoke team-level project creation permission for a human user.
    pub async fn set_team_create_project(
        &self,
        user_id: i64,
        can_create: bool,
    ) -> Result<(), AuthzError> {
        self.pool
            .write(move |conn| {
                conn.execute(
                    "UPDATE team_memberships SET can_create_project = ?1 WHERE user_id = ?2",
                    params![i64::from(can_create), user_id],
                )?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Create a new private project; enforces team-level `CreateProject` permission and makes
    /// the human creator `project_admin`.
    pub async fn create_project(
        &self,
        creator_user_id: i64,
        name: &str,
        now_ms: i64,
    ) -> Result<ProjectRecord, AuthzError> {
        let subj = self.load_human_context(creator_user_id, None).await?;
        if let AuthzDecision::Deny(reason) = evaluate_policy(&subj, Action::CreateProject) {
            return Err(AuthzError::Denied(reason));
        }

        let project_uid = format!("prj-{}", random_hex(12)?);
        let p_uid = project_uid.clone();
        let p_name = name.trim().to_owned();
        let creator_uid = subj.subject_uid.clone();
        let id = self
            .pool
            .write(move |conn| {
                let tx = conn.unchecked_transaction()?;
                tx.execute(
                    "INSERT INTO projects (project_uid, name, visibility, status, created_by_user_id, created_at_ms)
                     VALUES (?1, ?2, 'private', 'active', ?3, ?4)",
                    params![p_uid, p_name, creator_user_id, now_ms],
                )?;
                let pid = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO project_memberships (project_id, subject_uid, subject_kind, role)
                     VALUES (?1, ?2, 'human', 'project_admin')",
                    params![pid, creator_uid],
                )?;
                tx.commit()?;
                Ok(pid)
            })
            .await?;

        Ok(ProjectRecord {
            id,
            project_uid,
            name: name.trim().to_owned(),
            visibility: "private".to_owned(),
        })
    }

    /// Assign a role and optional explicit denies to a subject on a project.
    pub async fn set_project_member(
        &self,
        project_id: i64,
        subject_uid: &str,
        subject_kind: &str,
        role: ProjectRole,
        explicit_deny_actions: &[Action],
    ) -> Result<(), AuthzError> {
        if subject_kind == "agent" && role != ProjectRole::Agent {
            return Err(AuthzError::Denied("agent_role_ceiling"));
        }
        let suid = subject_uid.to_owned();
        let skind = subject_kind.to_owned();
        let rstr = role.as_str().to_owned();
        let deny_csv = explicit_deny_actions
            .iter()
            .map(|a| a.as_str())
            .collect::<Vec<_>>()
            .join(",");
        self.pool
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO project_memberships (project_id, subject_uid, subject_kind, role, explicit_deny_actions)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(project_id, subject_uid) DO UPDATE SET
                        role = excluded.role,
                        explicit_deny_actions = excluded.explicit_deny_actions",
                    params![project_id, suid, skind, rstr, deny_csv],
                )?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    /// Load a human user's full authorization context from SQLite for optional `project_id`.
    pub async fn load_human_context(
        &self,
        user_id: i64,
        project_id: Option<i64>,
    ) -> Result<SubjectContext, AuthzError> {
        let user_row: Option<(String, String, String, String, i64)> = self
            .pool
            .read(move |conn| {
                conn.query_row(
                    "SELECT u.user_uid, u.status, u.account_kind, tm.role, tm.can_create_project
                     FROM users u
                     JOIN team_memberships tm ON tm.user_id = u.id
                     WHERE u.id = ?1",
                    [user_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()
                .map_err(DbError::from)
            })
            .await?;

        let Some((user_uid, status, account_kind, team_role, can_create)) = user_row else {
            return Err(AuthzError::Denied("unknown_user"));
        };

        let mut project_role = None;
        let mut explicit_denies = HashSet::new();
        let mut flags = PolicyFlags::default();

        if let Some(pid) = project_id {
            struct MemberRow {
                role: String,
                deny_csv: String,
                granted_csv: String,
                allow_export: i64,
                allow_delete_own: i64,
                allow_shared_layout: i64,
            }
            let suid_fallback = user_uid.clone();
            let mrow: Option<MemberRow> = self
                .pool
                .read(move |conn| {
                    let effective_suid =
                        match resolve_effective_membership_subject_by_user_id(conn, user_id)? {
                            Some((uid, _)) => uid,
                            None => suid_fallback,
                        };
                    conn.query_row(
                        "SELECT pm.role, pm.explicit_deny_actions, pm.granted_actions,
                                pm.allow_export, pm.allow_delete_own, pm.allow_shared_layout
                         FROM project_memberships pm
                         JOIN projects p ON p.id = pm.project_id
                         WHERE pm.project_id = ?1 AND pm.subject_uid = ?2 AND p.status = 'active'",
                        params![pid, effective_suid],
                        |r| {
                            Ok(MemberRow {
                                role: r.get(0)?,
                                deny_csv: r.get(1)?,
                                granted_csv: r.get(2)?,
                                allow_export: r.get(3)?,
                                allow_delete_own: r.get(4)?,
                                allow_shared_layout: r.get(5)?,
                            })
                        },
                    )
                    .optional()
                    .map_err(DbError::from)
                })
                .await?;
            if let Some(m) = mrow {
                project_role = ProjectRole::parse(&m.role);
                flags.allow_export = m.allow_export != 0;
                flags.allow_delete_own = m.allow_delete_own != 0;
                flags.allow_shared_layout = m.allow_shared_layout != 0;
                for tok in m.deny_csv.split(',').filter(|s| !s.is_empty()) {
                    if let Some(act) = parse_action(tok.trim()) {
                        explicit_denies.insert(act);
                    }
                }
                populate_agent_granted_actions(
                    &m.role,
                    &m.granted_csv,
                    &mut flags.agent_granted_actions,
                );
            }
        }

        Ok(SubjectContext {
            subject_uid: user_uid,
            is_active: status == "active",
            is_agent: account_kind == "agent",
            is_root_admin: team_role == "root_admin",
            can_create_project: can_create != 0,
            project_role,
            explicit_denies,
            flags,
        })
    }
}

/// Resolve the canonical `project_memberships.subject_uid` and `is_agent` flag
/// for an actor UID.
///
/// - Human `users.user_uid` -> `(actor_uid, false)`.
/// - Browser Agent backing `users.user_uid` (`account_kind = 'agent'`) ->
///   maps via `agents.web_user_id = users.id` to `(agents.agent_uid, true)`
///   (falling back to `(actor_uid, true)` if no `agents` row exists).
/// - Already-resolved `agents.agent_uid` (not in `users`) ->
///   `(actor_uid, true)` if found in `agents`, else `(actor_uid, false)`.
///
/// Preserves `ActiveSession.user_uid` (`"agtusr-..."`) untouched so all
/// `users.account_kind` governance/self-approval guards stay intact.
pub fn resolve_effective_membership_subject(
    conn: &Connection,
    actor_uid: &str,
) -> Result<(String, bool), rusqlite::Error> {
    let user_row: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, account_kind FROM users WHERE user_uid = ?1 LIMIT 1",
            params![actor_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((user_id, account_kind)) = user_row {
        if account_kind == "agent" {
            let agent_uid: Option<String> = conn
                .query_row(
                    "SELECT agent_uid FROM agents WHERE web_user_id = ?1 LIMIT 1",
                    params![user_id],
                    |r| r.get(0),
                )
                .optional()?;
            return Ok((agent_uid.unwrap_or_else(|| actor_uid.to_owned()), true));
        }
        return Ok((actor_uid.to_owned(), false));
    }
    let is_direct_agent: bool = conn
        .query_row(
            "SELECT 1 FROM agents WHERE agent_uid = ?1 LIMIT 1",
            params![actor_uid],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    Ok((actor_uid.to_owned(), is_direct_agent))
}

/// Resolve the canonical `project_memberships.subject_uid` and `is_agent` flag
/// from `users.id`. Returns `Ok(None)` if `user_id` does not exist in `users`.
pub fn resolve_effective_membership_subject_by_user_id(
    conn: &Connection,
    user_id: i64,
) -> Result<Option<(String, bool)>, rusqlite::Error> {
    let user_row: Option<(String, String)> = conn
        .query_row(
            "SELECT user_uid, account_kind FROM users WHERE id = ?1 LIMIT 1",
            params![user_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((user_uid, account_kind)) = user_row else {
        return Ok(None);
    };
    if account_kind == "agent" {
        let agent_uid: Option<String> = conn
            .query_row(
                "SELECT agent_uid FROM agents WHERE web_user_id = ?1 LIMIT 1",
                params![user_id],
                |r| r.get(0),
            )
            .optional()?;
        return Ok(Some((agent_uid.unwrap_or(user_uid), true)));
    }
    Ok(Some((user_uid, false)))
}

fn split_action_tokens(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    inner
        .split(',')
        .map(|s| {
            s.trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_ascii_lowercase()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

fn is_agent_read_grant_token(tok: &str) -> bool {
    matches!(
        tok,
        "view_project"
            | "read"
            | "read_only"
            | "*"
            | "tasks"
            | "docs"
            | "table_schema"
            | "table_records"
            | "tables"
            | "workbooks"
            | "file_upload"
            | "file_download"
            | "files"
            | "delete"
            | "member_manage"
            | "execution"
    )
}

/// Whether an `agent` row in `project_memberships` permits viewing/searching the project.
/// Explicit `view_project` (or `*`) deny ALWAYS wins. Aligns `agents/wizard`
/// (`role = viewer|editor`, granular categories) and `projects/members` (`"read"`)
/// with legacy `"view_project"` grants while still denying ungranted `role = 'agent'` rows.
pub fn agent_membership_allows_project_view(
    role: &str,
    explicit_deny_actions: &str,
    granted_actions: &str,
) -> bool {
    let denies = split_action_tokens(explicit_deny_actions);
    if denies.iter().any(|d| d == "view_project" || d == "*") {
        return false;
    }
    if matches!(role.trim(), "viewer" | "editor") {
        return true;
    }
    split_action_tokens(granted_actions)
        .iter()
        .any(|tok| is_agent_read_grant_token(tok))
}

fn populate_agent_granted_actions(role: &str, granted_csv: &str, out: &mut HashSet<Action>) {
    if matches!(role.trim(), "viewer" | "editor") {
        out.insert(Action::ViewProject);
    }
    for tok in split_action_tokens(granted_csv) {
        if let Some(act) = parse_action(&tok) {
            out.insert(act);
        } else if is_agent_read_grant_token(&tok) {
            out.insert(Action::ViewProject);
            if tok == "member_manage" {
                out.insert(Action::ManageMembers);
            }
        }
    }
}

fn parse_action(s: &str) -> Option<Action> {
    match s {
        "create_project" => Some(Action::CreateProject),
        "view_project" => Some(Action::ViewProject),
        "edit_content" => Some(Action::EditContent),
        "export_download" => Some(Action::ExportDownload),
        "delete_or_restore" => Some(Action::DeleteOrRestore),
        "edit_shared_layout" => Some(Action::EditSharedLayout),
        "manage_members" => Some(Action::ManageMembers),
        "archive_delete_project" => Some(Action::ArchiveDeleteProject),
        "configure_global_secrets_backup" => Some(Action::ConfigureGlobalSecretsBackup),
        _ => None,
    }
}

/// Canonical SQLite check verifying whether `user_uid` is an active human `root_admin`.
/// Enforces `u.status = 'active' AND u.account_kind = 'human' AND tm.role = 'root_admin'`.
pub fn is_active_human_root_admin_conn(
    conn: &Connection,
    user_uid: &str,
) -> Result<bool, rusqlite::Error> {
    let clean = user_uid.trim();
    if clean.is_empty() {
        return Ok(false);
    }
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1
             FROM users u
             JOIN team_memberships tm ON tm.user_id = u.id
             WHERE u.user_uid = ?1
               AND u.status = 'active'
               AND u.account_kind = 'human'
               AND tm.role = 'root_admin'
             LIMIT 1",
            params![clean],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

/// Async canonical `DbPool` check verifying whether `user_uid` is an active human `root_admin`.
pub async fn is_active_human_root_admin(pool: &DbPool, user_uid: &str) -> Result<bool, DbError> {
    let uid = user_uid.trim().to_owned();
    if uid.is_empty() {
        return Ok(false);
    }
    pool.read(move |conn| is_active_human_root_admin_conn(conn, &uid).map_err(DbError::from))
        .await
}

/// Resolve `(effective_subject_uid, is_agent, effective_project_role)` for `actor_uid` on `project_id`.
///
/// - Active human `root_admin` ALWAYS receives `Some("project_admin")` on any project
///   (even if not explicitly listed in `project_memberships` or listed with a lower role).
/// - All other subjects resolve through `resolve_effective_membership_subject` and `project_memberships`.
pub fn resolve_effective_project_role(
    conn: &Connection,
    project_id: i64,
    actor_uid: &str,
) -> Result<(String, bool, Option<String>), rusqlite::Error> {
    let (effective_uid, is_agent) = resolve_effective_membership_subject(conn, actor_uid)?;
    if !is_agent && is_active_human_root_admin_conn(conn, actor_uid)? {
        return Ok((effective_uid, false, Some("project_admin".to_owned())));
    }
    let role: Option<String> = conn
        .query_row(
            "SELECT role FROM project_memberships WHERE project_id = ?1 AND subject_uid = ?2",
            params![project_id, effective_uid],
            |r| r.get(0),
        )
        .optional()?;
    Ok((effective_uid, is_agent, role))
}
