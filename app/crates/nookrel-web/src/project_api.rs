//! HTTP routes for projects, project membership/roles, and registered Agent project grants (T034+).

use crate::auth_api::{api_err, now_ms, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::projects::{
    CreateProjectInput, HomeModuleConfig, ProjectError, ProjectRecord, default_home_modules,
};
use nookrel_adapters::session::require_recent_reauth;
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
struct ProjectDto {
    project_uid: String,
    name: String,
    description: String,
    icon: String,
    color: String,
    visibility: String,
    status: String,
    owner_username: Option<String>,
    group_name: String,
    start_date: Option<String>,
    end_date: Option<String>,
    timezone: String,
    health_status: String,
    manual_progress: Option<i64>,
    manual_progress_note: String,
    created_at_ms: i64,
    updated_at_ms: i64,
    archived_at_ms: Option<i64>,
    my_role: String,
    starred: bool,
    sort_order: i64,
    last_visited_at_ms: Option<i64>,
    total_top_tasks: i64,
    done_top_tasks: i64,
    open_task_count: i64,
    completion_percent: Option<f64>,
}

impl From<ProjectRecord> for ProjectDto {
    fn from(p: ProjectRecord) -> Self {
        Self {
            project_uid: p.project_uid,
            name: p.name,
            description: p.description,
            icon: p.icon,
            color: p.color,
            visibility: p.visibility,
            status: p.status,
            owner_username: p.owner_username,
            group_name: p.group_name,
            start_date: p.start_date,
            end_date: p.end_date,
            timezone: p.timezone,
            health_status: p.health_status,
            manual_progress: p.manual_progress,
            manual_progress_note: p.manual_progress_note,
            created_at_ms: p.created_at_ms,
            updated_at_ms: p.updated_at_ms,
            archived_at_ms: p.archived_at_ms,
            my_role: p.my_role,
            starred: p.starred,
            sort_order: p.sort_order,
            last_visited_at_ms: p.last_visited_at_ms,
            total_top_tasks: p.total_top_tasks,
            done_top_tasks: p.done_top_tasks,
            open_task_count: p.open_task_count,
            completion_percent: p.completion_percent,
        }
    }
}

fn map_project_err(e: &ProjectError, rid: String) -> Response {
    match e {
        ProjectError::Forbidden => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            e.to_string(),
            rid,
        ),
        ProjectError::NotFound => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            e.to_string(),
            rid,
        ),
        ProjectError::ArchivedReadOnly => api_err(
            StatusCode::CONFLICT,
            "ARCHIVED_READ_ONLY",
            "ui.state.readonly",
            e.to_string(),
            rid,
        ),
        ProjectError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            msg.clone(),
            rid,
        ),
        ProjectError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            msg.clone(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct ListProjectsQuery {
    #[serde(default)]
    include_archived: Option<String>,
}

fn parse_bool_query(raw: Option<&str>) -> bool {
    matches!(
        raw.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("1" | "true" | "yes")
    )
}

async fn list_projects(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Query(q): Query<ListProjectsQuery>,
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
        .projects
        .list_visible_projects(
            sess.user_id,
            &sess.user_uid,
            parse_bool_query(q.include_archived.as_deref()),
        )
        .await
    {
        Ok(list) => {
            let items: Vec<ProjectDto> = list.into_iter().map(ProjectDto::from).collect();
            with_private_headers(
                (
                    StatusCode::OK,
                    Json(serde_json::json!({ "projects": items })),
                )
                    .into_response(),
            )
        }
        Err(e) => map_project_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct CreateProjectBody {
    name: String,
    description: Option<String>,
    icon: Option<String>,
    color: Option<String>,
    group_name: Option<String>,
    start_date: Option<String>,
    end_date: Option<String>,
    timezone: Option<String>,
}

async fn create_project(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateProjectBody>,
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
    let input = CreateProjectInput {
        name: body.name,
        description: body.description.unwrap_or_default(),
        icon: body.icon.unwrap_or_else(|| "folder".to_owned()),
        color: body.color.unwrap_or_else(|| "#1d4ed8".to_owned()),
        owner_user_id: Some(sess.user_id),
        group_name: body.group_name.unwrap_or_default(),
        start_date: body.start_date.filter(|s| !s.trim().is_empty()),
        end_date: body.end_date.filter(|s| !s.trim().is_empty()),
        timezone: body.timezone.unwrap_or_else(|| "UTC".to_owned()),
    };
    match svc
        .projects
        .create_blank_project(sess.user_id, &sess.user_uid, &rid, input, now_ms())
        .await
    {
        Ok(p) => with_private_headers(
            (
                StatusCode::CREATED,
                Json(serde_json::json!({ "project": ProjectDto::from(p) })),
            )
                .into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

async fn get_project(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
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
        .projects
        .get_visible_project(sess.user_id, &sess.user_uid, &project_uid)
        .await
    {
        Ok(p) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "project": ProjectDto::from(p) })),
            )
                .into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

async fn list_project_members(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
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
        .projects
        .list_project_members(sess.user_id, &sess.user_uid, &project_uid)
        .await
    {
        Ok(members) => {
            let items: Vec<_> = members
                .into_iter()
                .map(|m| {
                    serde_json::json!({
                        "subject_uid": m.subject_uid,
                        "subject_kind": m.subject_kind,
                        "display_name": m.display_name,
                        "role": m.role,
                        "granted_actions": m.granted_actions,
                    })
                })
                .collect();
            with_private_headers(
                (
                    StatusCode::OK,
                    Json(serde_json::json!({ "members": items })),
                )
                    .into_response(),
            )
        }
        Err(e) => map_project_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct UpsertProjectMemberBody {
    subject_uid: String,
    subject_kind: Option<String>,
    role: String,
    granted_actions: Option<String>,
}

async fn upsert_project_member(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    Json(body): Json<UpsertProjectMemberBody>,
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
    let kind = body.subject_kind.as_deref().unwrap_or("human");
    let actions = body.granted_actions.as_deref().unwrap_or("read");
    match svc
        .projects
        .upsert_project_member(
            sess.user_id,
            &sess.user_uid,
            &rid,
            &project_uid,
            &body.subject_uid,
            kind,
            &body.role,
            actions,
            now_ms(),
        )
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct RemoveProjectMemberBody {
    subject_uid: String,
}

async fn remove_project_member(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    Json(body): Json<RemoveProjectMemberBody>,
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
        .projects
        .remove_project_member(
            sess.user_id,
            &sess.user_uid,
            &rid,
            &project_uid,
            &body.subject_uid,
            now_ms(),
        )
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

async fn list_registered_agents(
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
    let (_sess, _, _) = match require_active_session(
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
    match svc.projects.list_registered_agents().await {
        Ok(list) => {
            let items: Vec<_> = list
                .into_iter()
                .map(|a| {
                    serde_json::json!({
                        "agent_uid": a.agent_uid,
                        "display_name": a.display_name,
                        "responsibility": a.responsibility,
                        "status": a.status,
                    })
                })
                .collect();
            with_private_headers(
                (StatusCode::OK, Json(serde_json::json!({ "agents": items }))).into_response(),
            )
        }
        Err(e) => map_project_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct PersonalProjectPrefsBody {
    starred: Option<bool>,
    sort_order: Option<i64>,
    record_visit: Option<bool>,
}

async fn update_personal_project_prefs(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    Json(body): Json<PersonalProjectPrefsBody>,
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
        .projects
        .update_personal_project_prefs(
            sess.user_id,
            &sess.user_uid,
            &project_uid,
            body.starred,
            body.sort_order,
            body.record_visit.unwrap_or(false),
            now_ms(),
        )
        .await
    {
        Ok((starred, sort_order, last_visited_at_ms)) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "starred": starred,
                    "sort_order": sort_order,
                    "last_visited_at_ms": last_visited_at_ms,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

async fn get_project_home(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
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
        .projects
        .get_project_home(sess.user_id, &sess.user_uid, &project_uid)
        .await
    {
        Ok(home) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "modules": home.modules,
                    "version": home.version,
                    "collapsed_ids": home.collapsed_ids,
                })),
            )
                .into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct SaveHomeBody {
    modules: Vec<HomeModuleConfig>,
}

async fn save_project_home(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    Json(body): Json<SaveHomeBody>,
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
        .projects
        .save_project_home(
            sess.user_id,
            &sess.user_uid,
            &rid,
            &project_uid,
            body.modules,
            now_ms(),
        )
        .await
    {
        Ok(version) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "version": version })),
            )
                .into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

async fn reset_project_home(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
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
    let defaults = default_home_modules();
    match svc
        .projects
        .save_project_home(
            sess.user_id,
            &sess.user_uid,
            &rid,
            &project_uid,
            defaults.clone(),
            now_ms(),
        )
        .await
    {
        Ok(version) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "version": version, "modules": defaults })),
            )
                .into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct CollapseBody {
    module_id: String,
    collapsed: bool,
}

async fn collapse_project_module(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    Json(body): Json<CollapseBody>,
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
        .projects
        .set_personal_module_collapse(
            sess.user_id,
            &sess.user_uid,
            &project_uid,
            &body.module_id,
            body.collapsed,
        )
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

async fn archive_project(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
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
        .projects
        .archive_project(sess.user_id, &sess.user_uid, &rid, &project_uid, now_ms())
        .await
    {
        Ok(paused_jobs) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "paused_jobs": paused_jobs })),
            )
                .into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

async fn restore_archived_project(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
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
        .projects
        .restore_archived_project(sess.user_id, &sess.user_uid, &rid, &project_uid, now_ms())
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

async fn delete_impact_preview(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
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
        .projects
        .delete_impact_preview(sess.user_id, &sess.user_uid, &project_uid)
        .await
    {
        Ok(impact) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "impact": impact })),
            )
                .into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

async fn soft_delete_project(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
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
        .projects
        .soft_delete_project(sess.user_id, &sess.user_uid, &rid, &project_uid, now_ms())
        .await
    {
        Ok(trash_uid) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "trash_uid": trash_uid })),
            )
                .into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct PurgeProjectBody {
    confirm_name: String,
}

async fn permanent_purge_project(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
    Json(body): Json<PurgeProjectBody>,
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
    if require_recent_reauth(&sess, now_ms(), svc.reauth_max_age_ms).is_err() {
        return api_err(
            StatusCode::FORBIDDEN,
            "REAUTH_REQUIRED",
            "auth.error.reauth_required",
            "recent re-authentication required for permanent purge",
            rid,
        );
    }
    match svc
        .projects
        .permanent_purge_project(
            sess.user_id,
            &sess.user_uid,
            &rid,
            &project_uid,
            &body.confirm_name,
            now_ms(),
        )
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

async fn export_auth_check(
    State(state): State<WebState>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Path(project_uid): Path<String>,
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
        .projects
        .can_export_project(sess.user_id, &sess.user_uid, &project_uid)
        .await
    {
        Ok(allowed) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "can_export": allowed })),
            )
                .into_response(),
        ),
        Err(e) => map_project_err(&e, rid),
    }
}

pub fn project_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/projects", get(list_projects).post(create_project))
        .route("/api/v1/projects/{project_uid}", get(get_project))
        .route(
            "/api/v1/projects/{project_uid}/archive",
            post(archive_project),
        )
        .route(
            "/api/v1/projects/{project_uid}/restore",
            post(restore_archived_project),
        )
        .route(
            "/api/v1/projects/{project_uid}/delete-impact",
            get(delete_impact_preview),
        )
        .route(
            "/api/v1/projects/{project_uid}/delete",
            post(soft_delete_project),
        )
        .route(
            "/api/v1/projects/{project_uid}/purge",
            post(permanent_purge_project),
        )
        .route(
            "/api/v1/projects/{project_uid}/export-check",
            get(export_auth_check),
        )
        .route(
            "/api/v1/projects/{project_uid}/personal",
            post(update_personal_project_prefs),
        )
        .route(
            "/api/v1/projects/{project_uid}/home",
            get(get_project_home).post(save_project_home),
        )
        .route(
            "/api/v1/projects/{project_uid}/home/reset",
            post(reset_project_home),
        )
        .route(
            "/api/v1/projects/{project_uid}/home/collapse",
            post(collapse_project_module),
        )
        .route(
            "/api/v1/projects/{project_uid}/members",
            get(list_project_members).post(upsert_project_member),
        )
        .route(
            "/api/v1/projects/{project_uid}/members/remove",
            post(remove_project_member),
        )
        .route("/api/v1/agents/registered", get(list_registered_agents))
}
