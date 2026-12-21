//! HTTP routes for reusable comments, replies, mentions, edit/delete, watch, and location anchors (T043+).

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, Query, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::comments::{CommentError, CreateCommentInput};
use nookrel_adapters::notifications::NotifyInput;
use serde::Deserialize;

fn map_comment_err(e: &CommentError, rid: String) -> Response {
    match e {
        CommentError::Forbidden => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            e.to_string(),
            rid,
        ),
        CommentError::NotFound => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            e.to_string(),
            rid,
        ),
        CommentError::ArchivedReadOnly => api_err(
            StatusCode::CONFLICT,
            "ARCHIVED_READ_ONLY",
            "ui.state.readonly",
            e.to_string(),
            rid,
        ),
        CommentError::CrossProjectMention => api_err(
            StatusCode::BAD_REQUEST,
            "CROSS_PROJECT_MENTION",
            "comment.error.cross_project_mention",
            e.to_string(),
            rid,
        ),
        CommentError::InvalidInput(msg) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "auth.error.invalid_input",
            msg.clone(),
            rid,
        ),
        CommentError::Db(msg) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "INTERNAL_ERROR",
            "system.error.internal",
            msg.clone(),
            rid,
        ),
    }
}

#[derive(Debug, Deserialize)]
struct ThreadQuery {
    resource_type: String,
    resource_uid: String,
}

async fn list_thread(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    Query(q): Query<ThreadQuery>,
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
        .comments
        .list_thread(
            &project_uid,
            &active.user_uid,
            &q.resource_type,
            &q.resource_uid,
        )
        .await
    {
        Ok(res) => with_private_headers((StatusCode::OK, Json(res)).into_response()),
        Err(e) => map_comment_err(&e, rid),
    }
}

async fn create_comment(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<CreateCommentInput>,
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
        .comments
        .create_comment(&project_uid, &active.user_uid, body)
        .await
    {
        Ok(rec) => {
            for muid in &rec.mentioned_uids {
                let _ = svc
                    .notifications
                    .notify(NotifyInput {
                        recipient_uid: muid.clone(),
                        project_uid: Some(project_uid.clone()),
                        kind: "mention".to_owned(),
                        resource_type: rec.resource_type.clone(),
                        resource_uid: rec.resource_uid.clone(),
                        actor_uid: active.user_uid.clone(),
                        title: rec.body.chars().take(80).collect(),
                        detail: rec.comment_uid.clone(),
                    })
                    .await;
            }
            if let Some(ref puid) = rec.parent_comment_uid
                && let Ok(thread) = svc
                    .comments
                    .list_thread(
                        &project_uid,
                        &active.user_uid,
                        &rec.resource_type,
                        &rec.resource_uid,
                    )
                    .await
                && let Some(parent) = thread.comments.iter().find(|c| &c.comment_uid == puid)
            {
                let _ = svc
                    .notifications
                    .notify(NotifyInput {
                        recipient_uid: parent.author_uid.clone(),
                        project_uid: Some(project_uid.clone()),
                        kind: "reply".to_owned(),
                        resource_type: rec.resource_type.clone(),
                        resource_uid: rec.resource_uid.clone(),
                        actor_uid: active.user_uid.clone(),
                        title: rec.body.chars().take(80).collect(),
                        detail: rec.comment_uid.clone(),
                    })
                    .await;
            }
            with_private_headers((StatusCode::CREATED, Json(rec)).into_response())
        }
        Err(e) => map_comment_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct EditCommentBody {
    body: String,
    #[serde(default)]
    mention_uids: Vec<String>,
}

async fn edit_comment(
    State(state): State<WebState>,
    Path((project_uid, comment_uid)): Path<(String, String)>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<EditCommentBody>,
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
        .comments
        .edit_comment(
            &project_uid,
            &active.user_uid,
            &comment_uid,
            body.body,
            body.mention_uids,
        )
        .await
    {
        Ok(rec) => with_private_headers((StatusCode::OK, Json(rec)).into_response()),
        Err(e) => map_comment_err(&e, rid),
    }
}

async fn delete_comment(
    State(state): State<WebState>,
    Path((project_uid, comment_uid)): Path<(String, String)>,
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
        .comments
        .delete_comment(&project_uid, &active.user_uid, &comment_uid)
        .await
    {
        Ok(()) => with_private_headers(
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        ),
        Err(e) => map_comment_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct InvalidateAnchorBody {
    resource_type: String,
    resource_uid: String,
    anchor_ref: String,
    #[serde(default)]
    reason: String,
}

async fn invalidate_anchor(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<InvalidateAnchorBody>,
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
        .comments
        .invalidate_anchor(
            &project_uid,
            &active.user_uid,
            &body.resource_type,
            &body.resource_uid,
            &body.anchor_ref,
            &body.reason,
        )
        .await
    {
        Ok(count) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "invalidated_count": count })),
            )
                .into_response(),
        ),
        Err(e) => map_comment_err(&e, rid),
    }
}

#[derive(Debug, Deserialize)]
struct WatchBody {
    resource_type: String,
    resource_uid: String,
    watch: bool,
}

async fn set_watch(
    State(state): State<WebState>,
    Path(project_uid): Path<String>,
    jar: CookieJar,
    extensions: Extensions,
    headers: HeaderMap,
    Json(body): Json<WatchBody>,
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
        .comments
        .set_watch(
            &project_uid,
            &active.user_uid,
            &body.resource_type,
            &body.resource_uid,
            body.watch,
        )
        .await
    {
        Ok(watching) => with_private_headers(
            (
                StatusCode::OK,
                Json(serde_json::json!({ "watching": watching })),
            )
                .into_response(),
        ),
        Err(e) => map_comment_err(&e, rid),
    }
}

pub fn comment_routes() -> Router<WebState> {
    Router::new()
        .route(
            "/api/v1/projects/{project_uid}/comments",
            get(list_thread).post(create_comment),
        )
        .route(
            "/api/v1/projects/{project_uid}/comments/{comment_uid}",
            post(edit_comment),
        )
        .route(
            "/api/v1/projects/{project_uid}/comments/{comment_uid}/delete",
            post(delete_comment),
        )
        .route(
            "/api/v1/projects/{project_uid}/comments/anchors/invalidate",
            post(invalidate_anchor),
        )
        .route("/api/v1/projects/{project_uid}/watch", post(set_watch))
}
