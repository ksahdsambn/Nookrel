use axum::body::Body;
use axum::http::{Request, StatusCode};
use nookrel_web::build_router;
use tower::ServiceExt as _;

#[tokio::test]
async fn health_live_returns_ok_with_default_zh_cn() {
    let app = build_router();
    let req = Request::builder()
        .uri("/health/live")
        .body(Body::empty())
        .expect("valid request");
    let resp = app.oneshot(req).await.expect("infallible router");
    assert_eq!(resp.status(), StatusCode::OK);
}
