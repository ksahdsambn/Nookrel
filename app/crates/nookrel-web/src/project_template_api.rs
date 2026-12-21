//! Project Templates, Home Templates & Selective Project Copy HTTP API (T106):
//! - GET /api/v1/project-templates (6 built-in templates)
//! - POST /api/v1/projects/from-template
//! - GET/POST /api/v1/home-templates
//! - GET /api/v1/projects/{project_uid}/copy-options
//! - POST /api/v1/projects/{project_uid}/copy

use crate::auth_api::{api_err, request_id, require_active_session, require_services};
use crate::{WebState, with_private_headers};
use axum::extract::{Path, State};
use axum::http::{Extensions, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::cookie::CookieJar;
use nookrel_adapters::project_templates::{
    CopyProjectInput, CreateFromTemplateInput, ProjectTemplateService, TemplateError,
};
use serde::Deserialize;
use serde_json::json;

pub fn project_template_routes() -> Router<WebState> {
    Router::new()
        .route("/api/v1/project-templates", get(list_project_templates))
        .route(
            "/api/v1/projects/from-template",
            post(create_project_from_template),
        )
        .route(
            "/api/v1/home-templates",
            get(list_home_templates).post(save_home_template),
        )
        .route(
            "/api/v1/projects/{project_uid}/copy-options",
            get(get_project_copy_options),
        )
        .route("/api/v1/projects/{project_uid}/copy", post(copy_project))
}

#[derive(Debug, Deserialize)]
struct SaveHomeTemplateReq {
    source_project_uid: String,
    name: String,
    #[serde(default)]
    description: String,
}

fn map_tpl_err(err: TemplateError, rid: String) -> Response {
    match err {
        TemplateError::NotFound(m) => api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            m,
            rid,
        ),
        TemplateError::Forbidden(m) => api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            m,
            rid,
        ),
        TemplateError::InvalidInput(m) => api_err(
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "ui.state.error",
            m,
            rid,
        ),
        TemplateError::Db(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "ui.state.error",
            e.to_string(),
            rid,
        ),
        TemplateError::Sqlite(e) => api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "DB_ERROR",
            "ui.state.error",
            e.to_string(),
            rid,
        ),
    }
}

async fn list_project_templates(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let _ = match require_active_session(
        &state,
        &services,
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
    with_private_headers(
        (
            StatusCode::OK,
            Json(json!({ "templates": ProjectTemplateService::builtin_templates() })),
        )
            .into_response(),
    )
}

async fn create_project_from_template(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<CreateFromTemplateInput>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &services,
        &jar,
        &headers,
        &extensions,
        true,
        false,
        &rid,
    )
    .await
    {
        Ok(a) => a,
        Err(r) => return r,
    };
    match services
        .project_templates
        .create_from_template(active.user_id, &active.user_uid, &rid, body)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_tpl_err(e, rid),
    }
}

async fn list_home_templates(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &services,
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
    let is_admin = match services.search_index.is_root_admin(&active.user_uid).await {
        Ok(v) => v,
        Err(e) => {
            return api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "DB_ERROR",
                "ui.state.error",
                e.to_string(),
                rid,
            );
        }
    };
    match services
        .project_templates
        .list_home_templates(&active.user_uid, is_admin)
        .await
    {
        Ok(templates) => with_private_headers(
            (StatusCode::OK, Json(json!({ "templates": templates }))).into_response(),
        ),
        Err(e) => map_tpl_err(e, rid),
    }
}

async fn save_home_template(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Json(body): Json<SaveHomeTemplateReq>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &services,
        &jar,
        &headers,
        &extensions,
        true,
        false,
        &rid,
    )
    .await
    {
        Ok(a) => a,
        Err(r) => return r,
    };
    // Verify caller has access to source project and is project_admin or root_admin
    let proj = match services
        .projects
        .get_visible_project(active.user_id, &active.user_uid, &body.source_project_uid)
        .await
    {
        Ok(p) => p,
        Err(_) => {
            return api_err(
                StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "ui.state.not_found",
                "source project not found",
                rid,
            );
        }
    };
    let is_admin = services
        .search_index
        .is_root_admin(&active.user_uid)
        .await
        .unwrap_or(false);
    if !is_admin && proj.my_role != "project_admin" {
        return api_err(
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "auth.error.forbidden",
            "only project administrators can save home templates",
            rid,
        );
    }
    match services
        .project_templates
        .save_home_template(
            &active.user_uid,
            &body.source_project_uid,
            &body.name,
            &body.description,
        )
        .await
    {
        Ok(tpl) => with_private_headers(
            (StatusCode::CREATED, Json(json!({ "template": tpl }))).into_response(),
        ),
        Err(e) => map_tpl_err(e, rid),
    }
}

async fn get_project_copy_options(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &services,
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
    if services
        .projects
        .get_project_home(active.user_id, &active.user_uid, &project_uid)
        .await
        .is_err()
    {
        return api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            "source project not found",
            rid,
        );
    }
    match services
        .project_templates
        .get_copy_options(&project_uid)
        .await
    {
        Ok(opts) => with_private_headers((StatusCode::OK, Json(opts)).into_response()),
        Err(e) => map_tpl_err(e, rid),
    }
}

async fn copy_project(
    State(state): State<WebState>,
    jar: CookieJar,
    headers: HeaderMap,
    extensions: Extensions,
    Path(project_uid): Path<String>,
    Json(body): Json<CopyProjectInput>,
) -> Response {
    let rid = request_id(&headers);
    let services = match require_services(&state, &rid) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let (active, _, _) = match require_active_session(
        &state,
        &services,
        &jar,
        &headers,
        &extensions,
        true,
        false,
        &rid,
    )
    .await
    {
        Ok(a) => a,
        Err(r) => return r,
    };
    if services
        .projects
        .get_project_home(active.user_id, &active.user_uid, &project_uid)
        .await
        .is_err()
    {
        return api_err(
            StatusCode::NOT_FOUND,
            "NOT_FOUND",
            "ui.state.not_found",
            "source project not found",
            rid,
        );
    }
    match services
        .project_templates
        .copy_project(active.user_id, &active.user_uid, &rid, &project_uid, body)
        .await
    {
        Ok(res) => with_private_headers((StatusCode::CREATED, Json(res)).into_response()),
        Err(e) => map_tpl_err(e, rid),
    }
}
