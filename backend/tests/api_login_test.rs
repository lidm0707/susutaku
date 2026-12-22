//! Default-deny login on the API: every `/api/` route needs a bearer token
//! unless it is in `OPEN_ROUTES`. Live Postgres (users + sessions).

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::routing::{get, post};
use backend::api::{OPEN_ROUTES, with_login};
use backend::infra::postgres::Store;
use task_rs::{NewUser, Role};
use tower::ServiceExt;

const LOCKED_ROUTE: &str = "/api/manager/agents/a/run";
const OPEN_ROUTE: &str = "/api/health";
const NOT_API_ROUTE: &str = "/index.html";
const PASSWORD: &str = "s3cret-password";

fn unique_name(tag: &str) -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    format!("{tag}_{nanos}")
}

async fn store() -> Arc<Store> {
    Arc::new(Store::connect(Store::default_url()).await.expect("connect"))
}

fn app(store: Arc<Store>) -> Router {
    let ok = || async { "ok" };
    with_login(
        Router::new()
            .route(LOCKED_ROUTE, post(ok))
            .route(OPEN_ROUTE, get(ok))
            .route(NOT_API_ROUTE, get(ok)),
        store,
    )
}

async fn status(app: Router, method: &str, path: &str, token: Option<&str>) -> StatusCode {
    let mut req = Request::builder().method(method).uri(path);
    if let Some(t) = token {
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    app.oneshot(req.body(Body::empty()).expect("request"))
        .await
        .expect("response")
        .status()
}

#[tokio::test]
async fn a_locked_route_needs_a_valid_token() {
    let store = store().await;
    let username = unique_name("login_layer");
    store
        .create_user(&NewUser {
            username: &username,
            password: PASSWORD,
            role: Role::Viewer,
        })
        .await
        .expect("create user");
    let token = store
        .login(&username, PASSWORD)
        .await
        .expect("login")
        .expect("token");
    let app = app(store);

    assert_eq!(
        status(app.clone(), "POST", LOCKED_ROUTE, None).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(app.clone(), "POST", LOCKED_ROUTE, Some("not-a-token")).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(app, "POST", LOCKED_ROUTE, Some(&token)).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn open_routes_and_non_api_paths_need_no_token() {
    let app = app(store().await);
    assert!(OPEN_ROUTES.contains(&OPEN_ROUTE));
    assert_eq!(
        status(app.clone(), "GET", OPEN_ROUTE, None).await,
        StatusCode::OK
    );
    assert_eq!(
        status(app, "GET", NOT_API_ROUTE, None).await,
        StatusCode::OK
    );
}

#[test]
fn the_open_list_stays_small() {
    // Adding a route here makes it public: each one must check its own credential.
    assert!(!OPEN_ROUTES.contains(&LOCKED_ROUTE));
    assert!(OPEN_ROUTES.len() <= 7, "{OPEN_ROUTES:?}");
}
