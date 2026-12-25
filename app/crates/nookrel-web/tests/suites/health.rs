use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use nookrel_web::{WebState, build_router, build_router_with_state, generated_assets};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tower::ServiceExt as _;

#[tokio::test]
async fn health_live_and_ready_are_private_no_store() {
    let ready = Arc::new(AtomicBool::new(true));
    let app = build_router_with_state(WebState {
        ready: ready.clone(),
        trusted_proxies: Arc::new(Vec::new()),
        readiness_probe: None,
        services: None,
        allow_test_fault_injection: false,
    });

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/health/live")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap(),
        "private, no-store, max-age=0"
    );

    let r_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/health/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ok.status(), StatusCode::OK);

    // Flip readiness off -> 503
    ready.store(false, Ordering::Release);
    let r_down = app
        .oneshot(
            Request::builder()
                .uri("/health/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_down.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn compression_negotiation_and_deep_link_fallback() {
    let app = build_router();

    // Brotli preferred on deep link
    let resp_br = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/projects/demo/tasks")
                .header(header::ACCEPT_ENCODING, "gzip, br")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_br.status(), StatusCode::OK);
    assert_eq!(
        resp_br
            .headers()
            .get(header::CONTENT_ENCODING)
            .unwrap()
            .to_str()
            .unwrap(),
        "br"
    );
    assert_eq!(
        resp_br
            .headers()
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap(),
        "no-cache"
    );

    // q=0 disables Brotli and falls back to gzip
    let resp_q0 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/projects/demo/tasks")
                .header(header::ACCEPT_ENCODING, "br;q=0, gzip;q=0.8")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_q0.status(), StatusCode::OK);
    assert_eq!(
        resp_q0
            .headers()
            .get(header::CONTENT_ENCODING)
            .unwrap()
            .to_str()
            .unwrap(),
        "gzip"
    );

    // Gzip negotiation on fingerprinted asset
    let js_asset = generated_assets::ASSETS
        .iter()
        .find(|a| a.path.starts_with("/assets/index-") && a.path.ends_with(".js"))
        .expect("embedded index js");
    let resp_gz = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(js_asset.path)
                .header(header::ACCEPT_ENCODING, "gzip")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_gz.status(), StatusCode::OK);
    assert_eq!(
        resp_gz
            .headers()
            .get(header::CONTENT_ENCODING)
            .unwrap()
            .to_str()
            .unwrap(),
        "gzip"
    );
    assert!(
        resp_gz
            .headers()
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("immutable")
    );
}

#[tokio::test]
async fn internal_paths_are_unreachable_and_trusted_proxy_checked() {
    let trusted: IpAddr = "127.0.0.1".parse().unwrap();
    let app = build_router_with_state(WebState {
        ready: Arc::new(AtomicBool::new(true)),
        trusted_proxies: Arc::new(vec![trusted]),
        readiness_probe: None,
        services: None,
        allow_test_fault_injection: false,
    });

    for path in ["/internal", "/internal/metrics", "/api/v1/does-not-exist"] {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "path={path}");
        assert_eq!(
            resp.headers()
                .get(header::CACHE_CONTROL)
                .unwrap()
                .to_str()
                .unwrap(),
            "private, no-store, max-age=0"
        );
    }

    // POST /internal must also be 404 with private, no-store (not 405)
    let post_internal = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/internal")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_internal.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        post_internal
            .headers()
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap(),
        "private, no-store, max-age=0"
    );

    // Untrusted TCP peer spoofing X-Forwarded-Proto (and even x-nookrel-test-peer) is ignored
    let mut untrusted_req = Request::builder()
        .uri("/api/v1/meta")
        .header("x-forwarded-proto", "https")
        .header("x-nookrel-test-peer", "127.0.0.1")
        .body(Body::empty())
        .unwrap();
    untrusted_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([203, 0, 113, 10], 54321))));
    let untrusted = app.clone().oneshot(untrusted_req).await.unwrap();
    assert_eq!(untrusted.status(), StatusCode::OK);
    let body_bytes = axum::body::to_bytes(untrusted.into_body(), 65536)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&body_bytes).contains("\"effective_proto\":\"http\""));

    // Trusted proxy TCP peer honors X-Forwarded-Proto
    let mut trusted_req = Request::builder()
        .uri("/api/v1/meta")
        .header("x-forwarded-proto", "https")
        .body(Body::empty())
        .unwrap();
    trusted_req
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 54322))));
    let trusted_resp = app.oneshot(trusted_req).await.unwrap();
    assert_eq!(trusted_resp.status(), StatusCode::OK);
    let body_bytes2 = axum::body::to_bytes(trusted_resp.into_body(), 65536)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&body_bytes2).contains("\"effective_proto\":\"https\""));
}
