//! Logic for the persist web server.

use std::{sync::Arc, time::Duration};

use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::StatusCode,
    middleware::{self},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use tower_http::{timeout::TimeoutLayer, trace::TraceLayer};
use tracing::{Level, Span};
use uuid::Uuid;

use crate::service::{IntakeError, Intaker};
use crate::web::auth::auth;
use crate::{auth0::Auth0RequestJsonArray, web::get_ready};

/// Setup Persist server router
pub fn setup_persist_router(
    service: Arc<impl Intaker>,
    apikey: Option<Arc<String>>,
) -> axum::Router {
    Router::new()
        .route("/logs", post(post_persist_logs))
        .layer(middleware::from_fn_with_state(apikey, auth))
        .route("/ready", get(get_ready))
        .layer(
            // Adds a tracing layer so logged messages include a unique "request ID", also logs and times all server responses.
            TraceLayer::new_for_http()
                .make_span_with(|request: &Request<Body>| {
                    let request_id = Uuid::new_v4();

                    tracing::span!(
                        Level::INFO,
                        "http_request",
                        method = %request.method(),
                        uri = %request.uri(),
                        request_id = %request_id,
                    )
                })
                .on_request(|_request: &Request<_>, _span: &Span| {
                    tracing::debug!("started processing request")
                })
                .on_response(|response: &Response, latency: Duration, _span: &Span| {
                    tracing::info!(
                        status=%response.status(),
                        latency_ms=latency.as_millis(),
                    )
                }),
        )
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(30),
        ))
        .with_state(service)
}

/// Handler for POST requests with JSON payload giving logging events to be persisted.
async fn post_persist_logs(
    State(service): State<Arc<impl Intaker>>,
    Json(payload): Json<Auth0RequestJsonArray>,
) -> Result<StatusCode, IntakeError> {
    service.persist(payload).await?;
    Ok(StatusCode::OK)
}

impl IntoResponse for IntakeError {
    fn into_response(self) -> Response {
        let status_code = match self {
            IntakeError::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            IntakeError::StorageUnavailable => StatusCode::SERVICE_UNAVAILABLE,
        };
        status_code.into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::IntakeError;
    use axum::http;
    use serde_json::json;
    use tower::ServiceExt;

    /// Persister service for testing. Always returns whatever result we asked it to.
    #[derive(Debug, Clone)]
    pub struct ResultPersisterService(pub Result<(), IntakeError>);

    impl Intaker for ResultPersisterService {
        async fn persist(&self, _log_entries: Auth0RequestJsonArray) -> Result<(), IntakeError> {
            self.0
        }
    }

    #[tokio::test]
    async fn test_basic_post_logs_persist_service_success() {
        let service = ResultPersisterService(Ok(()));
        let app = setup_persist_router(Arc::new(service), None);

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .body(Body::from(
                        serde_json::to_vec(&json!([{"data": "some valid json"}])).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_post_logs_invalid_json_error() {
        let service = ResultPersisterService(Ok(()));
        let app = setup_persist_router(Arc::new(service), None);

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .body(Body::from(",,,this is not valid JSON,,,"))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_post_logs_internal_service_error() {
        let service = ResultPersisterService(Err(IntakeError::Internal));

        let app = setup_persist_router(Arc::new(service), None);

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .body(Body::from(
                        serde_json::to_vec(&json!([{"data": "some valid json"}])).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn test_post_logs_unavailable_service_error() {
        let service = ResultPersisterService(Err(IntakeError::StorageUnavailable));

        let app = setup_persist_router(Arc::new(service), None);

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .body(Body::from(
                        serde_json::to_vec(&json!([{"data": "some valid json"}])).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn test_logs_route_rejects_bad_apikey() {
        let service = ResultPersisterService(Ok(()));
        let apikey = String::from("ThisIsAnApiKey");
        let app = setup_persist_router(Arc::new(service), Some(Arc::new(apikey)));

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .header("x-apikey", "notTheCorrectApiKey")
                    .body(Body::from(
                        serde_json::to_vec(&json!([{"data": "some valid json"}])).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_logs_route_rejects_missing_apikey() {
        let service = ResultPersisterService(Ok(()));
        let apikey = String::from("ThisIsAnApiKey");
        let app = setup_persist_router(Arc::new(service), Some(Arc::new(apikey)));

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .body(Body::from(
                        serde_json::to_vec(&json!([{"data": "some valid json"}])).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_logs_route_accepts_good_apikey() {
        let service = ResultPersisterService(Ok(()));
        let apikey = String::from("ThisIsAnApiKey");
        let app = setup_persist_router(Arc::new(service), Some(Arc::new(apikey.clone())));

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .header("x-apikey", apikey.clone())
                    .body(Body::from(
                        serde_json::to_vec(&json!([{"data": "some valid json"}])).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_ready_endpoint_basics() {
        let service = ResultPersisterService(Ok(()));
        let app = setup_persist_router(Arc::new(service), None);

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::GET)
                    .uri("/ready")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_ready_endpoint_unprotected_by_apikey() {
        let service = ResultPersisterService(Ok(()));
        let apikey = String::from("ThisIsAnApiKey");
        let app = setup_persist_router(Arc::new(service), Some(Arc::new(apikey.clone())));

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::GET)
                    .uri("/ready")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }
}
