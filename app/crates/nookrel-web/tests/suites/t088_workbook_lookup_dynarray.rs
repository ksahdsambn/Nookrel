//! T088 integration tests: Direct-entry verification of ALL 12 pre & post cells
//! from T081 `ref_02_lookup_dynarray` (XLOOKUP hit/miss/reverse, VLOOKUP hit/miss,
//! INDEX/MATCH hit/err, cross-sheet named ranges, FILTER, SORT, UNIQUE, SEQUENCE,
//! spill output persistence, and #SPILL! blocker conflict + resolution).

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use nookrel_adapters::db::DbPool;
use nookrel_web::auth_api::AppServices;
use nookrel_web::{WebState, build_router_with_state};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let mut p = std::env::temp_dir();
        let mut buf = [0u8; 6];
        let _ = nookrel_adapters::fill_random(&mut buf);
        let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
        p.push(format!("nookrel-{tag}-{hex}"));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn make_app() -> (axum::Router, TempDirGuard) {
    let tmp = TempDirGuard::new("t088");
    let pool = DbPool::open(&tmp.0.join("nookrel.sqlite"), 2, 32).unwrap();
    let services = Arc::new(
        AppServices::new(
            pool,
            &tmp.0,
            Some("init-tok-t088"),
            false,
            Some("http://localhost:8080".to_owned()),
            None,
        )
        .await
        .unwrap(),
    );
    (
        build_router_with_state(WebState {
            services: Some(services),
            ..WebState::default()
        }),
        tmp,
    )
}

async fn json_req(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, Vec<String>) {
    let mut b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::ORIGIN, "http://localhost:8080");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(tok) = csrf {
        b = b.header("x-csrf-token", tok);
    }
    let req = if let Some(v) = body {
        b = b.header(header::CONTENT_TYPE, "application/json");
        b.body(Body::from(v.to_string())).unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    };
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let cookies: Vec<String> = resp
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok().map(str::to_owned))
        .collect();
    let bytes = to_bytes(resp.into_body(), 4 * 1024 * 1024).await.unwrap();
    let val = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, val, cookies)
}

fn cookie_header(set_cookies: &[String]) -> String {
    set_cookies
        .iter()
        .filter_map(|c| c.split(';').next())
        .collect::<Vec<_>>()
        .join("; ")
}

#[tokio::test]
async fn t088_ref_02_lookup_dynarray_full_http_roundtrip() {
    let (app, _guard) = make_app().await;
    let (st, _, _) = json_req(
        &app,
        "POST",
        "/api/v1/auth/setup",
        None,
        None,
        Some(json!({
            "init_token": "init-tok-t088",
            "team_name": "T088 Team",
            "admin_username": "admin88",
            "admin_password": "StrongPassword!1234"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);

    let (st, lval, cookies) = json_req(
        &app,
        "POST",
        "/api/v1/auth/login",
        None,
        None,
        Some(json!({ "identifier": "admin88", "password": "StrongPassword!1234" })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cookie = cookie_header(&cookies);
    let csrf = lval["csrf_token"].as_str().unwrap().to_owned();

    let (st, pval, _) = json_req(
        &app,
        "POST",
        "/api/v1/projects",
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "LookupDyn Project" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let puid = pval["project"]["project_uid"].as_str().unwrap().to_owned();

    let (st, wbv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "ref_02_lookup_dynarray" })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let wb_uid = wbv["workbook"]["workbook_uid"].as_str().unwrap().to_owned();
    let s1_uid = wbv["workbook"]["sheets"][0]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    let (st, lv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/lease"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let lease = lv["lease"]["lease_token"].as_str().unwrap().to_owned();

    // Rename Sheet1 -> Catalog, add LookupDyn
    let (st, _, _) = json_req(
        &app,
        "PATCH",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets/{s1_uid}"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "Catalog", "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, add_v, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/sheets"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({ "name": "LookupDyn", "lease_token": lease })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let s2_uid = add_v["workbook"]["sheets"][1]["sheet_uid"]
        .as_str()
        .unwrap()
        .to_owned();

    // Define cross-sheet named ranges
    for (name, expr) in [
        ("SkuCodes", "=Catalog!$A$2:$A$6"),
        ("SkuNames", "=Catalog!$B$2:$B$6"),
        ("SkuPrices", "=Catalog!$C$2:$C$6"),
        ("CatalogTable", "=Catalog!$A$2:$C$6"),
    ] {
        let (st, _, _) = json_req(
            &app,
            "PUT",
            &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/named-ranges"),
            Some(&cookie),
            Some(&csrf),
            Some(json!({ "name": name, "ref_expr": expr, "lease_token": lease })),
        )
        .await;
        assert_eq!(st, StatusCode::OK);
    }

    let (st, cur_wb, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ver = cur_wb["workbook"]["current_version"].as_i64().unwrap();

    // Populate Catalog + LookupDyn (including M3 BLOCKER)
    let (st, pv, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": ver,
            "lease_token": lease,
            "patches": [
                { "sheet_uid": s1_uid, "row": 1, "col": 0, "input": "A100" },
                { "sheet_uid": s1_uid, "row": 1, "col": 1, "input": "服务器节点" },
                { "sheet_uid": s1_uid, "row": 1, "col": 2, "input": "120" },
                { "sheet_uid": s1_uid, "row": 2, "col": 0, "input": "B200" },
                { "sheet_uid": s1_uid, "row": 2, "col": 1, "input": "对象存储" },
                { "sheet_uid": s1_uid, "row": 2, "col": 2, "input": "45.5" },
                { "sheet_uid": s1_uid, "row": 3, "col": 0, "input": "C300" },
                { "sheet_uid": s1_uid, "row": 3, "col": 1, "input": "带宽包" },
                { "sheet_uid": s1_uid, "row": 3, "col": 2, "input": "88" },
                { "sheet_uid": s1_uid, "row": 4, "col": 0, "input": "D400" },
                { "sheet_uid": s1_uid, "row": 4, "col": 1, "input": "对象存储" },
                { "sheet_uid": s1_uid, "row": 4, "col": 2, "input": "45.5" },
                { "sheet_uid": s1_uid, "row": 5, "col": 0, "input": "E500" },
                { "sheet_uid": s1_uid, "row": 5, "col": 1, "input": "备份空间" },
                { "sheet_uid": s1_uid, "row": 5, "col": 2, "input": "30" },
                { "sheet_uid": s2_uid, "row": 1, "col": 1, "input": "=XLOOKUP(\"C300\",SkuCodes,SkuPrices,\"MISSING\")" },
                { "sheet_uid": s2_uid, "row": 2, "col": 1, "input": "=XLOOKUP(\"Z999\",SkuCodes,SkuPrices,\"MISSING\")" },
                { "sheet_uid": s2_uid, "row": 3, "col": 1, "input": "=XLOOKUP(\"对象存储\",SkuNames,SkuCodes,\"NONE\",0,-1)" },
                { "sheet_uid": s2_uid, "row": 4, "col": 1, "input": "=VLOOKUP(\"B200\",CatalogTable,3,FALSE)" },
                { "sheet_uid": s2_uid, "row": 5, "col": 1, "input": "=VLOOKUP(\"Z999\",CatalogTable,3,FALSE)" },
                { "sheet_uid": s2_uid, "row": 6, "col": 1, "input": "=INDEX(SkuNames,MATCH(\"E500\",SkuCodes,0))" },
                { "sheet_uid": s2_uid, "row": 7, "col": 1, "input": "=INDEX(SkuNames,MATCH(\"Z999\",SkuCodes,0))" },
                { "sheet_uid": s2_uid, "row": 1, "col": 3, "input": "=FILTER(SkuCodes,SkuPrices>=50,\"EMPTY\")" },
                { "sheet_uid": s2_uid, "row": 1, "col": 5, "input": "=SORT(SkuPrices,1,-1)" },
                { "sheet_uid": s2_uid, "row": 1, "col": 7, "input": "=UNIQUE(SkuNames)" },
                { "sheet_uid": s2_uid, "row": 1, "col": 9, "input": "=SEQUENCE(3,2,10,5)" },
                { "sheet_uid": s2_uid, "row": 1, "col": 12, "input": "=SEQUENCE(3,1,1,1)" },
                { "sheet_uid": s2_uid, "row": 2, "col": 12, "input": "BLOCKER" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch pre: {pv}");
    let ver2 = pv["result"]["version"].as_i64().unwrap();

    let (st, ch_pre, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={s2_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let c = &ch_pre["chunks"][0]["cells"];
    assert_eq!(c["1,1"]["display_text"], "88");
    assert_eq!(c["2,1"]["display_text"], "MISSING");
    assert_eq!(c["3,1"]["display_text"], "D400");
    assert_eq!(c["4,1"]["display_text"], "45.5");
    assert_eq!(c["5,1"]["display_text"], "#N/A");
    assert_eq!(c["6,1"]["display_text"], "备份空间");
    assert_eq!(c["7,1"]["display_text"], "#N/A");
    assert_eq!(c["1,3"]["display_text"], "A100");
    assert_eq!(c["2,3"]["display_text"], "C300");
    assert_eq!(c["1,5"]["display_text"], "120");
    assert_eq!(c["5,5"]["display_text"], "30");
    assert_eq!(c["1,7"]["display_text"], "服务器节点");
    assert_eq!(c["4,7"]["display_text"], "备份空间");
    assert_eq!(c["1,9"]["display_text"], "10");
    assert_eq!(c["3,10"]["display_text"], "35");
    assert_eq!(c["1,12"]["display_text"], "#SPILL!");

    // Mutate: Catalog!C5 -> 99, clear M3 BLOCKER
    let (st, pv2, _) = json_req(
        &app,
        "POST",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/cells"),
        Some(&cookie),
        Some(&csrf),
        Some(json!({
            "expected_version": ver2,
            "lease_token": lease,
            "patches": [
                { "sheet_uid": s1_uid, "row": 4, "col": 2, "input": "99" },
                { "sheet_uid": s2_uid, "row": 2, "col": 12, "input": "" }
            ]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "patch post: {pv2}");

    let (st, ch_post, _) = json_req(
        &app,
        "GET",
        &format!("/api/v1/projects/{puid}/workbooks/{wb_uid}/chunks?sheet_uid={s2_uid}"),
        Some(&cookie),
        None,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let cp = &ch_post["chunks"][0]["cells"];
    assert_eq!(cp["3,3"]["display_text"], "D400");
    assert_eq!(cp["2,5"]["display_text"], "99");
    assert_eq!(cp["1,12"]["display_text"], "1");
    assert_eq!(cp["2,12"]["display_text"], "2");
    assert_eq!(cp["3,12"]["display_text"], "3");
    assert_eq!(cp["2,12"]["spilled_from"], "M2");
}
