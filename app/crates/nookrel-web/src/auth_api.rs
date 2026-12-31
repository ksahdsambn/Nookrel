//! HTTP authentication, onboarding, password/identifier management, session management,
//! and host-local restricted owner recovery routes (T030).

use crate::{PeerAddr, WebState, resolve_effective_proto, with_private_headers};
use axum::extract::{ConnectInfo, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::account_recovery::{
    AccountRecoveryService, AdminUpdateSmtpInput, RecoveryError, SmtpConfig,
};
use nookrel_adapters::activity::ActivityService;
use nookrel_adapters::agent_dispatch::AgentDispatchService;
use nookrel_adapters::agent_management::AgentManagementService;
use nookrel_adapters::ai_approvals::AiApprovalService;
use nookrel_adapters::ai_autofill::AiAutofillService;
use nookrel_adapters::ai_change_plans::AiChangePlanService;
use nookrel_adapters::ai_context::AiContextService;
use nookrel_adapters::ai_documents::AiDocumentService;
use nookrel_adapters::ai_embeddings::AiEmbeddingService;
use nookrel_adapters::ai_execution::AiExecutionService;
use nookrel_adapters::ai_file_analysis::AiFileAnalysisService;
use nookrel_adapters::ai_insights::AiInsightsService;
use nookrel_adapters::ai_models::{AiModelService, ephemeral_master_keyring};
use nookrel_adapters::ai_policy::AiPolicyService;
use nookrel_adapters::ai_project_planning::AiProjectPlanningService;
use nookrel_adapters::ai_runtime::AiRuntimeService;
use nookrel_adapters::ai_sessions::AiSessionService;
use nookrel_adapters::ai_table_blueprints::AiTableBlueprintService;
use nookrel_adapters::ai_table_ops::AiTableOpsService;
use nookrel_adapters::ai_tools::AiToolService;
use nookrel_adapters::ai_workbooks::AiWorkbookService;
use nookrel_adapters::auth::{AuthError, AuthService, LoginRateLimiter, RateLimitConfig};
use nookrel_adapters::authz::is_active_human_root_admin;
use nookrel_adapters::automations::AutomationService;
use nookrel_adapters::backup_service::{
    BackupService, ephemeral_backup_keyring, load_backup_keyring_from_file,
};
use nookrel_adapters::bootstrap::{BootstrapError, BootstrapService, InitRequest};
use nookrel_adapters::comments::CommentService;
use nookrel_adapters::config::{Environment, ResourceBudget};
use nookrel_adapters::credentials::{CredentialService, MasterKeyRing};
use nookrel_adapters::db::DbPool;
use nookrel_adapters::doc_org::DocOrgService;
use nookrel_adapters::doc_pdf::TypesetCoordinator;
use nookrel_adapters::doc_table_refs::DocTableRefService;
use nookrel_adapters::documents::DocumentService;
use nookrel_adapters::edit_lock::EditLockService;
use nookrel_adapters::external_ops::ExternalOpsService;
use nookrel_adapters::file_center::FileCenterService;
use nookrel_adapters::file_security::FileBudget;
use nookrel_adapters::file_store::FileStore;
use nookrel_adapters::file_uploads::FileUploadService;
use nookrel_adapters::governance::{GovernanceError, GovernanceService};
use nookrel_adapters::identity::{BoundedArgon2Hasher, IdentityError};
use nookrel_adapters::limits::{GovernorConfig, LiveStorageConfig, ResourceGovernor};
use nookrel_adapters::mcp_server::McpServerService;
use nookrel_adapters::mine::MineService;
use nookrel_adapters::notifications::NotificationService;
use nookrel_adapters::oauth_service::OAuthService;
use nookrel_adapters::object_gc::ObjectGcService;
use nookrel_adapters::observability::OpsStatusService;
use nookrel_adapters::offboarding::OffboardingService;
use nookrel_adapters::onboarding::{OnboardingError, OnboardingService};
use nookrel_adapters::progress::ProgressService;
use nookrel_adapters::project_export::ProjectExportService;
use nookrel_adapters::projects::ProjectService;
use nookrel_adapters::restore_service::RestoreService;
use nookrel_adapters::session::{
    ActiveSession, COOKIE_NAME_DEV, COOKIE_NAME_SECURE, SessionError, SessionService,
    UserProfileSummary, build_clear_session_cookie, verify_write_origin_and_csrf,
};
use nookrel_adapters::table_formula::FormulaService;
use nookrel_adapters::table_relations::RelationService;
use nookrel_adapters::table_views::TableViewsService;
use nookrel_adapters::tables::TableService;
use nookrel_adapters::tasks::TaskService;
use nookrel_adapters::volume_migration::VolumeMigrationService;
use nookrel_adapters::webhooks::WebhookService;
use nookrel_contracts::Locale;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use time::OffsetDateTime;

const DEFAULT_SESSION_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
const DEFAULT_REAUTH_MAX_AGE_MS: i64 = 10 * 60 * 1_000;
const DEFAULT_INVITE_TTL_MS: i64 = 24 * 60 * 60 * 1_000;
const ACTION_MAIL_WINDOW_MS: i64 = 10 * 60 * 1_000;
const ACTION_MAIL_MAX_PER_IP: usize = 8;
const ACTION_MAIL_MAX_PER_TARGET: usize = 3;

#[derive(Default)]
struct ActionMailBuckets {
    by_ip: HashMap<String, VecDeque<i64>>,
    by_target: HashMap<String, VecDeque<i64>>,
}

#[derive(Clone, Default)]
pub struct ActionMailRateLimiter {
    inner: Arc<Mutex<ActionMailBuckets>>,
}

impl ActionMailRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    fn check_and_record_map(
        map: &mut HashMap<String, VecDeque<i64>>,
        key: &str,
        max_hits: usize,
        now_ms: i64,
    ) -> Result<(), i64> {
        if map.len() >= 4096 {
            map.retain(|_, q| {
                q.back()
                    .is_some_and(|&ts| now_ms.saturating_sub(ts) <= ACTION_MAIL_WINDOW_MS)
            });
        }
        let q = map.entry(key.to_owned()).or_default();
        while let Some(&front) = q.front() {
            if now_ms.saturating_sub(front) > ACTION_MAIL_WINDOW_MS {
                q.pop_front();
            } else {
                break;
            }
        }
        if q.len() >= max_hits {
            let oldest = q.front().copied().unwrap_or(now_ms);
            let retry = (ACTION_MAIL_WINDOW_MS - now_ms.saturating_sub(oldest)).max(1_000);
            return Err(retry);
        }
        q.push_back(now_ms);
        Ok(())
    }

    pub fn check_ip(&self, ip_key: &str, now_ms: i64) -> Result<(), i64> {
        let mut guard = self.inner.lock().expect("mail limiter lock");
        Self::check_and_record_map(&mut guard.by_ip, ip_key, ACTION_MAIL_MAX_PER_IP, now_ms)
    }

    pub fn check_target(&self, target_key: &str, now_ms: i64) -> Result<(), i64> {
        let mut guard = self.inner.lock().expect("mail limiter lock");
        Self::check_and_record_map(
            &mut guard.by_target,
            target_key,
            ACTION_MAIL_MAX_PER_TARGET,
            now_ms,
        )
    }
}

/// Shared application service runtime wired into Axum `WebState`.
#[derive(Clone)]
pub struct AppServices {
    pub pool: Arc<DbPool>,
    pub hasher: BoundedArgon2Hasher,
    pub bootstrap: BootstrapService,
    pub auth: AuthService,
    pub sessions: SessionService,
    pub onboarding: OnboardingService,
    pub projects: ProjectService,
    pub tasks: TaskService,
    pub comments: CommentService,
    pub notifications: NotificationService,
    pub progress: ProgressService,
    pub activity: ActivityService,
    pub mine: MineService,
    pub offboarding: OffboardingService,
    pub file_store: FileStore,
    pub file_uploads: FileUploadService,
    pub file_center: FileCenterService,
    pub documents: DocumentService,
    pub doc_org: DocOrgService,
    pub doc_table_refs: DocTableRefService,
    pub typeset: TypesetCoordinator,
    pub tables: TableService,
    pub table_formula: Arc<FormulaService>,
    pub table_relations: Arc<RelationService>,
    pub table_views: Arc<TableViewsService>,
    pub workbooks: nookrel_adapters::workbooks::WorkbookService,
    pub workbook_jobs: nookrel_adapters::workbook_jobs::WorkbookJobService,
    pub data_exchange: nookrel_adapters::data_exchange::DataExchangeService,
    pub search_index: nookrel_adapters::search_index::SearchIndexService,
    pub project_templates: nookrel_adapters::project_templates::ProjectTemplateService,
    pub credentials: CredentialService,
    pub governor: ResourceGovernor,
    pub ai_models: AiModelService,
    pub ai_runtime: AiRuntimeService,
    pub ai_context: AiContextService,
    pub ai_embeddings: AiEmbeddingService,
    pub ai_sessions: AiSessionService,
    pub ai_file_analysis: AiFileAnalysisService,
    pub ai_tools: AiToolService,
    pub ai_change_plans: AiChangePlanService,
    pub ai_approvals: AiApprovalService,
    pub ai_policy: AiPolicyService,
    pub ai_execution: AiExecutionService,
    pub ai_project_planning: AiProjectPlanningService,
    pub ai_documents: AiDocumentService,
    pub ai_table_blueprints: AiTableBlueprintService,
    pub ai_table_ops: AiTableOpsService,
    pub ai_autofill: AiAutofillService,
    pub ai_workbooks: AiWorkbookService,
    pub ai_insights: AiInsightsService,
    pub external_ops: ExternalOpsService,
    pub agent_management: AgentManagementService,
    pub agent_dispatch: AgentDispatchService,
    pub webhooks: WebhookService,
    pub automations: AutomationService,
    pub project_export: ProjectExportService,
    pub backups: BackupService,
    pub restore: RestoreService,
    pub object_gc: ObjectGcService,
    pub volume_migration: VolumeMigrationService,
    pub ops_status: OpsStatusService,
    pub mcp_server: McpServerService,
    pub oauth: OAuthService,
    pub edit_lock: EditLockService,
    pub recovery: AccountRecoveryService,
    pub governance: GovernanceService,
    pub smtp: Option<SmtpConfig>,
    pub secure_cookies: bool,
    pub direct_tls: bool,
    pub external_origin: Option<String>,
    pub session_ttl_ms: i64,
    pub reauth_max_age_ms: i64,
    pub active_http_requests: Arc<AtomicUsize>,
    pub last_activity_ms: Arc<AtomicI64>,
    pub mail_rate_limiter: ActionMailRateLimiter,
}

fn env_storage_quota_bytes() -> Option<u64> {
    std::env::var("NOOKREL_STORAGE_QUOTA_BYTES")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
}

impl AppServices {
    pub async fn new(
        pool: Arc<DbPool>,
        state_dir: impl AsRef<Path>,
        owner_init_token: Option<&str>,
        secure_cookies: bool,
        external_origin: Option<String>,
        smtp: Option<SmtpConfig>,
    ) -> Result<Self, String> {
        let master_keyring = ephemeral_master_keyring()?;
        Self::new_with_master_key(
            pool,
            state_dir,
            owner_init_token,
            secure_cookies,
            external_origin,
            smtp,
            master_keyring,
        )
        .await
    }

    pub async fn new_with_master_key(
        pool: Arc<DbPool>,
        state_dir: impl AsRef<Path>,
        owner_init_token: Option<&str>,
        secure_cookies: bool,
        external_origin: Option<String>,
        smtp: Option<SmtpConfig>,
        master_keyring: MasterKeyRing,
    ) -> Result<Self, String> {
        Self::new_with_budget(
            pool,
            state_dir,
            owner_init_token,
            secure_cookies,
            external_origin,
            smtp,
            master_keyring,
            ResourceBudget::single_core_default(),
            env_storage_quota_bytes(),
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn new_with_budget(
        pool: Arc<DbPool>,
        state_dir: impl AsRef<Path>,
        owner_init_token: Option<&str>,
        secure_cookies: bool,
        external_origin: Option<String>,
        smtp: Option<SmtpConfig>,
        master_keyring: MasterKeyRing,
        budget: ResourceBudget,
        storage_quota_bytes: Option<u64>,
        backup_dir_override: Option<PathBuf>,
    ) -> Result<Self, String> {
        Self::new_with_budget_and_keys(
            pool,
            state_dir,
            owner_init_token,
            secure_cookies,
            external_origin,
            smtp,
            master_keyring,
            budget,
            storage_quota_bytes,
            backup_dir_override,
            None,
            None,
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn new_with_budget_and_keys(
        pool: Arc<DbPool>,
        state_dir: impl AsRef<Path>,
        owner_init_token: Option<&str>,
        secure_cookies: bool,
        external_origin: Option<String>,
        smtp: Option<SmtpConfig>,
        master_keyring: MasterKeyRing,
        budget: ResourceBudget,
        storage_quota_bytes: Option<u64>,
        backup_dir_override: Option<PathBuf>,
        backup_key_file_override: Option<PathBuf>,
        runtime_env_override: Option<Environment>,
        direct_tls: bool,
    ) -> Result<Self, String> {
        let hasher = BoundedArgon2Hasher::new(budget.password_hash_concurrency.max(1), 32);
        let bootstrap = BootstrapService::new(pool.clone(), hasher.clone(), owner_init_token);
        let limiter = LoginRateLimiter::new(RateLimitConfig::default());
        let auth = AuthService::new(pool.clone(), hasher.clone(), limiter)
            .await
            .map_err(|e| e.to_string())?;
        let sessions = SessionService::new(pool.clone(), secure_cookies);
        let onboarding = OnboardingService::new(pool.clone(), hasher.clone());
        let projects = ProjectService::new(pool.clone());
        let tasks = TaskService::new(pool.clone());
        let comments = CommentService::new(pool.clone());
        let notifications = NotificationService::new(pool.clone());
        let progress = ProgressService::new(pool.clone());
        let activity = ActivityService::new(pool.clone());
        let mine = MineService::new(pool.clone());
        let offboarding = OffboardingService::new(pool.clone());
        let governor = ResourceGovernor::new(GovernorConfig::from_resource_budget(
            &budget,
            storage_quota_bytes,
        ));
        let file_store = FileStore::new(pool.clone(), &state_dir);
        let file_budget = FileBudget {
            max_file_bytes: budget.max_upload_bytes,
            ..FileBudget::default()
        };
        let file_uploads = FileUploadService::new(pool.clone(), file_store.clone(), file_budget)
            .with_governor(governor.clone());
        let file_center = FileCenterService::new(pool.clone());
        let documents = DocumentService::new(pool.clone());
        let doc_org = DocOrgService::new(pool.clone(), documents.clone());
        let doc_table_refs = DocTableRefService::new(pool.clone());
        let typeset = TypesetCoordinator::new().with_governor(governor.clone());
        let tables = TableService::new(pool.clone());
        let table_formula = Arc::new(FormulaService::new(pool.clone()));
        let table_relations = Arc::new(RelationService::new(pool.clone()));
        let table_views = Arc::new(TableViewsService::new(pool.clone()));
        let workbooks = nookrel_adapters::workbooks::WorkbookService::new(pool.clone());
        let edit_lock = EditLockService::new(pool.clone());
        let workbook_jobs = nookrel_adapters::workbook_jobs::WorkbookJobService::new(
            pool.clone(),
            edit_lock.clone(),
            state_dir.as_ref().join("wb-artifacts"),
        )
        .with_governor(governor.clone());
        workbook_jobs.spawn_worker();
        let data_exchange = nookrel_adapters::data_exchange::DataExchangeService::new(pool.clone())
            .with_governor(governor.clone());
        let search_index =
            nookrel_adapters::search_index::SearchIndexService::new(pool.clone(), &state_dir);
        let project_templates =
            nookrel_adapters::project_templates::ProjectTemplateService::new(pool.clone());
        let credentials = CredentialService::new(pool.clone());
        let ai_keyring = Arc::new(master_keyring);
        let ai_models = AiModelService::new(
            pool.clone(),
            credentials.clone(),
            ai_keyring.clone(),
            governor.clone(),
        );
        let ai_runtime = AiRuntimeService::new(pool.clone(), ai_models.clone(), governor.clone());
        let ai_context = AiContextService::new(pool.clone());
        let ai_embeddings = AiEmbeddingService::new(
            pool.clone(),
            ai_models.clone(),
            ai_context.clone(),
            search_index.clone(),
        );
        let ai_sessions = AiSessionService::new(
            pool.clone(),
            ai_models.clone(),
            ai_runtime.clone(),
            ai_context.clone(),
        );
        let ai_file_analysis = AiFileAnalysisService::new(
            pool.clone(),
            file_store.clone(),
            ai_models.clone(),
            ai_context.clone(),
        );
        let ai_tools = AiToolService::new(pool.clone(), ai_context.clone());
        let ai_change_plans = AiChangePlanService::new(pool.clone());
        let ai_approvals =
            AiApprovalService::new(pool.clone(), notifications.clone(), edit_lock.clone());
        let ai_policy = AiPolicyService::new(pool.clone());
        let ai_execution = AiExecutionService::new(
            pool.clone(),
            ai_approvals.clone(),
            ai_policy.clone(),
            edit_lock.clone(),
            notifications.clone(),
            activity.clone(),
        );
        let ai_project_planning =
            AiProjectPlanningService::new(pool.clone(), ai_change_plans.clone(), activity.clone());
        let ai_documents = AiDocumentService::new(pool.clone(), ai_change_plans.clone());
        let ai_table_blueprints =
            AiTableBlueprintService::new(pool.clone(), ai_change_plans.clone());
        let ai_table_ops = AiTableOpsService::new(pool.clone(), ai_change_plans.clone());
        let ai_autofill = AiAutofillService::new(pool.clone()).with_ai_runtime(ai_runtime.clone());
        let ai_workbooks = AiWorkbookService::with_jobs(
            pool.clone(),
            ai_change_plans.clone(),
            edit_lock.clone(),
            workbook_jobs.clone(),
        );
        let ai_insights = AiInsightsService::new(
            pool.clone(),
            ai_change_plans.clone(),
            ProgressService::new(pool.clone()),
            workbooks.clone(),
            activity.clone(),
        );
        let agent_management = AgentManagementService::new(pool.clone(), credentials.clone());
        let agent_dispatch = AgentDispatchService::new(pool.clone());
        let webhooks = WebhookService::new(pool.clone(), credentials.clone(), ai_keyring.clone());
        let automations = AutomationService::new(pool.clone()).with_webhooks(webhooks.clone());
        let external_ops = ExternalOpsService::new(pool.clone(), credentials.clone())
            .with_file_store(file_store.clone())
            .with_ai_runtime(ai_runtime.clone())
            .with_notifications(notifications.clone())
            .with_webhooks(webhooks.clone())
            .with_automations(automations.clone());
        let project_export =
            ProjectExportService::new(pool.clone(), file_store.clone(), state_dir.as_ref());
        let mcp_server = McpServerService::new(pool.clone(), external_ops.clone());
        {
            let mcp_for_revoke = mcp_server.clone();
            credentials.register_revoke_listener(move |ag_uid| {
                let _ = mcp_for_revoke.purge_agent_sessions(ag_uid);
            });
        }
        let oauth = OAuthService::new(pool.clone());
        let default_mail_base_url = external_origin
            .clone()
            .or_else(|| smtp.as_ref().map(|c| c.base_url.clone()))
            .unwrap_or_else(|| {
                if direct_tls || secure_cookies {
                    "https://127.0.0.1:8080".to_owned()
                } else {
                    "http://127.0.0.1:8080".to_owned()
                }
            });
        let recovery = AccountRecoveryService::new(
            pool.clone(),
            hasher.clone(),
            sessions.clone(),
            smtp.clone(),
        )
        .with_encrypted_settings(credentials.clone(), ai_keyring, default_mail_base_url);
        let _ = recovery.ensure_smtp_settings_table().await;
        let governance = GovernanceService::new(
            pool.clone(),
            hasher.clone(),
            sessions.clone(),
            state_dir.as_ref(),
        );
        let backup_dir_env = backup_dir_override.or_else(|| {
            std::env::var("NOOKREL_BACKUP_DIR")
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        });
        let replication_dir_env = std::env::var("NOOKREL_BACKUP_REPLICATION_DIR")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let offline_dir_env = std::env::var("NOOKREL_BACKUP_OFFLINE_DIR")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let effective_backup_dir = backup_dir_env
            .clone()
            .unwrap_or_else(|| state_dir.as_ref().join("backups"));
        let data_root = pool
            .path()
            .parent()
            .unwrap_or_else(|| state_dir.as_ref())
            .to_path_buf();
        if let Some(quota) = storage_quota_bytes {
            governor.configure_live_storage(LiveStorageConfig {
                data_dir: data_root.clone(),
                state_dir: state_dir.as_ref().to_path_buf(),
                backup_dir: Some(effective_backup_dir.clone()),
                quota_bytes: Some(quota),
                refresh_interval: Duration::from_millis(500),
            });
        }
        let resolved_backup_key_path = backup_key_file_override.or_else(|| {
            std::env::var("NOOKREL_BACKUP_KEY_FILE")
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        });
        let effective_env = match runtime_env_override {
            Some(e) => Some(e),
            None => match std::env::var("NOOKREL_ENV")
                .ok()
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
            {
                Some(raw) => Some(Environment::parse(&raw).map_err(|e| e.to_string())?),
                None => None,
            },
        };
        let backup_keyring = match resolved_backup_key_path {
            Some(key_file) => {
                if let Some(mk_raw) = std::env::var("NOOKREL_MASTER_KEY_FILE")
                    .ok()
                    .map(|v| v.trim().to_owned())
                    .filter(|v| !v.is_empty())
                {
                    let mk_path = Path::new(&mk_raw);
                    if key_file == mk_path
                        || (std::fs::canonicalize(&key_file).ok().is_some()
                            && std::fs::canonicalize(&key_file).ok()
                                == std::fs::canonicalize(mk_path).ok())
                    {
                        return Err(
                            "NOOKREL_BACKUP_KEY_FILE must be distinct from NOOKREL_MASTER_KEY_FILE"
                                .to_owned(),
                        );
                    }
                }
                load_backup_keyring_from_file(&key_file, &data_root, &effective_backup_dir)
                    .map_err(|e| format!("failed to load NOOKREL_BACKUP_KEY_FILE: {e}"))?
            }
            None => {
                if matches!(
                    effective_env,
                    Some(Environment::Production | Environment::Staging)
                ) {
                    return Err(
                        "NOOKREL_BACKUP_KEY_FILE is required in production and staging; refusing ephemeral backup key fallback"
                            .to_owned(),
                    );
                }
                ephemeral_backup_keyring().map_err(|e| e.to_string())?
            }
        };
        let backups = BackupService::new(
            pool.clone(),
            file_store.clone(),
            governance.clone(),
            backup_keyring,
            state_dir.as_ref(),
        )
        .with_default_dirs(backup_dir_env.clone(), replication_dir_env, offline_dir_env)
        .with_governor(governor.clone());
        let restore = RestoreService::new(
            pool.clone(),
            backups.clone(),
            file_store.clone(),
            governance.clone(),
            sessions.clone(),
            hasher.clone(),
            search_index.clone(),
            state_dir.as_ref(),
        );
        let object_gc = ObjectGcService::new(
            pool.clone(),
            file_store.clone(),
            state_dir.as_ref(),
            backup_dir_env.clone(),
        );
        let volume_migration =
            VolumeMigrationService::new(pool.clone(), governance.clone(), restore.clone());
        let ops_status = OpsStatusService::new(
            pool.clone(),
            file_store.clone(),
            state_dir.as_ref(),
            backup_dir_env,
        )
        .with_governor(governor.clone())
        .with_storage_quota_bytes(storage_quota_bytes);
        let active_http_requests = Arc::new(AtomicUsize::new(0));
        let last_activity_ms = Arc::new(AtomicI64::new(now_ms()));
        Ok(Self {
            pool,
            hasher,
            bootstrap,
            auth,
            sessions,
            onboarding,
            projects,
            tasks,
            comments,
            notifications,
            progress,
            activity,
            mine,
            offboarding,
            file_store,
            file_uploads,
            file_center,
            documents,
            doc_org,
            doc_table_refs,
            typeset,
            tables,
            table_formula,
            table_relations,
            table_views,
            workbooks,
            workbook_jobs,
            data_exchange,
            search_index,
            project_templates,
            credentials,
            governor,
            ai_models,
            ai_runtime,
            ai_context,
            ai_embeddings,
            ai_sessions,
            ai_file_analysis,
            ai_tools,
            ai_change_plans,
            ai_approvals,
            ai_policy,
            ai_execution,
            ai_project_planning,
            ai_documents,
            ai_table_blueprints,
            ai_table_ops,
            ai_autofill,
            ai_workbooks,
            ai_insights,
            external_ops,
            agent_management,
            agent_dispatch,
            webhooks,
            automations,
            project_export,
            backups,
            restore,
            object_gc,
            volume_migration,
            ops_status,
            mcp_server,
            oauth,
            edit_lock,
            recovery,
            governance,
            smtp,
            secure_cookies,
            direct_tls,
            external_origin,
            session_ttl_ms: DEFAULT_SESSION_TTL_MS,
            reauth_max_age_ms: DEFAULT_REAUTH_MAX_AGE_MS,
            active_http_requests,
            last_activity_ms,
            mail_rate_limiter: ActionMailRateLimiter::new(),
        })
    }

    pub fn with_direct_tls(mut self, enabled: bool) -> Self {
        self.direct_tls = enabled;
        self
    }

    pub fn active_http_request_count(&self) -> usize {
        self.active_http_requests.load(Ordering::Acquire)
    }

    pub fn last_activity_timestamp_ms(&self) -> i64 {
        self.last_activity_ms.load(Ordering::Acquire)
    }

    pub fn is_idle(&self) -> bool {
        self.active_http_request_count() == 0
            && self.notifications.active_sse_count() == 0
            && self.governor.active_heavy_jobs() == 0
    }

    pub fn with_external_rate_limit(
        mut self,
        cfg: nookrel_adapters::external_ops::RateLimitConfig,
    ) -> Self {
        self.external_ops = self.external_ops.with_rate_limit(cfg);
        self.mcp_server = McpServerService::new(self.pool.clone(), self.external_ops.clone());
        let mcp_for_revoke = self.mcp_server.clone();
        self.credentials.register_revoke_listener(move |ag_uid| {
            let _ = mcp_for_revoke.purge_agent_sessions(ag_uid);
        });
        self
    }

    pub fn with_backups(mut self, backups: BackupService) -> Self {
        self.backups = backups;
        self
    }
}

pub(crate) fn now_ms() -> i64 {
    (OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000) as i64
}

pub(crate) fn request_id(headers: &HeaderMap) -> String {
    headers
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("req-{}", now_ms()))
}

fn peer_ip(extensions: &Extensions) -> Option<IpAddr> {
    extensions
        .get::<ConnectInfo<PeerAddr>>()
        .map(|ConnectInfo(PeerAddr(addr))| addr.ip())
        .or_else(|| {
            extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|ConnectInfo(addr)| addr.ip())
        })
}

/// Resolve client IP honoring `X-Forwarded-For` / `X-Real-IP` ONLY when `peer_ip` is in `trusted_proxies`.
pub fn resolve_client_ip(
    headers: &HeaderMap,
    peer_ip: Option<IpAddr>,
    trusted_proxies: &[IpAddr],
) -> String {
    let trusted = peer_ip.is_some_and(|ip| trusted_proxies.contains(&ip));
    if trusted {
        if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            let parsed_chain: Vec<IpAddr> = xff
                .split(',')
                .filter_map(|s| s.trim().parse::<IpAddr>().ok())
                .collect();
            if let Some(untrusted_client) = parsed_chain
                .iter()
                .rev()
                .find(|ip| !trusted_proxies.contains(ip))
            {
                return untrusted_client.to_string();
            }
            if let Some(first) = parsed_chain.first() {
                return first.to_string();
            }
        }
        if let Some(real_ip) = headers
            .get("x-real-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<IpAddr>().ok())
        {
            return real_ip.to_string();
        }
    }
    peer_ip
        .map(|i| i.to_string())
        .unwrap_or_else(|| "127.0.0.1".to_owned())
}

pub(crate) fn effective_allowed_origin(
    state: &WebState,
    svc: &AppServices,
    headers: &HeaderMap,
    extensions: &Extensions,
) -> String {
    if let Some(ref ext) = svc.external_origin
        && !ext.trim().is_empty()
    {
        return ext.trim().trim_end_matches('/').to_owned();
    }
    let proto = resolve_effective_proto(
        headers,
        peer_ip(extensions),
        &state.trusted_proxies,
        svc.direct_tls,
    );
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("127.0.0.1:8080");
    format!("{proto}://{host}")
}

fn extract_raw_session_token(jar: &CookieJar, secure_cookies: bool) -> Option<String> {
    let name = if secure_cookies {
        COOKIE_NAME_SECURE
    } else {
        COOKIE_NAME_DEV
    };
    jar.get(name).map(|c| c.value().to_owned())
}

pub(crate) fn extract_raw_session_token_from_headers(
    headers: &HeaderMap,
    secure_cookies: bool,
) -> Option<String> {
    let target = if secure_cookies {
        COOKIE_NAME_SECURE
    } else {
        COOKIE_NAME_DEV
    };
    for hv in headers.get_all(header::COOKIE) {
        let Ok(raw) = hv.to_str() else {
            continue;
        };
        for part in raw.split(';') {
            let trimmed = part.trim();
            if let Some((k, v)) = trimmed.split_once('=')
                && k.trim() == target
            {
                let val = v.trim();
                if !val.is_empty() {
                    return Some(val.to_owned());
                }
            }
        }
    }
    None
}

#[derive(Debug, Serialize)]
struct ApiErrBody {
    code: &'static str,
    message_id: &'static str,
    message: String,
    request_id: String,
}

pub(crate) fn api_err(
    status: StatusCode,
    code: &'static str,
    message_id: &'static str,
    message: impl Into<String>,
    rid: String,
) -> Response {
    with_private_headers(
        (
            status,
            Json(ApiErrBody {
                code,
                message_id,
                message: message.into(),
                request_id: rid,
            }),
        )
            .into_response(),
    )
}

pub(crate) fn require_services(state: &WebState, rid: &str) -> Result<Arc<AppServices>, Response> {
    state.services.clone().ok_or_else(|| {
        api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_UNAVAILABLE",
            "system.status.not_ready",
            "application services not initialized",
            rid.to_owned(),
        )
    })
}

fn map_identity_err(e: &IdentityError, rid: String) -> Response {
    match e {
        IdentityError::DuplicateUsername => api_err(
            StatusCode::CONFLICT,
            "DUPLICATE_USERNAME",
            "auth.error.duplicate_username",
            e.to_string(),
            rid,
        ),
        IdentityError::DuplicateEmail => api_err(
            StatusCode::CONFLICT,
            "DUPLICATE_EMAIL",
            "auth.error.duplicate_email",
            e.to_string(),
            rid,
        ),
        IdentityError::EmailFormattedUsername => api_err(
            StatusCode::BAD_REQUEST,
            "USERNAME_EMAIL_FORM",
            "auth.error.username_email_form",
            e.to_string(),
            rid,
        ),
        IdentityError::InvalidPassword(_) => api_err(
            StatusCode::BAD_REQUEST,
            "WEAK_PASSWORD",
            "auth.error.weak_password",
            e.to_string(),
            rid,
        ),
        _ => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            e.to_string(),
            rid,
        ),
    }
}

fn map_session_err(e: &SessionError, rid: String) -> Response {
    match e {
        SessionError::Auth(AuthError::InvalidCredentials) => api_err(
            StatusCode::UNAUTHORIZED,
            "INVALID_CREDENTIALS",
            "auth.error.invalid_credentials",
            "invalid credentials",
            rid,
        ),
        SessionError::Auth(AuthError::RateLimited { retry_after_ms }) => api_err(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "auth.error.rate_limited",
            format!("retry_after_ms={retry_after_ms}"),
            rid,
        ),
        SessionError::Auth(AuthError::ServiceBusy) => api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "SERVICE_BUSY",
            "auth.error.service_busy",
            "authentication service busy",
            rid,
        ),
        SessionError::InvalidSession | SessionError::ExpiredSession => api_err(
            StatusCode::UNAUTHORIZED,
            "UNAUTHENTICATED",
            "auth.error.unauthenticated",
            e.to_string(),
            rid,
        ),
        SessionError::CrossSiteOriginRejected | SessionError::InvalidCsrfToken => api_err(
            StatusCode::FORBIDDEN,
            "CSRF_REJECTED",
            "auth.error.csrf_rejected",
            e.to_string(),
            rid,
        ),
        SessionError::ReauthRequired => api_err(
            StatusCode::FORBIDDEN,
            "REAUTH_REQUIRED",
            "auth.error.reauth_required",
            e.to_string(),
            rid,
        ),
        SessionError::PasswordChangeRequired => api_err(
            StatusCode::FORBIDDEN,
            "PASSWORD_CHANGE_REQUIRED",
            "auth.error.password_change_required",
            e.to_string(),
            rid,
        ),
        _ => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Serialize)]
pub struct SessionUserDto {
    pub user_uid: String,
    pub username: String,
    pub username_norm: String,
    pub email: Option<String>,
    pub email_verified: bool,
    pub locale: String,
    pub account_kind: String,
    pub team_role: String,
    pub can_create_project: bool,
    pub must_change_password: bool,
    pub status: String,
}

impl From<UserProfileSummary> for SessionUserDto {
    fn from(u: UserProfileSummary) -> Self {
        Self {
            user_uid: u.user_uid,
            username: u.username_raw,
            username_norm: u.username_norm,
            email: u.email_raw,
            email_verified: u.email_verified,
            locale: if u.locale.is_empty() {
                Locale::DEFAULT.as_tag().to_owned()
            } else {
                u.locale
            },
            account_kind: u.account_kind,
            team_role: u.team_role,
            can_create_project: u.can_create_project,
            must_change_password: u.must_change_password,
            status: u.status,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn require_active_session(
    state: &WebState,
    svc: &AppServices,
    jar: &CookieJar,
    headers: &HeaderMap,
    extensions: &Extensions,
    require_csrf: bool,
    allow_pwd_change_pending: bool,
    rid: &str,
) -> Result<(ActiveSession, String, bool), Response> {
    let Some(raw_token) = extract_raw_session_token(jar, svc.secure_cookies) else {
        return Err(api_err(
            StatusCode::UNAUTHORIZED,
            "UNAUTHENTICATED",
            "auth.error.unauthenticated",
            "missing session cookie",
            rid.to_owned(),
        ));
    };
    let (session, must_change) = svc
        .sessions
        .validate_session_with_flags(&raw_token, now_ms())
        .await
        .map_err(|e| map_session_err(&e, rid.to_owned()))?;
    if must_change && !allow_pwd_change_pending {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "PASSWORD_CHANGE_REQUIRED",
            "auth.error.password_change_required",
            "password change required",
            rid.to_owned(),
        ));
    }
    if require_csrf {
        let allowed = effective_allowed_origin(state, svc, headers, extensions);
        let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
        let csrf = headers.get("x-csrf-token").and_then(|v| v.to_str().ok());
        verify_write_origin_and_csrf(&session, &allowed, origin, csrf)
            .map_err(|e| map_session_err(&e, rid.to_owned()))?;
    }
    Ok((session, raw_token, must_change))
}

#[derive(Debug, Serialize)]
struct AuthStatusResponse {
    initialized: bool,
    mail_enabled: bool,
    default_locale: &'static str,
    public_registration_enabled: bool,
    authenticated: bool,
    csrf_token: Option<String>,
    session_uid: Option<String>,
    user: Option<SessionUserDto>,
}

async fn auth_status(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let initialized = match svc.bootstrap.is_initialized().await {
        Ok(v) => v,
        Err(e) => {
            return api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL_ERROR",
                "system.error.internal",
                e.to_string(),
                rid,
            );
        }
    };
    let mut authenticated = false;
    let mut csrf_token = None;
    let mut session_uid = None;
    let mut user = None;

    if initialized
        && let Some(raw_token) = extract_raw_session_token(&jar, svc.secure_cookies)
        && let Ok((sess, _must_change)) = svc
            .sessions
            .validate_session_with_flags(&raw_token, now_ms())
            .await
        && let Ok(Some(profile)) = svc.sessions.get_user_profile_summary(sess.user_id).await
    {
        authenticated = true;
        csrf_token = Some(sess.csrf_token);
        session_uid = Some(sess.session_uid);
        user = Some(SessionUserDto::from(profile));
    }

    let mail_enabled = svc.recovery.is_mail_enabled().await;
    with_private_headers(
        (
            StatusCode::OK,
            Json(AuthStatusResponse {
                initialized,
                mail_enabled,
                default_locale: Locale::DEFAULT.as_tag(),
                public_registration_enabled: svc.onboarding.public_registration_enabled(),
                authenticated,
                csrf_token,
                session_uid,
                user,
            }),
        )
            .into_response(),
    )
}

#[derive(Debug, Deserialize)]
struct SetupBody {
    init_token: String,
    team_name: String,
    admin_username: String,
    admin_email: Option<String>,
    admin_password: String,
    visitor_locale: Option<String>,
}

#[derive(Debug, Serialize)]
struct SetupResponse {
    team_uid: String,
    team_name: String,
    admin_user_uid: String,
    admin_username: String,
    recovery_credential_once: String,
    saved_locale: String,
}

async fn auth_setup(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(body): Json<SetupBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let res = svc
        .bootstrap
        .initialize(InitRequest {
            request_id: rid.clone(),
            init_token: body.init_token,
            team_name: body.team_name,
            admin_username: body.admin_username,
            admin_email: body.admin_email.filter(|s| !s.trim().is_empty()),
            admin_password: body.admin_password,
            visitor_locale: body.visitor_locale,
        })
        .await;
    match res {
        Ok(out) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(SetupResponse {
                    team_uid: out.team_uid,
                    team_name: out.team_name,
                    admin_user_uid: out.admin_user.user_uid,
                    admin_username: out.admin_user.username_norm,
                    recovery_credential_once: out.recovery_credential_once,
                    saved_locale: out.saved_locale,
                }),
            )
                .into_response(),
        ),
        Err(BootstrapError::AlreadyInitialized) => api_err(
            StatusCode::CONFLICT,
            "ALREADY_INITIALIZED",
            "auth.setup.already_initialized",
            "instance already initialized",
            rid,
        ),
        Err(BootstrapError::InvalidInitToken | BootstrapError::InitTokenNotConfigured) => api_err(
            StatusCode::FORBIDDEN,
            "INVALID_INIT_TOKEN",
            "auth.setup.invalid_token",
            "invalid owner initialization token",
            rid,
        ),
        Err(BootstrapError::InvalidTeamName) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_TEAM_NAME",
            "auth.setup.invalid_team_name",
            "invalid team name",
            rid,
        ),
        Err(BootstrapError::Identity(ie)) => map_identity_err(&ie, rid),
        Err(BootstrapError::Db(msg)) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            msg,
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct LoginBody {
    identifier: String,
    password: String,
    visitor_locale: Option<String>,
    device_label: Option<String>,
}

#[derive(Debug, Serialize)]
struct LoginResponse {
    session_uid: String,
    csrf_token: String,
    effective_locale: String,
    user: SessionUserDto,
}

async fn auth_login(
    State(state): State<WebState>,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let ip = resolve_client_ip(&headers, peer_ip(&extensions), &state.trusted_proxies);
    let device = body
        .device_label
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            headers
                .get(header::USER_AGENT)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.chars().take(64).collect())
        })
        .unwrap_or_else(|| "web-browser".to_owned());

    let issued = match svc
        .sessions
        .login_create_session(
            &svc.auth,
            &rid,
            &body.identifier,
            &body.password,
            &device,
            &ip,
            body.visitor_locale.as_deref(),
            now_ms(),
            svc.session_ttl_ms,
        )
        .await
    {
        Ok(i) => i,
        Err(e) => return map_session_err(&e, rid),
    };

    let profile = match svc
        .sessions
        .get_user_profile_summary(issued.principal.user_id)
        .await
    {
        Ok(Some(p)) => p,
        _ => {
            return api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL_ERROR",
                "system.error.internal",
                "profile load failed",
                rid,
            );
        }
    };

    let mut resp = with_private_headers(
        (
            StatusCode::OK,
            Json(LoginResponse {
                session_uid: issued.session_uid,
                csrf_token: issued.csrf_token,
                effective_locale: issued.effective_locale,
                user: SessionUserDto::from(profile),
            }),
        )
            .into_response(),
    );
    if let Ok(hv) = HeaderValue::from_str(&issued.set_cookie_header) {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}

async fn auth_logout(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (_sess, raw_token, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, true, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    if let Err(e) = svc.sessions.logout_single(&raw_token, now_ms()).await {
        return map_session_err(&e, rid);
    }
    let mut resp = with_private_headers(
        (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
    );
    if let Ok(hv) = HeaderValue::from_str(&build_clear_session_cookie(svc.secure_cookies)) {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}

async fn auth_logout_all(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, true, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    let revoked = match svc
        .sessions
        .logout_all_devices(sess.user_id, now_ms())
        .await
    {
        Ok(n) => n,
        Err(e) => return map_session_err(&e, rid),
    };
    let mut resp = with_private_headers(
        (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "revoked": revoked })),
        )
            .into_response(),
    );
    if let Ok(hv) = HeaderValue::from_str(&build_clear_session_cookie(svc.secure_cookies)) {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}

#[derive(Debug, Serialize)]
struct SessionDeviceDto {
    session_uid: String,
    device_label: String,
    source_ip: String,
    created_at_ms: i64,
    expires_at_ms: i64,
    is_current: bool,
}

async fn auth_list_sessions(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
        &state,
        &svc,
        &jar,
        &headers,
        &extensions,
        false,
        false,
        &rid,
    )
    .await
    {
        Ok(v) => v,
        Err(r) => return r,
    };
    let devices = match svc
        .sessions
        .list_active_devices(sess.user_id, now_ms())
        .await
    {
        Ok(d) => d,
        Err(e) => return map_session_err(&e, rid),
    };
    let items: Vec<SessionDeviceDto> = devices
        .into_iter()
        .map(|d| SessionDeviceDto {
            is_current: d.session_uid == sess.session_uid,
            session_uid: d.session_uid,
            device_label: d.device_label,
            source_ip: d.source_ip,
            created_at_ms: d.created_at_ms,
            expires_at_ms: d.expires_at_ms,
        })
        .collect();
    with_private_headers(
        (
            StatusCode::OK,
            Json(serde_json::json!({ "sessions": items })),
        )
            .into_response(),
    )
}

#[derive(Debug, Deserialize)]
struct RevokeSessionBody {
    session_uid: String,
}

async fn auth_revoke_session(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<RevokeSessionBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    match svc
        .sessions
        .revoke_device_session(sess.user_id, &body.session_uid, now_ms())
        .await
    {
        Ok(revoked) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "revoked": revoked })),
            )
                .into_response(),
        ),
        Err(e) => map_session_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct UpdateLocaleBody {
    locale: String,
}

async fn auth_update_locale(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpdateLocaleBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, true, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    match svc
        .sessions
        .update_user_locale(sess.user_id, &body.locale)
        .await
    {
        Ok(locale) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "locale": locale })),
            )
                .into_response(),
        ),
        Err(e) => map_session_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct ReauthBody {
    password: String,
}

async fn auth_reauth(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<ReauthBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    let ip = resolve_client_ip(&headers, peer_ip(&extensions), &state.trusted_proxies);
    match svc
        .sessions
        .reauthenticate(&svc.auth, &sess, &rid, &body.password, &ip, now_ms())
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_session_err(&e, rid),
    }
}

async fn auth_public_register(State(state): State<WebState>, headers: HeaderMap) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc.onboarding.public_register(&rid).await {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(OnboardingError::PublicRegistrationDisabled) => api_err(
            StatusCode::FORBIDDEN,
            "PUBLIC_REGISTRATION_DISABLED",
            "auth.error.public_registration_disabled",
            "public registration is disabled",
            rid,
        ),
        Err(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct AdminCreateUserBody {
    username: String,
    email: Option<String>,
    password: String,
    team_role: Option<String>,
    can_create_project: Option<bool>,
    locale: Option<String>,
}

async fn admin_create_user(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AdminCreateUserBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    let role = body
        .team_role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("member");
    if role != "member" && role != "root_admin" {
        return api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            "invalid team_role: must be 'root_admin' or 'member'",
            rid,
        );
    }
    let effective_can_create = role == "root_admin" || body.can_create_project.unwrap_or(false);
    match svc
        .onboarding
        .admin_create_user_with_options(
            sess.user_id,
            &rid,
            &body.username,
            body.email.as_deref().filter(|s| !s.trim().is_empty()),
            &body.password,
            role,
            body.can_create_project,
            body.locale.as_deref(),
        )
        .await
    {
        Ok(u) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(serde_json::json!({
                    "user_uid": u.user_uid,
                    "username": u.username_norm,
                    "email": u.email_norm,
                    "team_role": role,
                    "can_create_project": effective_can_create,
                })),
            )
                .into_response(),
        ),
        Err(OnboardingError::Forbidden) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "administrator privilege required",
            rid,
        ),
        Err(OnboardingError::InvalidRole) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            "invalid team_role: must be 'root_admin' or 'member'",
            rid,
        ),
        Err(OnboardingError::Identity(ie)) => map_identity_err(&ie, rid),
        Err(e) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            e.to_string(),
            rid,
        ),
    }
}

async fn admin_list_users(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
        &state,
        &svc,
        &jar,
        &headers,
        &extensions,
        false,
        false,
        &rid,
    )
    .await
    {
        Ok(v) => v,
        Err(r) => return r,
    };
    if !is_active_human_root_admin(&svc.pool, &sess.user_uid)
        .await
        .unwrap_or(false)
    {
        return api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "administrator privilege required",
            rid,
        );
    }
    let users = match svc.sessions.list_team_members().await {
        Ok(list) => list
            .into_iter()
            .map(SessionUserDto::from)
            .collect::<Vec<_>>(),
        Err(e) => return map_session_err(&e, rid),
    };
    with_private_headers(
        (StatusCode::OK, Json(serde_json::json!({ "users": users }))).into_response(),
    )
}

#[derive(Debug, Deserialize)]
struct InviteProjectGrantInput {
    project_uid: String,
    role: String,
}

#[derive(Debug, Deserialize)]
struct CreateInviteBody {
    target_username: Option<String>,
    target_email: Option<String>,
    team_role: Option<String>,
    ttl_ms: Option<i64>,
    send_email: Option<bool>,
    mail_locale: Option<String>,
    project_grants: Option<Vec<InviteProjectGrantInput>>,
}

async fn admin_create_invite(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateInviteBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    let role = body
        .team_role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("member");
    if role != "member" && role != "root_admin" {
        return api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            "invalid team_role: must be 'root_admin' or 'member'",
            rid,
        );
    }
    let ttl = body.ttl_ms.unwrap_or(DEFAULT_INVITE_TTL_MS);
    let issued = match svc
        .onboarding
        .create_invite_with_role(
            sess.user_id,
            &rid,
            body.target_username.as_deref(),
            body.target_email.as_deref(),
            role,
            ttl,
            now_ms(),
        )
        .await
    {
        Ok(inv) => inv,
        Err(OnboardingError::Forbidden) => {
            return api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                "administrator privilege required",
                rid,
            );
        }
        Err(OnboardingError::InvalidRole) => {
            return api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "auth.error.invalid_input",
                "invalid team_role: must be 'root_admin' or 'member'",
                rid,
            );
        }
        Err(OnboardingError::InviteTargetRequired) => {
            return api_err(
                StatusCode::BAD_REQUEST,
                "INVITE_TARGET_REQUIRED",
                "auth.error.invite_target_required",
                "target username or email required",
                rid,
            );
        }
        Err(OnboardingError::Identity(ie)) => return map_identity_err(&ie, rid),
        Err(e) => {
            return api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "auth.error.invalid_input",
                e.to_string(),
                rid,
            );
        }
    };

    if let Some(ref grants) = body.project_grants
        && !grants.is_empty()
    {
        let pairs: Vec<(String, String)> = grants
            .iter()
            .map(|g| (g.project_uid.clone(), g.role.clone()))
            .collect();
        if let Err(e) = svc
            .projects
            .attach_invite_project_grants(&issued.invite_uid, &pairs)
            .await
        {
            return api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_PROJECT_GRANT",
                "auth.error.invalid_input",
                e.to_string(),
                rid,
            );
        }
    }

    let mut mail_sent = false;
    if body.send_email.unwrap_or(false)
        && let Some(ref email) = issued.target_email_norm
        && svc.recovery.is_mail_enabled().await
    {
        let loc = body
            .mail_locale
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(if sess.locale.is_empty() {
                "zh-CN"
            } else {
                &sess.locale
            });
        let mins = (ttl / 60_000).max(1);
        match svc
            .recovery
            .send_invite_email(email, &issued.invite_path, Some(loc), mins)
            .await
        {
            Ok(_) => mail_sent = true,
            Err(e) => {
                return api_err(
                    StatusCode::BAD_GATEWAY,
                    "SMTP_ERROR",
                    "auth.error.smtp_failed",
                    e.to_string(),
                    rid,
                );
            }
        }
    }

    with_private_headers(
        (
            StatusCode::CREATED,
            Json(serde_json::json!({
                "invite_uid": issued.invite_uid,
                "invite_path": issued.invite_path,
                "raw_token_once": issued.raw_token_once,
                "target_username": issued.target_username_norm,
                "target_email": issued.target_email_norm,
                "team_role": issued.team_role,
                "expires_at_ms": issued.expires_at_ms,
                "mail_sent": mail_sent,
            })),
        )
            .into_response(),
    )
}

#[derive(Debug, Deserialize)]
struct RevokeInviteBody {
    invite_uid: String,
}

async fn admin_revoke_invite(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<RevokeInviteBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    match svc
        .onboarding
        .revoke_invite(sess.user_id, &rid, &body.invite_uid, now_ms())
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(OnboardingError::Forbidden) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "administrator privilege required",
            rid,
        ),
        Err(e) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INVITE",
            "auth.error.invalid_invite",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct AcceptInviteBody {
    token: String,
    username: String,
    email: Option<String>,
    password: String,
    visitor_locale: Option<String>,
}

async fn accept_invite(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(body): Json<AcceptInviteBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc
        .onboarding
        .accept_invite(
            &rid,
            &body.token,
            &body.username,
            body.email.as_deref().filter(|s| !s.trim().is_empty()),
            &body.password,
            body.visitor_locale.as_deref(),
            now_ms(),
        )
        .await
    {
        Ok(res) => {
            let token_hash = nookrel_domain::sha256_b64url(body.token.trim().as_bytes());
            let granted_projects = svc
                .projects
                .apply_invite_project_grants_by_token_hash(&token_hash, &res.user.user_uid)
                .await
                .unwrap_or(0);
            with_private_headers(
                (
                    StatusCode::CREATED,
                    Json(serde_json::json!({
                        "user_uid": res.user.user_uid,
                        "username": res.user.username_norm,
                        "team_role": res.team_role,
                        "can_create_project": res.can_create_project,
                        "granted_projects": granted_projects,
                    })),
                )
                    .into_response(),
            )
        }
        Err(OnboardingError::Identity(ie)) => map_identity_err(&ie, rid),
        Err(OnboardingError::IdentityMismatch) => api_err(
            StatusCode::BAD_REQUEST,
            "INVITE_IDENTITY_MISMATCH",
            "auth.error.invite_identity_mismatch",
            "identity does not match invitation",
            rid,
        ),
        Err(
            OnboardingError::InviteExpired
            | OnboardingError::InviteRevoked
            | OnboardingError::InviteAlreadyUsed
            | OnboardingError::InvalidInvite,
        ) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INVITE",
            "auth.error.invalid_invite",
            "invalid, expired, or revoked invitation",
            rid,
        ),
        Err(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct AdminTempPasswordBody {
    target_user_uid: String,
}

async fn admin_issue_temp_password(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AdminTempPasswordBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    let target_id: Option<i64> = svc
        .sessions
        .find_user_id_by_uid(&body.target_user_uid)
        .await
        .ok()
        .flatten();
    let Some(tid) = target_id else {
        return api_err(
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
            "auth.error.user_not_found",
            "user not found",
            rid,
        );
    };
    match svc
        .recovery
        .admin_issue_temp_password(sess.user_id, tid, &rid, now_ms())
        .await
    {
        Ok(temp_pwd) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "temp_password_once": temp_pwd })),
            )
                .into_response(),
        ),
        Err(RecoveryError::Forbidden) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "administrator privilege required",
            rid,
        ),
        Err(e) => api_err(
            StatusCode::BAD_REQUEST,
            "RECOVERY_ERROR",
            "auth.error.invalid_input",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct ChangePasswordBody {
    current_password: String,
    new_password: String,
}

async fn auth_change_password(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<ChangePasswordBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, true, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    let ip = resolve_client_ip(&headers, peer_ip(&extensions), &state.trusted_proxies);
    match svc
        .recovery
        .change_password(
            &svc.auth,
            sess.user_id,
            &sess.username_norm,
            &rid,
            &body.current_password,
            &body.new_password,
            &ip,
            now_ms(),
        )
        .await
    {
        Ok(()) => {
            let mut resp = with_private_headers(
                (
                    StatusCode::OK,
                    Json(serde_json::json!({ "ok": true, "relogin_required": true })),
                )
                    .into_response(),
            );
            if let Ok(hv) = HeaderValue::from_str(&build_clear_session_cookie(svc.secure_cookies)) {
                resp.headers_mut().append(header::SET_COOKIE, hv);
            }
            resp
        }
        Err(RecoveryError::Identity(ie)) => map_identity_err(&ie, rid),
        Err(RecoveryError::Auth(AuthError::InvalidCredentials)) => api_err(
            StatusCode::UNAUTHORIZED,
            "INVALID_CREDENTIALS",
            "auth.error.invalid_credentials",
            "invalid current password",
            rid,
        ),
        Err(e) => api_err(
            StatusCode::BAD_REQUEST,
            "PASSWORD_CHANGE_FAILED",
            "auth.error.invalid_input",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct ChangeIdentifierBody {
    new_username: Option<String>,
    new_email: Option<String>,
}

async fn auth_change_identifier(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<ChangeIdentifierBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    match svc
        .recovery
        .change_identifier_with_reauth(
            &sess,
            &rid,
            body.new_username
                .as_deref()
                .filter(|s| !s.trim().is_empty()),
            body.new_email.as_deref(),
            now_ms(),
            svc.reauth_max_age_ms,
        )
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(RecoveryError::Session(se)) => map_session_err(&se, rid),
        Err(RecoveryError::Identity(ie)) => map_identity_err(&ie, rid),
        Err(e) => api_err(
            StatusCode::BAD_REQUEST,
            "IDENTIFIER_CHANGE_FAILED",
            "auth.error.invalid_input",
            e.to_string(),
            rid,
        ),
    }
}

async fn auth_email_verify_request(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    let now = now_ms();
    let client_ip = resolve_client_ip(&headers, peer_ip(&extensions), &state.trusted_proxies);
    if let Err(retry_ms) = svc
        .mail_rate_limiter
        .check_ip(&format!("verify:{client_ip}"), now)
    {
        return api_err(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "auth.error.rate_limited",
            format!("retry_after_ms={retry_ms}"),
            rid,
        );
    }
    if let Err(retry_ms) = svc
        .mail_rate_limiter
        .check_target(&format!("verify_user:{}", sess.user_uid), now)
    {
        return api_err(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "auth.error.rate_limited",
            format!("retry_after_ms={retry_ms}"),
            rid,
        );
    }
    match svc
        .recovery
        .request_email_verification(sess.user_id, 30 * 60 * 1_000, now)
        .await
    {
        Ok((token, mailed)) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "mail_sent": mailed,
                    "verify_path": format!("/verify-email/{token}"),
                })),
            )
                .into_response(),
        ),
        Err(e) => api_err(
            StatusCode::BAD_REQUEST,
            "VERIFY_REQUEST_FAILED",
            "auth.error.invalid_input",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct ConfirmTokenBody {
    token: String,
}

async fn auth_email_verify_confirm(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(body): Json<ConfirmTokenBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc
        .recovery
        .confirm_email_verification(&body.token, now_ms())
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_TOKEN",
            "auth.error.invalid_token",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct PasswordResetRequestBody {
    email: String,
}

async fn auth_password_reset_request(
    State(state): State<WebState>,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<PasswordResetRequestBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let now = now_ms();
    let client_ip = resolve_client_ip(&headers, peer_ip(&extensions), &state.trusted_proxies);
    if let Err(retry_ms) = svc
        .mail_rate_limiter
        .check_ip(&format!("reset:{client_ip}"), now)
    {
        return api_err(
            StatusCode::TOO_MANY_REQUESTS,
            "RATE_LIMITED",
            "auth.error.rate_limited",
            format!("retry_after_ms={retry_ms}"),
            rid,
        );
    }
    let email_clean = body.email.trim().to_ascii_lowercase();
    let email_allowed = !email_clean.is_empty()
        && svc
            .mail_rate_limiter
            .check_target(&format!("reset_email:{email_clean}"), now)
            .is_ok();
    if email_allowed {
        let recovery = svc.recovery.clone();
        let email_task = body.email;
        // Spawn SMTP token generation + delivery asynchronously so response latency never leaks
        // whether `email` exists or has verified SMTP enabled (`SEC-05`).
        tokio::spawn(async move {
            let _ = recovery
                .request_password_reset_by_email(&email_task, 30 * 60 * 1_000, now)
                .await;
        });
    }
    // Always return uniform response to avoid account enumeration.
    with_private_headers(
        (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "message_id": "auth.reset.request_submitted",
            })),
        )
            .into_response(),
    )
}

#[derive(Debug, Deserialize)]
struct PasswordResetConfirmBody {
    token: String,
    new_password: String,
}

async fn auth_password_reset_confirm(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(body): Json<PasswordResetConfirmBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    match svc
        .recovery
        .consume_password_reset(&body.token, &body.new_password, now_ms())
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(RecoveryError::Identity(ie)) => map_identity_err(&ie, rid),
        Err(e) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_TOKEN",
            "auth.error.invalid_token",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct LocalOwnerRecoverBody {
    target_username: String,
    recovery_credential: String,
    new_password: String,
}

/// Host-local restricted owner recovery endpoint (T030 / PRD 3.1).
/// Rejects any non-loopback peer OR any proxied request (`X-Forwarded-For` / `Forwarded` / `X-Real-IP`).
async fn local_owner_recover(
    State(state): State<WebState>,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<LocalOwnerRecoverBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };

    let peer = peer_ip(&extensions);
    let is_loopback = peer.is_some_and(|ip| ip.is_loopback());
    let has_proxy_headers = headers.contains_key("x-forwarded-for")
        || headers.contains_key("forwarded")
        || headers.contains_key("x-real-ip");
    if !is_loopback || has_proxy_headers {
        return api_err(
            StatusCode::FORBIDDEN,
            "LOCAL_HOST_ONLY",
            "auth.error.local_host_only",
            "owner recovery is restricted to direct host-local access",
            rid,
        );
    }

    let target_id: Option<i64> = svc
        .sessions
        .find_user_id_by_username(&body.target_username)
        .await
        .ok()
        .flatten();
    let Some(tid) = target_id else {
        return api_err(
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
            "auth.error.user_not_found",
            "target user not found",
            rid,
        );
    };

    match svc
        .governance
        .local_owner_recover(
            &rid,
            tid,
            &body.recovery_credential,
            &body.new_password,
            now_ms(),
        )
        .await
    {
        Ok(res) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "new_auth_generation": res.new_auth_generation,
                    "revoked_sessions": res.revoked_sessions,
                    "next_recovery_credential_once": res.next_recovery_credential_once,
                })),
            )
                .into_response(),
        ),
        Err(GovernanceError::HostControlRequired) => api_err(
            StatusCode::FORBIDDEN,
            "HOST_CONTROL_REQUIRED",
            "auth.error.host_control_required",
            "host recovery permit file required",
            rid,
        ),
        Err(GovernanceError::InvalidRecoveryCredential | GovernanceError::RecoveryAlreadyUsed) => {
            api_err(
                StatusCode::FORBIDDEN,
                "INVALID_RECOVERY_CREDENTIAL",
                "auth.error.invalid_recovery_credential",
                "invalid or used recovery credential",
                rid,
            )
        }
        Err(GovernanceError::Identity(ie)) => map_identity_err(&ie, rid),
        Err(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct UpdatePreferencesBody {
    default_home: Option<String>,
    avatar_color: Option<String>,
    avatar_initials: Option<String>,
    timezone: Option<String>,
}

async fn get_preferences(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
        &state,
        &svc,
        &jar,
        &headers,
        &extensions,
        false,
        false,
        &rid,
    )
    .await
    {
        Ok(v) => v,
        Err(r) => return r,
    };
    match svc.sessions.get_user_preferences(sess.user_id).await {
        Ok(p) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "default_home": p.default_home,
                    "avatar_color": p.avatar_color,
                    "avatar_initials": p.avatar_initials,
                    "timezone": p.timezone,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_session_err(&e, rid),
    }
}

async fn update_preferences(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpdatePreferencesBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    if let Some(ref h) = body.default_home
        && h != "projects"
        && h != "mine"
    {
        return api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            "default_home must be projects or mine",
            rid,
        );
    }
    match svc
        .sessions
        .update_user_preferences(
            sess.user_id,
            body.default_home.as_deref(),
            body.avatar_color.as_deref(),
            body.avatar_initials.as_deref(),
            body.timezone.as_deref(),
            now_ms(),
        )
        .await
    {
        Ok(p) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "default_home": p.default_home,
                    "avatar_color": p.avatar_color,
                    "avatar_initials": p.avatar_initials,
                    "timezone": p.timezone,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_session_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct AdminUpdateMemberRoleBody {
    target_user_uid: String,
    team_role: Option<String>,
    can_create_project: Option<bool>,
}

async fn admin_update_member_role(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AdminUpdateMemberRoleBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    let me = match svc.sessions.get_user_profile_summary(sess.user_id).await {
        Ok(Some(p))
            if p.team_role == "root_admin" && p.account_kind == "human" && p.status == "active" =>
        {
            p
        }
        _ => {
            return api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                "administrator privilege required",
                rid,
            );
        }
    };
    let Some(target_id) = svc
        .sessions
        .find_user_id_by_uid(&body.target_user_uid)
        .await
        .ok()
        .flatten()
    else {
        return api_err(
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
            "auth.error.user_not_found",
            "user not found",
            rid,
        );
    };
    let Some(target_profile) = svc
        .sessions
        .get_user_profile_summary(target_id)
        .await
        .ok()
        .flatten()
    else {
        return api_err(
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
            "auth.error.user_not_found",
            "user not found",
            rid,
        );
    };

    if let Some(ref next_role) = body.team_role {
        if next_role == "member" && target_profile.team_role == "root_admin" {
            if let Err(e) = svc
                .governance
                .demote_admin(&me.user_uid, target_id, &rid, now_ms())
                .await
            {
                return match e {
                    GovernanceError::LastAdminProtected => api_err(
                        StatusCode::CONFLICT,
                        "LAST_ADMIN_PROTECTED",
                        "settings.error.last_admin_protected",
                        e.to_string(),
                        rid,
                    ),
                    GovernanceError::Forbidden => api_err(
                        StatusCode::FORBIDDEN,
                        "FORBIDDEN",
                        "auth.error.forbidden",
                        e.to_string(),
                        rid,
                    ),
                    _ => api_err(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "INTERNAL_ERROR",
                        "system.error.internal",
                        e.to_string(),
                        rid,
                    ),
                };
            }
        } else if next_role == "root_admin" {
            if let Err(e) = svc
                .sessions
                .admin_update_member_permissions(
                    &me.user_uid,
                    target_id,
                    true,
                    None,
                    &rid,
                    now_ms(),
                )
                .await
            {
                return api_err(
                    StatusCode::FORBIDDEN,
                    "FORBIDDEN",
                    "auth.error.forbidden",
                    e.to_string(),
                    rid,
                );
            }
        } else if next_role != "member" {
            return api_err(
                StatusCode::BAD_REQUEST,
                "INVALID_INPUT",
                "auth.error.invalid_input",
                "invalid team_role",
                rid,
            );
        }
    }

    let resulting_is_root_admin = body.team_role.as_deref() == Some("root_admin")
        || (body.team_role.is_none() && target_profile.team_role == "root_admin");
    if let Some(can_create) = body.can_create_project
        && !resulting_is_root_admin
        && let Err(e) = svc
            .sessions
            .admin_update_member_permissions(
                &me.user_uid,
                target_id,
                false,
                Some(can_create),
                &rid,
                now_ms(),
            )
            .await
    {
        return api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            e.to_string(),
            rid,
        );
    }

    let updated = svc
        .sessions
        .get_user_profile_summary(target_id)
        .await
        .ok()
        .flatten()
        .map(SessionUserDto::from);
    with_private_headers(
        (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "user": updated })),
        )
            .into_response(),
    )
}

#[derive(Debug, Deserialize)]
struct AdminDisableMemberBody {
    target_user_uid: String,
}

async fn admin_disable_member(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AdminDisableMemberBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    let me = match svc.sessions.get_user_profile_summary(sess.user_id).await {
        Ok(Some(p))
            if p.team_role == "root_admin" && p.account_kind == "human" && p.status == "active" =>
        {
            p
        }
        _ => {
            return api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                "administrator privilege required",
                rid,
            );
        }
    };
    let Some(target_id) = svc
        .sessions
        .find_user_id_by_uid(&body.target_user_uid)
        .await
        .ok()
        .flatten()
    else {
        return api_err(
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
            "auth.error.user_not_found",
            "user not found",
            rid,
        );
    };
    match svc
        .governance
        .disable_user(&me.user_uid, target_id, &rid, "admin_disabled", now_ms())
        .await
    {
        Ok(_) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(GovernanceError::LastAdminProtected) => api_err(
            StatusCode::CONFLICT,
            "LAST_ADMIN_PROTECTED",
            "settings.error.last_admin_protected",
            "cannot disable last active root_admin",
            rid,
        ),
        Err(GovernanceError::Forbidden) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "administrator privilege required",
            rid,
        ),
        Err(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct AdminDeleteMemberBody {
    target_user_uid: String,
}

/// Permanently delete a human member account. Open work is handed over to the acting
/// admin atomically; the username/email become available again.
async fn admin_delete_member(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AdminDeleteMemberBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    let me = match svc.sessions.get_user_profile_summary(sess.user_id).await {
        Ok(Some(p))
            if p.team_role == "root_admin" && p.account_kind == "human" && p.status == "active" =>
        {
            p
        }
        _ => {
            return api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                "administrator privilege required",
                rid,
            );
        }
    };
    let Some(target_id) = svc
        .sessions
        .find_user_id_by_uid(body.target_user_uid.trim())
        .await
        .ok()
        .flatten()
    else {
        return api_err(
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
            "auth.error.user_not_found",
            "user not found",
            rid,
        );
    };
    match svc
        .governance
        .delete_user(&me.user_uid, target_id, &rid, now_ms())
        .await
    {
        Ok(deleted_uid) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "deleted_user_uid": deleted_uid })),
            )
                .into_response(),
        ),
        Err(GovernanceError::UserNotFound) => api_err(
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
            "auth.error.user_not_found",
            "user not found",
            rid,
        ),
        Err(GovernanceError::CannotDeleteSelf) => api_err(
            StatusCode::CONFLICT,
            "CANNOT_DELETE_SELF",
            "settings.error.cannot_delete_self",
            "administrators cannot delete their own account",
            rid,
        ),
        Err(GovernanceError::LastAdminProtected) => api_err(
            StatusCode::CONFLICT,
            "LAST_ADMIN_PROTECTED",
            "settings.error.last_admin_protected",
            "cannot delete last active root_admin",
            rid,
        ),
        Err(GovernanceError::AgentAccountNotDeletable) => api_err(
            StatusCode::CONFLICT,
            "AGENT_ACCOUNT_NOT_DELETABLE",
            "settings.error.agent_account_not_deletable",
            "agent accounts must be managed via agent lifecycle",
            rid,
        ),
        Err(GovernanceError::Forbidden) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "administrator privilege required",
            rid,
        ),
        Err(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct AdminEnableMemberBody {
    target_user_uid: String,
}

async fn admin_enable_member(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AdminEnableMemberBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    let me = match svc.sessions.get_user_profile_summary(sess.user_id).await {
        Ok(Some(p))
            if p.team_role == "root_admin" && p.account_kind == "human" && p.status == "active" =>
        {
            p
        }
        _ => {
            return api_err(
                StatusCode::FORBIDDEN,
                "FORBIDDEN",
                "auth.error.forbidden",
                "administrator privilege required",
                rid,
            );
        }
    };
    let Some(target_id) = svc
        .sessions
        .find_user_id_by_uid(&body.target_user_uid)
        .await
        .ok()
        .flatten()
    else {
        return api_err(
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
            "auth.error.user_not_found",
            "user not found",
            rid,
        );
    };
    match svc
        .governance
        .enable_user(&me.user_uid, target_id, &rid, now_ms())
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(GovernanceError::Forbidden) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "administrator privilege required",
            rid,
        ),
        Err(GovernanceError::UserNotFound) => api_err(
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
            "auth.error.user_not_found",
            "user not found",
            rid,
        ),
        Err(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            e.to_string(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct AdminTestSmtpBody {
    to_addr: String,
}

async fn admin_get_smtp(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) = match require_active_session(
        &state,
        &svc,
        &jar,
        &headers,
        &extensions,
        false,
        false,
        &rid,
    )
    .await
    {
        Ok(v) => v,
        Err(r) => return r,
    };
    match svc
        .recovery
        .get_admin_smtp_settings(&sess.user_uid, &rid)
        .await
    {
        Ok(view) => with_private_headers((StatusCode::OK, Json(view)).into_response()),
        Err(RecoveryError::Forbidden) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "administrator privilege required",
            rid,
        ),
        Err(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            e.to_string(),
            rid,
        ),
    }
}

async fn admin_put_smtp(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AdminUpdateSmtpInput>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    match svc
        .recovery
        .update_admin_smtp_settings(&sess, body, &rid, now_ms(), svc.reauth_max_age_ms)
        .await
    {
        Ok(view) => with_private_headers((StatusCode::OK, Json(view)).into_response()),
        Err(RecoveryError::Forbidden) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "administrator privilege required",
            rid,
        ),
        Err(RecoveryError::Session(se)) => map_session_err(&se, rid),
        Err(RecoveryError::InvalidInput(msg)) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            msg,
            rid,
        ),
        Err(RecoveryError::Identity(ie)) => map_identity_err(&ie, rid),
        Err(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            e.to_string(),
            rid,
        ),
    }
}

async fn admin_test_smtp(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<AdminTestSmtpBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (sess, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(v) => v,
            Err(r) => return r,
        };
    let origin = effective_allowed_origin(&state, &svc, &headers, &extensions);
    match svc
        .recovery
        .send_admin_test_smtp_mail(
            &sess.user_uid,
            &body.to_addr,
            Some(&sess.locale),
            Some(&origin),
            &rid,
            now_ms(),
        )
        .await
    {
        Ok(msg) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "message": msg })),
            )
                .into_response(),
        ),
        Err(RecoveryError::Forbidden) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "administrator privilege required",
            rid,
        ),
        Err(RecoveryError::InvalidInput(msg)) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            msg,
            rid,
        ),
        Err(RecoveryError::Identity(ie)) => map_identity_err(&ie, rid),
        Err(RecoveryError::Smtp(msg)) => api_err(
            StatusCode::BAD_GATEWAY,
            "SMTP_ERROR",
            "auth.error.smtp_failed",
            msg,
            rid,
        ),
        Err(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            e.to_string(),
            rid,
        ),
    }
}

pub fn auth_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/preferences",
            get(get_preferences).post(update_preferences),
        )
        .route(
            "/api/v1/admin/smtp",
            get(admin_get_smtp).put(admin_put_smtp),
        )
        .route("/api/v1/admin/smtp/test", post(admin_test_smtp))
        .route("/api/v1/admin/members/role", post(admin_update_member_role))
        .route("/api/v1/admin/members/disable", post(admin_disable_member))
        .route("/api/v1/admin/members/delete", post(admin_delete_member))
        .route("/api/v1/admin/members/enable", post(admin_enable_member))
        .route("/api/v1/auth/status", get(auth_status))
        .route("/api/v1/auth/setup", post(auth_setup))
        .route("/api/v1/auth/login", post(auth_login))
        .route("/api/v1/auth/logout", post(auth_logout))
        .route("/api/v1/auth/logout-all", post(auth_logout_all))
        .route("/api/v1/auth/sessions", get(auth_list_sessions))
        .route("/api/v1/auth/sessions/revoke", post(auth_revoke_session))
        .route("/api/v1/auth/locale", post(auth_update_locale))
        .route("/api/v1/auth/reauth", post(auth_reauth))
        .route("/api/v1/auth/public-register", post(auth_public_register))
        .route(
            "/api/v1/auth/admin/users",
            get(admin_list_users).post(admin_create_user),
        )
        .route("/api/v1/auth/admin/invites", post(admin_create_invite))
        .route(
            "/api/v1/auth/admin/invites/revoke",
            post(admin_revoke_invite),
        )
        .route("/api/v1/auth/invites/accept", post(accept_invite))
        .route(
            "/api/v1/auth/admin/temp-password",
            post(admin_issue_temp_password),
        )
        .route("/api/v1/auth/password/change", post(auth_change_password))
        .route(
            "/api/v1/auth/identifier/change",
            post(auth_change_identifier),
        )
        .route(
            "/api/v1/auth/email/verify-request",
            post(auth_email_verify_request),
        )
        .route(
            "/api/v1/auth/email/verify/request",
            post(auth_email_verify_request),
        )
        .route(
            "/api/v1/auth/email/verify-confirm",
            post(auth_email_verify_confirm),
        )
        .route(
            "/api/v1/auth/password/reset-request",
            post(auth_password_reset_request),
        )
        .route(
            "/api/v1/auth/password/reset/request",
            post(auth_password_reset_request),
        )
        .route(
            "/api/v1/auth/password/reset-confirm",
            post(auth_password_reset_confirm),
        )
        .route("/api/v1/local/owner-recover", post(local_owner_recover))
}
