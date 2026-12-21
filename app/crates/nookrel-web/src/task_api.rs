//! HTTP routes for task lists, milestones, tags, and tasks (T038+).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::table_api::map_table_view_err;
use crate::{WebState, with_private_headers};
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::activity::{BatchActivityItem, RecordActivityInput};
use nookrel_adapters::notifications::NotifyInput;
use nookrel_adapters::table_views::ActorContext;
use nookrel_adapters::tasks::{
    BatchTaskInput, CreateRecurrenceInput, CreateTaskInput, TaskError, UpdateRecurrenceInput,
    UpdateTaskInput,
};
use serde::Deserialize;

fn map_task_err(e: &TaskError, rid: String) -> Response {
    match e {
        TaskError::Forbidden => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            e.to_string(),
            rid,
        ),
        TaskError::NotFound => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            e.to_string(),
            rid,
        ),
        TaskError::ArchivedReadOnly => api_err(
            StatusCode::CONFLICT,
            "ARCHIVED_READ_ONLY",
            "ui.state.readonly",
            e.to_string(),
            rid,
        ),
        TaskError::MultipleAssigneesNotAllowed => api_err(
            StatusCode::BAD_REQUEST,
            "MULTIPLE_ASSIGNEES",
            "task.error.single_assignee",
            e.to_string(),
            rid,
        ),
        TaskError::CrossProjectAssignee => api_err(
            StatusCode::BAD_REQUEST,
            "CROSS_PROJECT_ASSIGNEE",
            "task.error.cross_project_assignee",
            e.to_string(),
            rid,
        ),
        TaskError::CrossProjectWatcher => api_err(
            StatusCode::BAD_REQUEST,
            "CROSS_PROJECT_WATCHER",
            "task.error.cross_project_watcher",
            e.to_string(),
            rid,
        ),
        TaskError::SubtaskCycle => api_err(
            StatusCode::BAD_REQUEST,
            "SUBTASK_CYCLE",
            "task.error.subtask_cycle",
            e.to_string(),
            rid,
        ),
        TaskError::BlockedReasonRequired => api_err(
            StatusCode::BAD_REQUEST,
            "BLOCKED_REASON_REQUIRED",
            "task.error.blocked_reason_required",
            e.to_string(),
            rid,
        ),
        TaskError::DependencyCycle => api_err(
            StatusCode::BAD_REQUEST,
            "DEPENDENCY_CYCLE",
            "task.error.dependency_cycle",
            e.to_string(),
            rid,
        ),
        TaskError::InvalidStateTransition(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_STATE_TRANSITION",
            "task.error.invalid_transition",
            msg.clone(),
            rid,
        ),
        TaskError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            msg.clone(),
            rid,
        ),
        TaskError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            msg.clone(),
            rid,
        ),
    }
}

async fn get_workspace(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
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
        Ok(a) => a,
        Err(r) => return r,
    };
    match svc
        .tasks
        .get_workspace(&project_uid, &active.user_uid)
        .await
    {
        Ok(ws) => with_private_headers((StatusCode::OK, Json(ws)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct ListBody {
    name: String,
}

async fn create_list(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<ListBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .create_list(&project_uid, &active.user_uid, body.name)
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::CREATED, Json(rec)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

async fn update_list(
    State(state): State<WebState>,
    Path((project_uid, list_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<ListBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .update_list(&project_uid, &active.user_uid, &list_uid, body.name)
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

async fn delete_list(
    State(state): State<WebState>,
    Path((project_uid, list_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .delete_list(&project_uid, &active.user_uid, &list_uid)
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_task_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct CreateMilestoneBody {
    title: String,
    #[serde(default)]
    description: String,
    due_date: Option<String>,
}

async fn create_milestone(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateMilestoneBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .create_milestone(
            &project_uid,
            &active.user_uid,
            body.title,
            body.description,
            body.due_date,
        )
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::CREATED, Json(rec)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct UpdateMilestoneBody {
    title: Option<String>,
    description: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_nullable")]
    due_date: Option<Option<String>>,
    status: Option<String>,
}

async fn update_milestone(
    State(state): State<WebState>,
    Path((project_uid, milestone_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpdateMilestoneBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .update_milestone(
            &project_uid,
            &active.user_uid,
            &milestone_uid,
            body.title,
            body.description,
            body.due_date,
            body.status,
        )
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

fn deserialize_opt_nullable<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<String>::deserialize(deserializer)?))
}

#[derive(Debug, Deserialize)]
struct CreateTaskBody {
    list_uid: Option<String>,
    parent_task_uid: Option<String>,
    milestone_uid: Option<String>,
    title: String,
    #[serde(default)]
    description: String,
    priority: Option<String>,
    assignee_uid: Option<String>,
    assignee_uids: Option<Vec<String>>,
    #[serde(default)]
    watcher_uids: Vec<String>,
    #[serde(default)]
    tag_names: Vec<String>,
    start_date: Option<String>,
    due_date: Option<String>,
}

async fn create_task(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateTaskBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .create_task(
            &project_uid,
            &active.user_uid,
            CreateTaskInput {
                list_uid: body.list_uid,
                parent_task_uid: body.parent_task_uid,
                milestone_uid: body.milestone_uid,
                title: body.title,
                description: body.description,
                priority: body.priority,
                assignee_uid: body.assignee_uid,
                assignee_uids: body.assignee_uids,
                watcher_uids: body.watcher_uids,
                tag_names: body.tag_names,
                start_date: body.start_date,
                due_date: body.due_date,
            },
        )
        .await
    {
        Ok(rec) => {
            if rec.assignee_kind.as_deref() == Some("human")
                && let Some(ref auid) = rec.assignee_uid
            {
                let _ = svc
                    .notifications
                    .notify(NotifyInput {
                        recipient_uid: auid.clone(),
                        project_uid: Some(project_uid.clone()),
                        kind: "assign".to_owned(),
                        resource_type: "task".to_owned(),
                        resource_uid: rec.task_uid.clone(),
                        actor_uid: active.user_uid.clone(),
                        title: rec.title.clone(),
                        detail: "task_assigned".to_owned(),
                    })
                    .await;
            }
            let _ = svc
                .activity
                .record(RecordActivityInput {
                    project_uid: project_uid.clone(),
                    actor_uid: active.user_uid.clone(),
                    actor_kind: "human".to_owned(),
                    channel: "web".to_owned(),
                    action: "task.created".to_owned(),
                    resource_type: "task".to_owned(),
                    resource_uid: rec.task_uid.clone(),
                    resource_version: rec.version,
                    summary: rec.title.clone(),
                    batch_uid: None,
                    batch_success_count: 0,
                    batch_failed_count: 0,
                    batch_items: Vec::new(),
                })
                .await;
            with_private_headers((StatusCode::CREATED, Json(rec)).into_response())
        }
        Err(e) => map_task_err(&e, rid),
    }
}

async fn get_task(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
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
        Ok(a) => a,
        Err(r) => return r,
    };
    match svc
        .tasks
        .get_task(&project_uid, &active.user_uid, &task_uid)
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct UpdateTaskBody {
    #[serde(default, deserialize_with = "deserialize_opt_nullable")]
    list_uid: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_opt_nullable")]
    parent_task_uid: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_opt_nullable")]
    milestone_uid: Option<Option<String>>,
    title: Option<String>,
    description: Option<String>,
    priority: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_nullable")]
    assignee_uid: Option<Option<String>>,
    assignee_uids: Option<Vec<String>>,
    watcher_uids: Option<Vec<String>>,
    tag_names: Option<Vec<String>>,
    #[serde(default, deserialize_with = "deserialize_opt_nullable")]
    start_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_opt_nullable")]
    due_date: Option<Option<String>>,
    sort_order: Option<i64>,
}

async fn update_task(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpdateTaskBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .update_task(
            &project_uid,
            &active.user_uid,
            &task_uid,
            UpdateTaskInput {
                list_uid: body.list_uid,
                parent_task_uid: body.parent_task_uid,
                milestone_uid: body.milestone_uid,
                title: body.title,
                description: body.description,
                priority: body.priority,
                assignee_uid: body.assignee_uid,
                assignee_uids: body.assignee_uids,
                watcher_uids: body.watcher_uids,
                tag_names: body.tag_names,
                start_date: body.start_date,
                due_date: body.due_date,
                sort_order: body.sort_order,
            },
        )
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

async fn delete_task(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .delete_task(&project_uid, &active.user_uid, &task_uid)
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_task_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct TransitionStatusBody {
    status: String,
    blocked_reason: Option<String>,
    blocked_next_step: Option<String>,
}

async fn transition_status(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<TransitionStatusBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .transition_status(
            &project_uid,
            &active.user_uid,
            &task_uid,
            &body.status,
            body.blocked_reason,
            body.blocked_next_step,
        )
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

async fn cancel_task(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .cancel_task(&project_uid, &active.user_uid, &task_uid)
        .await
    {
        Ok(rec) => {
            if rec.assignee_kind.as_deref() == Some("human")
                && let Some(ref auid) = rec.assignee_uid
            {
                let _ = svc
                    .notifications
                    .notify(NotifyInput {
                        recipient_uid: auid.clone(),
                        project_uid: Some(project_uid.clone()),
                        kind: "cancel".to_owned(),
                        resource_type: "task".to_owned(),
                        resource_uid: rec.task_uid.clone(),
                        actor_uid: active.user_uid.clone(),
                        title: rec.title.clone(),
                        detail: "task_cancelled".to_owned(),
                    })
                    .await;
            }
            with_private_headers((StatusCode::OK, Json(rec)).into_response())
        }
        Err(e) => map_task_err(&e, rid),
    }
}

#[derive(Debug, Deserialize, Default)]
struct RestoreTaskBody {
    today_date: Option<String>,
}

async fn restore_cancelled_task(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<RestoreTaskBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .restore_cancelled_task(&project_uid, &active.user_uid, &task_uid, body.today_date)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct RemindersQuery {
    through: Option<String>,
}

async fn list_due_reminders(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    Query(q): Query<RemindersQuery>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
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
        Ok(a) => a,
        Err(r) => return r,
    };
    match svc
        .tasks
        .list_due_reminders(&project_uid, &active.user_uid, q.through)
        .await
    {
        Ok(tasks) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "tasks": tasks }))).into_response(),
        ),
        Err(e) => map_task_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct DependencyBody {
    depends_on_task_uid: String,
}

async fn add_dependency(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<DependencyBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .add_dependency(
            &project_uid,
            &active.user_uid,
            &task_uid,
            &body.depends_on_task_uid,
        )
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

async fn remove_dependency(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<DependencyBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .remove_dependency(
            &project_uid,
            &active.user_uid,
            &task_uid,
            &body.depends_on_task_uid,
        )
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

async fn batch_update_tasks(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<BatchTaskInput>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    let requested_uids = body.task_uids.clone();
    match svc
        .tasks
        .batch_update_tasks(&project_uid, &active.user_uid, body)
        .await
    {
        Ok(res) => {
            let mut items: Vec<BatchActivityItem> = res
                .updated_task_uids
                .iter()
                .map(|uid| BatchActivityItem {
                    resource_uid: uid.clone(),
                    outcome: "ok".to_owned(),
                    detail: res.op.clone(),
                    version: 0,
                })
                .collect();
            for uid in &requested_uids {
                if !res.updated_task_uids.contains(uid) {
                    items.push(BatchActivityItem {
                        resource_uid: uid.clone(),
                        outcome: "failed".to_owned(),
                        detail: "skipped_or_not_found".to_owned(),
                        version: 0,
                    });
                }
            }
            let _ = svc
                .activity
                .record(RecordActivityInput {
                    project_uid: project_uid.clone(),
                    actor_uid: active.user_uid.clone(),
                    actor_kind: "human".to_owned(),
                    channel: "web".to_owned(),
                    action: "task.batch_updated".to_owned(),
                    resource_type: "task_batch".to_owned(),
                    resource_uid: res.batch_uid.clone(),
                    resource_version: 1,
                    summary: format!("batch:{}", res.op),
                    batch_uid: Some(res.batch_uid.clone()),
                    batch_success_count: res.updated_count as i64,
                    batch_failed_count: res.skipped_count as i64,
                    batch_items: items,
                })
                .await;
            with_private_headers((StatusCode::OK, Json(res)).into_response())
        }
        Err(e) => map_task_err(&e, rid),
    }
}

async fn undo_batch(
    State(state): State<WebState>,
    Path((project_uid, batch_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .undo_batch(&project_uid, &active.user_uid, &batch_uid)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

async fn list_recurrences(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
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
        Ok(a) => a,
        Err(r) => return r,
    };
    match svc
        .tasks
        .list_recurrences(&project_uid, &active.user_uid)
        .await
    {
        Ok(series) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "series": series })),
            )
                .into_response(),
        ),
        Err(e) => map_task_err(&e, rid),
    }
}

async fn create_recurrence(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateRecurrenceInput>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .create_recurrence(&project_uid, &active.user_uid, body)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

async fn update_recurrence(
    State(state): State<WebState>,
    Path((project_uid, series_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<UpdateRecurrenceInput>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .update_recurrence(&project_uid, &active.user_uid, &series_uid, body)
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

async fn skip_recurrence_once(
    State(state): State<WebState>,
    Path((project_uid, series_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .skip_recurrence_once(&project_uid, &active.user_uid, &series_uid)
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

async fn end_recurrence(
    State(state): State<WebState>,
    Path((project_uid, series_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .end_recurrence(&project_uid, &active.user_uid, &series_uid)
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

#[derive(Debug, Deserialize, Default)]
struct RunRecurrenceBody {
    as_of_date: Option<String>,
}

async fn run_due_recurrences(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<RunRecurrenceBody>,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) =
        match require_active_session(&state, &svc, &jar, &headers, &extensions, true, false, &rid)
            .await
        {
            Ok(a) => a,
            Err(r) => return r,
        };
    match svc
        .tasks
        .run_due_recurrences(&project_uid, &active.user_uid, body.as_of_date)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_task_err(&e, rid),
    }
}

async fn list_task_record_links(
    State(state): State<WebState>,
    Path((project_uid, task_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let rid = request_id(&headers);
    let svc = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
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
        Ok(a) => a,
        Err(r) => return r,
    };
    let actor = ActorContext {
        user_id: active.user_id,
        actor_uid: active.user_uid,
        actor_kind: "human".to_owned(),
    };
    match svc
        .table_views
        .list_records_for_task(&project_uid, &task_uid, &actor)
        .await
    {
        Ok(links) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "links": links }))).into_response(),
        ),
        Err(e) => map_table_view_err(e, &rid),
    }
}

pub fn task_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/tasks/workspace",
            get(get_workspace),
        )
        .route(
            "/api/v1/projects/{project_uid}/tasks/reminders",
            get(list_due_reminders),
        )
        .route(
            "/api/v1/projects/{project_uid}/tasks/batch",
            post(batch_update_tasks),
        )
        .route(
            "/api/v1/projects/{project_uid}/tasks/batch/{batch_uid}/undo",
            post(undo_batch),
        )
        .route(
            "/api/v1/projects/{project_uid}/recurrences",
            get(list_recurrences).post(create_recurrence),
        )
        .route(
            "/api/v1/projects/{project_uid}/recurrences/run",
            post(run_due_recurrences),
        )
        .route(
            "/api/v1/projects/{project_uid}/recurrences/{series_uid}",
            post(update_recurrence),
        )
        .route(
            "/api/v1/projects/{project_uid}/recurrences/{series_uid}/skip",
            post(skip_recurrence_once),
        )
        .route(
            "/api/v1/projects/{project_uid}/recurrences/{series_uid}/end",
            post(end_recurrence),
        )
        .route(
            "/api/v1/projects/{project_uid}/task-lists",
            post(create_list),
        )
        .route(
            "/api/v1/projects/{project_uid}/task-lists/{list_uid}",
            post(update_list),
        )
        .route(
            "/api/v1/projects/{project_uid}/task-lists/{list_uid}/delete",
            post(delete_list),
        )
        .route(
            "/api/v1/projects/{project_uid}/milestones",
            post(create_milestone),
        )
        .route(
            "/api/v1/projects/{project_uid}/milestones/{milestone_uid}",
            post(update_milestone),
        )
        .route(
            "/api/v1/projects/{project_uid}/tasks",
            get(get_workspace).post(create_task),
        )
        .route(
            "/api/v1/projects/{project_uid}/tasks/{task_uid}",
            get(get_task).post(update_task),
        )
        .route(
            "/api/v1/projects/{project_uid}/tasks/{task_uid}/delete",
            post(delete_task),
        )
        .route(
            "/api/v1/projects/{project_uid}/tasks/{task_uid}/status",
            post(transition_status),
        )
        .route(
            "/api/v1/projects/{project_uid}/tasks/{task_uid}/cancel",
            post(cancel_task),
        )
        .route(
            "/api/v1/projects/{project_uid}/tasks/{task_uid}/restore",
            post(restore_cancelled_task),
        )
        .route(
            "/api/v1/projects/{project_uid}/tasks/{task_uid}/dependencies",
            post(add_dependency),
        )
        .route(
            "/api/v1/projects/{project_uid}/tasks/{task_uid}/dependencies/remove",
            post(remove_dependency),
        )
        .route(
            "/api/v1/projects/{project_uid}/tasks/{task_uid}/record-links",
            get(list_task_record_links),
        )
}
