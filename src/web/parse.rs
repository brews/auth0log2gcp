//! Log for the parse app web server.

use std::{sync::Arc, time::Duration};

use anyhow::Context;
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer};
use serde_with::{DeserializeAs, serde_as};
use tokio::net::TcpListener;
use tower_http::{timeout::TimeoutLayer, trace::TraceLayer};
use tracing::{Level, Span, info};
use uuid::Uuid;

use crate::service::{IngestError, Ingester};
use crate::web::signal::shutdown_signal;
use crate::{auth0::Auth0RequestJsonArray, web::get_ready};

/// Application web server.
pub struct HttpParseServer {
    router: axum::Router,
    listener: TcpListener,
}

impl HttpParseServer {
    /// Construct HttpServer.
    ///
    /// # Panics
    /// This will panic if it is unable to format `host` and `port` into a valid network address, or if it is unable to bind to the address when called.
    pub async fn new(
        service: Arc<impl Ingester>,
        host: String,
        port: String,
    ) -> anyhow::Result<Self> {
        // TODO: `server_url` is more of an address spec. Should make it impossible to make a bad address spec.
        let server_url = format!("{host}:{port}");
        // TODO: Change method name or maybe *bind* the server to the address when it will be run. This is a bit heavier than just setting the configurations for everything.
        let listener = tokio::net::TcpListener::bind(server_url)
            .await
            .context("Could not bind server to the address and port")?;

        Ok(Self {
            router: setup_parse_router(service),
            listener,
        })
    }

    /// Run the web server.
    ///
    /// # Panics
    /// This will panic if unable to listen/serve network traffic with the given server configuration, or handle shutdown requests gracefully.
    pub async fn run(self) -> anyhow::Result<()> {
        info!("listening on {}", self.listener.local_addr().unwrap());
        axum::serve(self.listener, self.router)
            .with_graceful_shutdown(shutdown_signal())
            .await
            .context("error from running server")?;
        Ok(())
    }
}

/// Assemble parser web server router from various middle layers and endpoint handles.
fn setup_parse_router(service: Arc<impl Ingester>) -> axum::Router {
    // Keeping this as a separate function to make testing easier.
    Router::new()
        .route("/parse_logs", post(post_parse_logs))
        .route("/ready", get(get_ready))
        .layer(
            // Adds a tracing layer so logged messages include a unique "request ID", also logs and times all server responses.
            TraceLayer::new_for_http()
                .make_span_with(|request: &Request<Body>| {
                    let request_id = Uuid::new_v4();

                    tracing::span!(
                        Level::TRACE,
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

/// Handler for POST requests with JSON payload giving logging events to be digested.
async fn post_parse_logs(
    State(service): State<Arc<impl Ingester>>,
    Json(payload): Json<PubSubRequest>,
) -> Result<StatusCode, IngestError> {
    service.ingest(payload.message.data).await?;
    Ok(StatusCode::OK)
}

/// Request body recieved from PubSub subscription.
#[derive(Deserialize, PartialEq, Debug)]
struct PubSubRequest {
    message: PubSubMessage,
}

/// Data (base64 encoded) and metadata we expect in pubsub messages. Only the encoded data is needed here.
#[serde_as]
#[derive(Deserialize, PartialEq, Debug)]
struct PubSubMessage {
    #[serde_as(as = "Base64Json")]
    data: Auth0RequestJsonArray,
}

// /// A single logged event within Auth0's JSON request.
// pub struct PubSubRequestAuth0LogEntry(JsonObject);

/// PubSub message data will send JSON Objects encoded in Base64. This struct helps to deserialize/decode them to UTF-8 ``JsonObject``.
struct Base64Json;

// Wouldn't need to do this if the data was serde_json::Value, but it needs to be JSON objects to be put into logging service entry data payload.
impl<'de> DeserializeAs<'de, Auth0RequestJsonArray> for Base64Json {
    fn deserialize_as<D>(deserializer: D) -> Result<Auth0RequestJsonArray, D::Error>
    where
        D: Deserializer<'de>,
    {
        let encoded = String::deserialize(deserializer)?;
        let bytes = STANDARD.decode(encoded).map_err(serde::de::Error::custom)?;

        serde_json::from_slice(&bytes).map_err(serde::de::Error::custom)
    }
}

/// Converts error into appropriate status code and HTTP response.
impl IntoResponse for IngestError {
    fn into_response(self) -> Response {
        let status_code = match self {
            IngestError::Internal => StatusCode::INTERNAL_SERVER_ERROR,
            IngestError::StorageUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            IngestError::StorageExhausted => StatusCode::TOO_MANY_REQUESTS,
            IngestError::StorageTimeout => StatusCode::GATEWAY_TIMEOUT,
        };
        status_code.into_response()
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::core::ParsedLogs;
    use axum::http;
    use serde_json::json;
    use tower::ServiceExt;

    /// Service for testing that always returns Err after ingesting logs.
    #[derive(Debug, Clone)]
    struct TestErrService(pub IngestError);

    impl Ingester for TestErrService {
        /// Ingest logs stream payload and always return an error.
        async fn ingest<T: Into<ParsedLogs> + Send>(&self, _payload: T) -> Result<(), IngestError> {
            Err(self.0)
        }
    }

    /// Service for testing that always returns Ok after ingesting logs.
    #[derive(Debug, Clone)]
    struct TestOkService();

    impl Ingester for TestOkService {
        /// Ingest logs stream payload and always return Ok.
        async fn ingest<T: Into<ParsedLogs> + Send>(&self, _payload: T) -> Result<(), IngestError> {
            Ok(())
        }
    }

    #[test]
    fn test_basic_deserialize_pubsub_request() {
        let str_payload: &str = r#"[{"foo": "bar"}]"#;
        let data: Auth0RequestJsonArray = serde_json::from_str(str_payload).unwrap();
        let expected = PubSubRequest {
            message: PubSubMessage { data },
        };
        let payload = json!({"message": {"data": STANDARD.encode(str_payload)}});
        let deserialized: PubSubRequest = serde_json::from_value(payload).unwrap();
        assert_eq!(expected, deserialized);
    }

    #[test]
    fn test_deserialize_pubsub_request_fails_good_json_with_bad_contents() {
        // `payload` here is unprocessable as it needs: {message: data: {...}}
        let payload: &str = r#"{"foo": "bar"}"#;

        let deserialized_result: Result<PubSubRequest, serde_json::Error> =
            serde_json::from_str(payload);
        // Don't know more about what the rror is, just that it heppens.
        assert!(deserialized_result.is_err());
    }

    #[test]
    fn test_basic_deserialize_pubsub_request_fails_if_not_json_array() {
        // Here, `payload` is bad because the base64 encoded JSON must be an array, as Auth0 sens JSON arrays.
        let payload = json!({"message": {"data": STANDARD.encode(r#"{"foo": "bar"}"#)}});

        let deserialized_result: Result<PubSubRequest, serde_json::Error> =
            serde_json::from_value(payload);
        // I don't have much to go on as to what the error is, just that it happens.
        assert!(deserialized_result.is_err());
    }

    #[tokio::test]
    async fn test_basic_post_parse_logs_service_success() {
        let service = TestOkService();
        let app = setup_parse_router(Arc::new(service));

        // Got the text payload here from doing `printf '%s' '[{"foo": "bar"}]' | base64` in bash...
        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/parse_logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .body(Body::from(
                        serde_json::to_vec(
                            &json!({"message": {"data": "W3siZm9vIjogImJhciJ9XQ=="}}),
                        )
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
    }

    /// Test server rejects requests that might be valid JSON but don't look like pub/sub subscription push requests.
    #[tokio::test]
    async fn test_parse_logs_rejects_good_json_bad_message() {
        let service = TestOkService();
        let app = setup_parse_router(Arc::new(service));

        let not_a_pubsub_request = &json!({"foo": "bar"});

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/parse_logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .body(Body::from(
                        serde_json::to_vec(not_a_pubsub_request).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        // This is status code "422".
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn test_parse_logs_invalid_json_error() {
        let service = TestOkService();

        let app = setup_parse_router(Arc::new(service));

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/parse_logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .body(Body::from(",,,this is not valid JSON,,,"))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_parse_logs_internal_service_error() {
        let service = TestErrService(IngestError::Internal);

        let app = setup_parse_router(Arc::new(service));

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/parse_logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .body(Body::from(
                        serde_json::to_vec(
                            &json!({"message": {"data": "W3siZm9vIjogImJhciJ9XQ=="}}),
                        )
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[tokio::test]
    async fn test_parse_logs_storage_unavailable() {
        let service = TestErrService(IngestError::StorageUnavailable);

        let app = setup_parse_router(Arc::new(service));

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/parse_logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .body(Body::from(
                        serde_json::to_vec(
                            &json!({"message": {"data": "W3siZm9vIjogImJhciJ9XQ=="}}),
                        )
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn test_parse_logs_storage_exhausted() {
        let service = TestErrService(IngestError::StorageExhausted);

        let app = setup_parse_router(Arc::new(service));

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/parse_logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .body(Body::from(
                        serde_json::to_vec(
                            &json!({"message": {"data": "W3siZm9vIjogImJhciJ9XQ=="}}),
                        )
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn test_parse_logs_storage_timeout() {
        let service = TestErrService(IngestError::StorageTimeout);

        let app = setup_parse_router(Arc::new(service));

        let response = app
            .oneshot(
                Request::builder()
                    .method(http::Method::POST)
                    .uri("/parse_logs")
                    .header(http::header::CONTENT_TYPE, mime::APPLICATION_JSON.as_ref())
                    .body(Body::from(
                        serde_json::to_vec(
                            &json!({"message": {"data": "W3siZm9vIjogImJhciJ9XQ=="}}),
                        )
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
    }

    #[tokio::test]
    async fn test_ready_endpoint_basics() {
        let service = TestOkService();
        let app = setup_parse_router(Arc::new(service));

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
